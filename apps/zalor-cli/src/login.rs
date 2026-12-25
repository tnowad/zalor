//! `zalor login`: the QR flow over the real codecs, and its `--dry-run`.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, bail};
use zalo_client::codec::decrypt_request_params;
use zalo_client::http::{HttpRequest, HttpResponse, Method, TransportError};
use zalo_client::imei::{DeviceStatus, default_user_agent, host_name};
use zalo_client::login::qr::{QrEvent, QrLogin, QrOptions, QrOutcome};
use zalo_client::login::trust::TrustStore;
use zalo_client::roster::Roster;
use zalo_client::session::{FileSessionStore, data_dir, default_store};
use zalo_client::{
    ApiClient, ClientInfo, CookieJar, DeviceId, EncodedParams, HostMap, LoginCodecs, ParamCodec,
    Params, ReqwestTransport, SignedPlainCodec, Transport,
};

use std::io::{BufRead as _, IsTerminal as _};

use crate::cli::LoginArgs;
use crate::qr::{self, Shown};

/// Said before a second account is added (the app's `accounts.warning`, in both languages).
const ADD_WARNING: &str = "\
Warning: zalor is not an official Zalo app. All accounts on this device show Zalo the same \
device ID. Nobody has tested how Zalo treats that, and an account could be restricted.
Lưu ý: zalor không phải ứng dụng chính thức của Zalo. Mọi tài khoản trên thiết bị này đều \
gửi cho Zalo cùng một mã thiết bị. Chưa ai thử xem Zalo xử lý việc đó thế nào, và tài khoản \
có thể bị hạn chế.
`zalor --account <uid> tail` or `sync` beside the running app connects two accounts at once \
with that one device ID.
Chạy `zalor --account <uid> tail` hoặc `sync` khi ứng dụng đang mở sẽ kết nối hai tài khoản \
cùng lúc với cùng mã thiết bị đó.";

/// Whether the answer to the question of `login --add` is yes.
fn yes(answer: &str) -> bool {
    let answer = answer.trim().to_lowercase();
    matches!(answer.as_str(), "y" | "yes" | "c" | "có")
}

/// Says what a second account means and goes on only when told to.
fn confirm_add(told: bool, input: impl std::io::BufRead, terminal: bool) -> anyhow::Result<()> {
    println!("{ADD_WARNING}");
    if told {
        return Ok(());
    }
    if !terminal {
        bail!("`login --add` asks first: run it in a terminal, or add --yes");
    }
    println!("Add the account? / Thêm tài khoản? [y/N]");
    let mut answer = String::new();
    std::io::Read::take(input, 64).read_line(&mut answer)?;
    if !yes(&answer) {
        bail!("cancelled");
    }
    Ok(())
}

pub async fn run(args: &LoginArgs) -> anyhow::Result<()> {
    // Before anything is asked of the server.
    if args.add && !args.dry_run {
        let stdin = std::io::stdin();
        let terminal = stdin.is_terminal();
        confirm_add(args.yes, stdin.lock(), terminal)?;
    }
    let device = device(args)?;
    let mut info = ClientInfo::new(&device.imei, &device.computer_name);
    info.zpw_type = zpw_type(args);
    let trust_store = if args.dry_run {
        None
    } else {
        match TrustStore::open_default() {
            Ok(store) => Some(Arc::new(store)),
            Err(e) => {
                eprintln!("note: trusted-device links are kept for this login only: {e}");
                None
            }
        }
    };
    // A dry run reads nothing of this computer's.
    let previous = if args.dry_run {
        None
    } else {
        FileSessionStore::at_default_path().ok()
    };
    let previous = previous.and_then(|store| store.stored_uid());
    // Adding is for another account: the stored one's trusted-device link is not for it.
    let expected = previous.clone().filter(|_| !args.add);
    let opts = options(args, &device, trust_store, expected);
    if args.dry_run {
        print!("{}", dry_run_report(info, &device.user_agent, opts).await?);
        return Ok(());
    }

    let transport = ReqwestTransport::new(&device.user_agent, &[], CookieJar::new())
        .context("building the HTTP client")?;
    let client = ApiClient::new(transport, info, HostMap::new());
    let pre_login = ParamCodec::new(client.info());
    let codecs = LoginCodecs {
        pre_login: &pre_login,
        signed_plain: &SignedPlainCodec,
    };
    println!("Requesting a login QR code...");
    let outcome = QrLogin::new(&client, codecs, opts)
        .run(|e| on_event(e, args.light_terminal))
        .await;
    // A code that was saved as a picture is of no use any more.
    if let Ok(dir) = zalo_client::session::data_dir() {
        let _ = std::fs::remove_file(dir.join("login-qr.png"));
    }
    let outcome = outcome.context("QR login failed")?;
    let result = match outcome {
        QrOutcome::LoggedIn(r) => r,
        QrOutcome::Expired => bail!("the QR code expired; run `zalor login` again"),
        QrOutcome::Declined => bail!("the login was declined on the phone"),
    };
    if let Some(hints) = result.server_hints.filter(|h| *h != device.server_hints) {
        let device = DeviceId {
            server_hints: hints,
            ..device
        };
        if let Err(e) = device.save(&DeviceId::default_path()?) {
            eprintln!("warning: could not store sp_mtn/bkt in the device file: {e}");
        }
    }
    let session = result.session;
    let uid = session.uid.clone();
    // Before the stored session is replaced, which is a trace of the account it was for.
    if let Err(e) = data_dir().and_then(|root| note_accounts(&root, previous.as_deref(), &uid)) {
        eprintln!("warning: could not note the account: {e}");
    }
    let add = args.add;
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let roster = Roster::new(data_dir()?);
        // Kept with the others, when asked or when there are others already.
        let keep = add || !roster.list().is_empty();
        if keep {
            roster.park(None)?;
        }
        default_store()?.save(&session)?;
        roster.unpark(&session.uid)?;
        Ok(())
    })
    .await
    .context("saving the session")?
    .context("saving the session")?;
    println!("Logged in as uid {uid}. Session saved.");
    Ok(())
}

