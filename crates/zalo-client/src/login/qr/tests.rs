use super::*;
use crate::hosts::HostMap;
use crate::http::{ClientInfo, TransportError};
use crate::session::PinLimits;
use crate::testing::{FakePlain, FakePreLogin, ScriptedTransport};
use serde_json::json;

const AUTH: &str = "https://wpa.zaloapp.com";
const SCAN: &str = "https://qr-id.zaloapp.com/polling/qr/waiting?src=pc&code=C1";
const CFIRM: &str = "https://qr-id.zaloapp.com/polling/qr/pc-status?src=pc&code=C1";
/// The confirm poll's "not confirmed yet" (capture §2.3).
const WAITING: &str = r#"{"error":-10,"errorMsg":"Waiting for confirm"}"#;
const SCANNED: &str =
    r#"{"error_message":"ok","data":{"avatar":"","display_name":"A"},"error_code":0}"#;

fn client(t: ScriptedTransport) -> ApiClient<ScriptedTransport> {
    let mut info = ClientInfo::new("imei-1", "box");
    info.zpw_type = 25;
    ApiClient::new(t, info, HostMap::new())
}

fn enc(v: &Value) -> String {
    format!("p:{v}")
}

fn server_info(t: &ScriptedTransport) {
    t.push_ok(
        &format!("{AUTH}/api/login/getServerInfo"),
        200,
        &json!({"error_code": 0, "data": {"setttings": {"features": {
            "dr_config": {"supportMaintenance": 1, "bucketId": 7}
        }}}})
        .to_string(),
    );
}

fn reqqr(t: &ScriptedTransport, timeout: u64) {
    let data = json!({
        "base64_qr": "data:image/png;base64,iVBORw0KGgo=",
        "token_id": "zaloqr:v2_X",
        "qr_timeout": timeout,
        "qr_retry": 3,
        "chk_wait_scan": SCAN,
        "chk_wait_cfirm": CFIRM,
    });
    t.push_ok(
        &format!("{AUTH}/api/login/reqqr"),
        200,
        &json!({"error_code": 0, "error_message": "", "data": enc(&data)}).to_string(),
    );
}

fn opts() -> QrOptions {
    QrOptions::default()
}

async fn run(c: &ApiClient<ScriptedTransport>) -> (Result<QrOutcome>, Vec<QrEvent>) {
    let codecs = LoginCodecs {
        pre_login: &FakePreLogin,
        signed_plain: &FakePlain,
    };
    let mut events = Vec::new();
    let out = QrLogin::new(c, codecs, opts())
        .run(|e| events.push(e.clone()))
        .await;
    (out, events)
}

/// The requests of [`full_flow_produces_a_session`], against the
/// shapes in `docs/re/capture-2026-12-06-qr-login.md` §2.2.
fn check_wire_shapes(sent: &[crate::http::HttpRequest]) {
    assert_eq!(sent.len(), 8);
    let q = |i: usize| sent[i].url.query().unwrap_or_default().to_owned();
    // getServerInfo: signed plain in the official order, no zpw_ver/zpw_type.
    assert_eq!(
        q(0),
        "imei=imei-1&type=25&client_version=698&computer_name=box&sp_mtn=-1&bkt=-1&signkey=sig%3Agetserverinfo"
    );
    // reqqr: ParamCipher fields only; plaintext in the official order.
    assert!(q(1).starts_with("zcid=ZCID&zcid_ext=ext&enc_ver=v2&params=p%3A"));
    assert!(q(1).contains("signkey=sig%3Areqqr") && !q(1).contains("zpw_ver"));
    let plain = |i: usize| -> Vec<String> {
        let (_, p) = sent[i]
            .url
            .query_pairs()
            .find(|(k, _)| k == "params")
            .unwrap();
        let p = Params::from_json(p.strip_prefix("p:").unwrap()).unwrap();
        p.keys().map(str::to_owned).collect()
    };
    assert_eq!(
        plain(1),
        [
            "language",
            "client_time",
            "imei",
            "computer_name",
            "logged_uids",
            "self_g",
            "qr_form"
        ]
    );
    // scan poll gets &lang=, confirm does not.
    assert_eq!(sent[2].url.as_str(), format!("{SCAN}&lang=vi"));
    assert_eq!(sent[4].url.as_str(), CFIRM);
    // getLoginInfo: exactly the cipher fields plus nretry, no zpw_ver/zpw_type.
    let keys: Vec<String> = sent[7]
        .url
        .query_pairs()
        .map(|(k, _)| k.into_owned())
        .collect();
    assert_eq!(
        keys,
        [
            "zcid",
            "zcid_ext",
            "enc_ver",
            "params",
            "type",
            "client_version",
            "signkey",
            "nretry"
        ]
    );
    assert_eq!(plain(7), ["imei", "computer_name", "language", "ts"]);
}