/// The options of a login. `previous`, the account of a stored session, is who is expected to
/// sign in again: only its trusted-device link may be put in the QR code.
fn options(
    args: &LoginArgs,
    device: &DeviceId,
    trust_store: Option<Arc<TrustStore>>,
    previous: Option<String>,
) -> QrOptions {
    QrOptions {
        self_g: u8::from(args.qr_payload),
        server_hints: device.server_hints,
        trust_store,
        expected_uid: previous,
        ..QrOptions::default()
    }
}

/// Keeps in the data directory `root` that both accounts have been on this computer
/// ([`zalo_client::accounts`]).
fn note_accounts(root: &Path, previous: Option<&str>, uid: &str) -> zalo_client::Result<()> {
    zalo_client::accounts::remember_accounts(root, previous.into_iter().chain([uid]))
}

fn on_event(event: &QrEvent, light_terminal: bool) {
    match event {
        QrEvent::QrReady(code) | QrEvent::SecondQr(code) => {
            if matches!(event, QrEvent::SecondQr(_)) {
                println!(
                    "Zalo asks for a second scan (trusted device). Scan this new code with the \
                     phone that holds the account."
                );
            }
            let dir = zalo_client::session::data_dir().unwrap_or_else(|_| std::env::temp_dir());
            match qr::show(code, light_terminal, &dir) {
                Ok(Shown::Text(t)) => println!("{t}"),
                Ok(Shown::File(p)) => println!(
                    "Could not draw the QR code as text; open {} and scan it.",
                    p.display()
                ),
                Err(e) => eprintln!("error: cannot show the QR code: {e:#}"),
            }
            println!(
                "Scan this with the Zalo app on your phone (valid for {}s).",
                code.expires_in.as_secs()
            );
        }
        QrEvent::Scanned { name, .. } if name.is_empty() => {
            println!("Scanned. Confirm the login on your phone.");
        }
        QrEvent::Scanned { name, .. } => {
            println!("Scanned by {name}. Confirm the login on your phone.");
        }
        QrEvent::Confirmed => println!("Confirmed. Fetching the session..."),
        QrEvent::Expired => println!("The QR code expired."),
        QrEvent::Declined => println!("The login was declined on the phone."),
    }
}

/// The user agent to present: `--user-agent`, else Zalo PC's own
/// `ZaloPC-<platform>-<zpw_type>v<zpw_ver>` for the chosen `zpw_type`.
fn zpw_type(args: &LoginArgs) -> u32 {
    args.zpw_type
        .unwrap_or_else(zalo_client::http::native_zpw_type)
}

fn user_agent(args: &LoginArgs) -> String {
    args.user_agent
        .clone()
        .unwrap_or_else(|| default_user_agent(zpw_type(args)))
}