#[tokio::test(start_paused = true)]
async fn full_flow_produces_a_session() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_ok(SCAN, 408, "");
    t.push_ok(
        SCAN,
        200,
        &json!({"error_code": 0, "data": {"display_name": "Lan", "avatar": "https://ava/1.jpg"}})
            .to_string(),
    );
    // The captured "not confirmed yet": HTTP 200, `error`, no `error_code`.
    t.push_ok(CFIRM, 200, WAITING);
    t.push_ok(CFIRM, 200, WAITING);
    t.push_with_cookies(
        CFIRM,
        200,
        &json!({"error_code": 0, "data": {"uid": 1_234_567_890_123_456_789_u64, "zpw_sek": "SEK", "zpw_kt": "KT", "dkey": "D"}}).to_string(),
        &["zpsid=Z; Domain=.zaloapp.com; Path=/; Secure"],
    );
    let login = json!({
        "error_code": 0, "error_message": "",
        "data": {
            "uid": "1234567890123456789",
            "zpw_enk": "S0VZ",
            "zpw_service_map_v3": {"chat": ["https://tt-chat3-wpa.chat.zalo.me"]},
            "zpw_ws": ["wss://ws1-msg.chat.zalo.me"],
            "settings": {"features": {"socket": {"ping_interval": 60000}}},
            "send2me_id": 7_000_000_000_000_000_i64,
        }
    });
    t.push_ok(
        &format!("{AUTH}/api/login/getLoginInfo"),
        200,
        &json!({"error_code": 0, "data": enc(&login)}).to_string(),
    );
    let c = client(t);
    let (out, events) = run(&c).await;

    let QrOutcome::LoggedIn(res) = out.unwrap() else {
        panic!("not logged in")
    };
    assert_eq!(
        events,
        vec![
            QrEvent::QrReady(QrCode {
                image_base64: Some("iVBORw0KGgo=".into()),
                content: None,
                token_id: "zaloqr:v2_X".into(),
                expires_in: Duration::from_mins(3),
            }),
            QrEvent::Scanned {
                name: "Lan".into(),
                avatar: "https://ava/1.jpg".into()
            },
            QrEvent::Confirmed,
        ]
    );
    let s = &res.session;
    assert_eq!(s.uid, "1234567890123456789");
    assert_eq!(s.imei, "imei-1");
    assert_eq!(s.zpw_enk, "S0VZ");
    assert_eq!(s.refresh_token.as_deref(), Some("KT"));
    assert_eq!(s.hosts.ws, vec!["wss://ws1-msg.chat.zalo.me"]);
    assert_eq!(s.socket_settings, Some(json!({"ping_interval": 60000})));
    assert_eq!(s.send2me_id.as_deref(), Some("7000000000000000"));
    let names: Vec<_> = s.cookies.iter().map(|c| c.name.as_str()).collect();
    assert!(
        names.contains(&"zpw_sek") && names.contains(&"zpsid"),
        "{names:?}"
    );
    assert_eq!(res.confirm["dkey"], "D");
    assert!(res.server_info.get("setttings").is_some());
    assert_eq!(res.server_hints, Some(ServerHints { sp_mtn: 1, bkt: 7 }));

    assert_eq!(c.transport().remaining(), 0);
    check_wire_shapes(&c.transport().requests());
    // The service map from getLoginInfo now drives the client.
    assert_eq!(
        c.hosts().active_host(DomainType::Chat).as_deref(),
        Some("https://tt-chat3-wpa.chat.zalo.me")
    );
}