/// The stored device id, or a new one when there is none or it was derived
/// from another user agent (the imei embeds md5(UA)); device files made with
/// an older default UA are migrated this way. Nothing is written on a dry run.
fn device(args: &LoginArgs) -> anyhow::Result<DeviceId> {
    let path = DeviceId::default_path()?;
    let stored = DeviceId::load(&path).context("reading the device id")?;
    let (id, status) = DeviceId::for_user_agent(stored, &user_agent(args), &host_name())?;
    if let DeviceStatus::Replaced {
        previous_user_agent,
    } = &status
    {
        eprintln!(
            "note: device id changed: the stored one was made for user agent {previous_user_agent:?}, \
             not {:?}{}",
            id.user_agent,
            if args.dry_run {
                " (dry run: not saved)"
            } else {
                "; the new one replaces it"
            }
        );
    }
    if status.is_new() && !args.dry_run {
        id.save(&path).context("saving the device id")?;
    }
    Ok(id)
}

/// Answers the first request (getServerInfo) with an empty success envelope
/// and refuses the rest. Never touches the network.
#[derive(Default)]
struct DryRunTransport {
    jar: CookieJar,
    seen: Mutex<Vec<HttpRequest>>,
}

impl Transport for DryRunTransport {
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.push(req);
        if seen.len() == 1 {
            Ok(HttpResponse {
                status: 200,
                body: r#"{"error_code":0,"error_message":"","data":{}}"#.into(),
            })
        } else {
            Err(TransportError::Other("dry run: not sent".into()))
        }
    }

    fn cookie_jar(&self) -> &CookieJar {
        &self.jar
    }
}

/// Runs the flow against [`DryRunTransport`] and describes the requests.
pub async fn dry_run_report(
    info: ClientInfo,
    user_agent: &str,
    opts: QrOptions,
) -> anyhow::Result<String> {
    let client = ApiClient::new(DryRunTransport::default(), info, HostMap::new());
    let pre_login = ParamCodec::new(client.info());
    let codecs = LoginCodecs {
        pre_login: &pre_login,
        signed_plain: &SignedPlainCodec,
    };
    let hints = opts.server_hints;
    let mut flow = QrLogin::new(&client, codecs, opts);
    flow.step().await.context("building getServerInfo")?;
    let _ = flow.step().await; // reqqr: captured, then refused
    let seen = client
        .transport()
        .seen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();

    let info = client.info();
    let mut out = String::new();
    let w = &mut out;
    writeln!(w, "Dry run: nothing is sent and nothing is saved.")?;
    writeln!(w, "imei:          {}", redact_imei(&info.imei))?;
    writeln!(w, "computer_name: {}", info.computer_name)?;
    writeln!(w, "zpw_type:      {}", info.zpw_type)?;
    writeln!(w, "zpw_ver:       {}", info.zpw_ver)?;
    writeln!(w, "User-Agent:    {user_agent}")?;
    writeln!(w, "sp_mtn/bkt:    {}/{}", hints.sp_mtn, hints.bkt)?;
    for (i, req) in seen.iter().enumerate() {
        writeln!(w)?;
        if i == 0 {
            writeln!(w, "First request:")?;
        } else {
            writeln!(
                w,
                "Next request (sent once getServerInfo answers; its zcid and time will differ):"
            )?;
        }
        describe(w, req)?;
    }
    Ok(out)
}

fn describe(w: &mut String, req: &HttpRequest) -> anyhow::Result<()> {
    let method = match req.method {
        Method::Get => "GET",
        Method::Post => "POST",
    };
    let mut base = req.url.clone();
    base.set_query(None);
    writeln!(w, "  {method} {base}")?;
    let fields: Vec<(String, String)> = req
        .url
        .query_pairs()
        .chain(req.form.iter().flatten().map(|(k, v)| (k.into(), v.into())))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let width = fields.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
    for (k, v) in &fields {
        writeln!(w, "    {k:width$} = {}", redact_field(k, v))?;
    }
    let encoded = EncodedParams::new(fields);
    if encoded.get("zcid").is_some() {
        let plain = decrypt_request_params(&encoded).context("decoding params")?;
        // Params keeps the plaintext's field order.
        let mut v = Params::from_json(&plain)?;
        if let Some(imei) = v
            .get("imei")
            .map(|i| redact_imei(i.as_str().unwrap_or_default()))
        {
            v.set("imei", imei);
        }
        writeln!(w, "  decoded params:")?;
        for line in serde_json::to_string_pretty(&v)?.lines() {
            writeln!(w, "    {line}")?;
        }
    }
    Ok(())
}