#[tokio::test(start_paused = true)]
async fn expires_while_waiting_for_scan() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 2);
    for _ in 0..3 {
        t.push_ok(SCAN, 408, "");
    }
    let c = client(t);
    let (out, events) = run(&c).await;
    assert!(matches!(out.unwrap(), QrOutcome::Expired));
    assert!(matches!(events.first(), Some(QrEvent::QrReady(_))));
    assert_eq!(events.last(), Some(&QrEvent::Expired));
    assert_eq!(c.transport().remaining(), 0);
}

/// Capture §2.3: the scan's "still waiting" is HTTP 408 with an empty
/// body; each one uses up a retry, and after `qr_retry` (3) of them the
/// official client gives up with -10, well before `qr_timeout`.
#[tokio::test(start_paused = true)]
async fn scan_408_uses_up_qr_retry() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    for _ in 0..4 {
        t.push_ok(SCAN, 408, "");
    }
    let c = client(t);
    let (out, events) = run(&c).await;
    assert!(matches!(out.unwrap(), QrOutcome::Expired));
    assert_eq!(events.last(), Some(&QrEvent::Expired));
    assert_eq!(c.transport().remaining(), 0);
}

/// Capture §2.3: the confirm's "not confirmed yet" is HTTP 200
/// `{error:-10, errorMsg}` with no `error_code`. It is retried while
/// `qr_retry` lasts, then the flow ends with -10 (expired).
#[tokio::test(start_paused = true)]
async fn confirm_waiting_shape_retries_then_expires() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_ok(SCAN, 200, SCANNED);
    for _ in 0..4 {
        t.push_ok(CFIRM, 200, WAITING);
    }
    let c = client(t);
    let (out, events) = run(&c).await;
    assert!(matches!(out.unwrap(), QrOutcome::Expired), "{events:?}");
    assert_eq!(events.last(), Some(&QrEvent::Expired));
    assert_eq!(c.transport().remaining(), 0);
}

/// Other confirm failures are retried too, then reported with their code
/// (`error`, then `error_code`).
#[tokio::test(start_paused = true)]
async fn confirm_failure_reports_error_code_after_retries() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_ok(SCAN, 200, SCANNED);
    t.push_ok(CFIRM, 200, WAITING);
    t.push_ok(CFIRM, 502, "bad gateway");
    t.push_ok(CFIRM, 200, r#"{"error_code":-99,"error_message":"weird"}"#);
    t.push_ok(CFIRM, 200, r#"{"error":-98,"errorMsg":"odd"}"#);
    let c = client(t);
    let (out, _) = run(&c).await;
    let e = out.unwrap_err();
    assert_eq!(e.api_code(), Some(ApiCode::Other(-98)), "{e:?}");
    assert_eq!(c.transport().remaining(), 0);
}

#[tokio::test(start_paused = true)]
async fn server_side_timeout_code_expires() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_ok(
        SCAN,
        200,
        r#"{"error_code":18010,"error_message":"timeout"}"#,
    );
    let c = client(t);
    let (out, events) = run(&c).await;
    assert!(matches!(out.unwrap(), QrOutcome::Expired));
    assert_eq!(events.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn declined_on_the_phone() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_ok(
        SCAN,
        200,
        r#"{"error_code":0,"data":{"display_name":"A","avatar":""}}"#,
    );
    t.push_ok(CFIRM, 408, "");
    // Retried like any other failure, so the decline is seen at the end.
    for _ in 0..3 {
        t.push_ok(
            CFIRM,
            200,
            r#"{"error_code":-13,"error_message":"declined"}"#,
        );
    }
    let c = client(t);
    let (out, events) = run(&c).await;
    assert!(matches!(out.unwrap(), QrOutcome::Declined));
    assert_eq!(events.last(), Some(&QrEvent::Declined));
    assert_eq!(c.transport().remaining(), 0);
}

#[tokio::test(start_paused = true)]
async fn encryption_refused_falls_back_to_signed_plain() {
    let t = ScriptedTransport::new();
    server_info(&t);
    t.push_ok(
        &format!("{AUTH}/api/login/reqqr"),
        200,
        r#"{"error_code":19000,"error_message":"encryption refused"}"#,
    );
    let data = json!({"qr_cnt": "http://zaloapp.com/qr/l?tk=T", "chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM});
    t.push_ok(
        &format!("{AUTH}/api/login/reqqr"),
        200,
        &json!({"error_code": 0, "data": data}).to_string(),
    );
    let c = client(t);
    let codecs = LoginCodecs {
        pre_login: &FakePreLogin,
        signed_plain: &FakePlain,
    };
    let mut flow = QrLogin::new(&c, codecs, opts());
    assert!(matches!(flow.step().await.unwrap(), Step::Pending));
    assert_eq!(flow.state(), QrState::RequestQr);
    let Step::Event(QrEvent::QrReady(code)) = flow.step().await.unwrap() else {
        panic!("no QR")
    };
    assert_eq!(
        code.content.as_deref(),
        Some("http://zaloapp.com/qr/l?tk=T")
    );
    assert_eq!(code.image_base64, None);
    assert_eq!(code.expires_in, Duration::from_mins(3));
    assert_eq!(flow.state(), QrState::WaitScan);
    let reqs = c.transport().requests();
    let plain = reqs[2].url.query().unwrap();
    assert!(
        !plain.contains("zcid")
            && plain.contains("self_g=0")
            && plain.contains("client_version=698")
    );
    assert!(plain.contains("signkey=sig%3Areqqr"));
}

#[tokio::test(start_paused = true)]
async fn trusted_device_qr_is_rejected() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_ok(
        SCAN,
        200,
        r#"{"error_code":-20,"error_message":"second qr"}"#,
    );
    let c = client(t);
    let (out, _) = run(&c).await;
    assert!(matches!(out, Err(Error::Login(_))), "{out:?}");
}

/// Any non-success 200 from the scan poll ends the flow at once.
#[tokio::test(start_paused = true)]
async fn scan_error_is_not_retried() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_ok(SCAN, 200, r#"{"error_code":-99,"error_message":"weird"}"#);
    let c = client(t);
    let (out, _) = run(&c).await;
    let e = out.unwrap_err();
    assert_eq!(e.api_code(), Some(ApiCode::Other(-99)));
    assert_eq!(c.transport().remaining(), 0);

    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_ok(SCAN, 200, r#"{"error_code":0,"data":null}"#);
    let c = client(t);
    let (out, _) = run(&c).await;
    assert!(matches!(out, Err(Error::Login(_))), "{out:?}");
}

#[test]
fn server_hints_from_dr_config() {
    let d =
        json!({"setttings": {"features": {"dr_config": {"supportMaintenance": 0, "bucketId": 3}}}});
    assert_eq!(
        ServerHints::from_server_info(&d),
        Some(ServerHints { sp_mtn: 0, bkt: 3 })
    );
    let d = json!({"settings": {"features": {"dr_config": {"bucketId": "4"}}}});
    assert_eq!(
        ServerHints::from_server_info(&d),
        Some(ServerHints { sp_mtn: -1, bkt: 4 })
    );
    assert_eq!(
        ServerHints::from_server_info(&json!({"setttings": {}})),
        None
    );
    assert_eq!(
        ServerHints::default(),
        ServerHints {
            sp_mtn: -1,
            bkt: -1
        }
    );
}

#[tokio::test(start_paused = true)]
async fn stored_server_hints_are_sent() {
    let t = ScriptedTransport::new();
    server_info(&t);
    let c = client(t);
    let codecs = LoginCodecs {
        pre_login: &FakePreLogin,
        signed_plain: &FakePlain,
    };
    let opts = QrOptions {
        server_hints: ServerHints { sp_mtn: 0, bkt: 12 },
        ..opts()
    };
    let mut flow = QrLogin::new(&c, codecs, opts);
    flow.step().await.unwrap();
    let q = c.transport().requests()[0].url.query().unwrap().to_owned();
    assert!(q.contains("&sp_mtn=0&bkt=12&"), "{q}");
}

#[test]
fn ticket_requires_poll_urls_and_a_code() {
    assert!(parse_ticket(&json!({"base64_qr": "x", "chk_wait_cfirm": CFIRM}), true).is_err());
    assert!(
        parse_ticket(
            &json!({"chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM}),
            true
        )
        .is_err()
    );
    let t = parse_ticket(&json!({"base64_qr": "abc", "chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM, "qr_timeout": 0}), true).unwrap();
    assert_eq!(t.code.image_base64.as_deref(), Some("abc"));
    assert_eq!(t.code.expires_in, Duration::from_mins(3));
    assert_eq!(t.qr_retry, 3);
}

#[test]
fn pin_limits_read_the_settings_and_default_to_five() {
    use serde_json::json;
    let none = json!({});
    assert_eq!(pin_limits(&none, &none), None);
    let login = json!({"settings": {"common": {"limit_pin_messages": 100}}});
    let server = json!({"setttings": {"features": {"pin_setting": {"maxPinOther": 7}}}});
    assert_eq!(
        pin_limits(&login, &server),
        Some(PinLimits {
            focused: 100,
            other: 7
        })
    );
    assert_eq!(
        pin_limits(&json!({"settings": {}}), &none),
        Some(PinLimits {
            focused: 5,
            other: 5
        })
    );
}

/// `qr_timeout` is added to an `Instant`: a huge one must not overflow it.
#[test]
fn a_huge_qr_timeout_is_clamped() {
    let data = json!({"chk_wait_scan": "a", "chk_wait_cfirm": "b", "qr_timeout": u64::MAX});
    let ticket = parse_ticket(&data, false).unwrap();
    assert!(ticket.code.expires_in <= Duration::from_secs(3600));
}

fn lost() -> TransportError {
    TransportError::Connect("error sending request".into())
}

const SIGNED_IN: &str = r#"{"error_code":0,"data":{"uid":"1","zpw_sek":"SEK"}}"#;

/// The app frozen or offline for a moment: both polls are sent again with the same code.
#[tokio::test(start_paused = true)]
async fn lost_polls_are_sent_again_with_the_same_code() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_err(SCAN, lost());
    t.push_err(SCAN, TransportError::Other("connection reset".into()));
    t.push_ok(SCAN, 200, SCANNED);
    // More than `qr_retry` (3): they do not count against it.
    for _ in 0..5 {
        t.push_err(CFIRM, lost());
    }
    t.push_ok(CFIRM, 200, SIGNED_IN);
    let login = json!({"error_code": 0, "data": {"uid": "1", "zpw_enk": "S0VZ"}});
    t.push_ok(
        &format!("{AUTH}/api/login/getLoginInfo"),
        200,
        &json!({"error_code": 0, "data": enc(&login)}).to_string(),
    );
    let c = client(t);
    let (out, events) = run(&c).await;
    assert!(matches!(out.unwrap(), QrOutcome::LoggedIn(_)), "{events:?}");
    assert_eq!(events.len(), 3, "one code, scanned, confirmed: {events:?}");
    assert_eq!(c.transport().remaining(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_network_that_stays_away_fails_before_the_code_expires() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 10);
    // Pauses of 1, 2 and 4 seconds; the next would outlast the code.
    for _ in 0..4 {
        t.push_err(SCAN, lost());
    }
    let c = client(t);
    let started = Instant::now();
    let (out, _) = run(&c).await;
    let e = out.unwrap_err();
    assert!(matches!(e, Error::Transport(_)), "{e:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(c.transport().remaining(), 0);
}

/// The server's refusal after a lost poll ends the flow at once, as before.
#[tokio::test(start_paused = true)]
async fn a_server_refusal_is_not_sent_again() {
    let t = ScriptedTransport::new();
    server_info(&t);
    reqqr(&t, 180);
    t.push_err(SCAN, lost());
    t.push_ok(SCAN, 200, r#"{"error_code":-99,"error_message":"weird"}"#);
    let c = client(t);
    let (out, _) = run(&c).await;
    assert_eq!(out.unwrap_err().api_code(), Some(ApiCode::Other(-99)));
    assert_eq!(c.transport().remaining(), 0);
}