/// Hides what identifies the device. `zcid` and `params` both encrypt the
/// imei under keys anyone can derive, so they are hidden too.
fn redact_field(key: &str, value: &str) -> String {
    match key {
        "imei" => redact_imei(value),
        "zcid" => format!("<{} hex chars: encrypts type,imei,time>", value.len()),
        "params" => format!("<{} chars of ciphertext, decoded below>", value.len()),
        _ => value.to_owned(),
    }
}

fn redact_imei(imei: &str) -> String {
    let head: String = imei.chars().take(8).collect();
    format!("{head}-<redacted>")
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMEI: &str = "6c1f0b4e-3b1a-4d2e-9f00-1234567890ab-e46d793d3452b8cf74f4f732629a5f61";

    #[test]
    #[expect(
        clippy::default_trait_access,
        reason = "the hints' type is not exported"
    )]
    fn a_stored_session_says_who_is_expected_and_both_accounts_are_noted() {
        let args = LoginArgs {
            add: false,
            yes: false,
            zpw_type: Some(25),
            user_agent: None,
            qr_payload: false,
            light_terminal: false,
            dry_run: false,
        };
        let device = DeviceId {
            imei: IMEI.into(),
            computer_name: "box".into(),
            user_agent: default_user_agent(25),
            server_hints: Default::default(),
        };
        let again = options(&args, &device, None, Some("111".into()));
        assert_eq!(again.expected_uid.as_deref(), Some("111"));
        assert_eq!(options(&args, &device, None, None).expected_uid, None);

        let dir = std::env::temp_dir().join(format!("zalor-cli-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        note_accounts(&dir, Some("111"), "222").unwrap();
        let known = zalo_client::accounts::known_accounts(&dir);
        assert_eq!(known.iter().collect::<Vec<_>>(), ["111", "222"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn dry_run_shows_both_requests_without_the_imei() {
        let mut info = ClientInfo::new(IMEI, "box");
        info.zpw_type = 25;
        let ua = default_user_agent(25);
        let report = dry_run_report(info, &ua, QrOptions::default())
            .await
            .unwrap();
        assert!(!report.contains(&IMEI[9..]), "{report}");
        assert!(report.contains(&format!("User-Agent:    {ua}")), "{report}");
        assert!(ua.ends_with("-25v698"), "{ua}");
        // getServerInfo in the official field order, without zpw_ver/zpw_type.
        let order = [
            "imei ",
            "type ",
            "client_version",
            "computer_name",
            "sp_mtn ",
            "bkt ",
            "signkey",
        ];
        let pos: Vec<usize> = order
            .iter()
            .map(|k| {
                report
                    .find(&format!("    {k}"))
                    .unwrap_or_else(|| panic!("{k}: {report}"))
            })
            .collect();
        assert!(pos.windows(2).all(|w| w[0] < w[1]), "{report}");
        assert!(
            !report.contains("zpw_ver ") && !report.contains("zpw_type "),
            "{report}"
        );
        assert!(report.contains("sp_mtn         = -1"), "{report}");
        // reqqr's decoded plaintext in the official order.
        let lang = report.find("\"language\"").unwrap();
        let qr_form = report.find("\"qr_form\"").unwrap();
        assert!(
            lang < report.find("\"client_time\"").unwrap() && lang < qr_form,
            "{report}"
        );
        assert!(report.contains("GET https://wpa.zaloapp.com/api/login/getServerInfo"));
        assert!(report.contains("GET https://wpa.zaloapp.com/api/login/reqqr"));
        assert!(report.contains("6c1f0b4e-<redacted>"));
        assert!(report.contains("enc_ver        = v2"), "{report}");
        assert!(report.contains("\"qr_form\": 0"), "{report}");
        assert!(report.contains("\"computer_name\": \"box\""), "{report}");
        let signkeys = report.matches("signkey").count();
        assert_eq!(signkeys, 2, "{report}");
    }

    #[test]
    fn a_second_account_is_added_only_when_told_to() {
        assert!(confirm_add(false, &b"y\n"[..], true).is_ok());
        assert!(confirm_add(false, "Có\n".as_bytes(), true).is_ok());
        assert!(confirm_add(true, &b""[..], false).is_ok());
        for answer in [&b""[..], b"\n", b"n\n", b"maybe\n"] {
            assert!(confirm_add(false, answer, true).is_err());
        }
        assert!(confirm_add(false, &b"y\n"[..], false).is_err());
    }
}
