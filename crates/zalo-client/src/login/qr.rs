//! QR login, Zalo PC flavour (`docs/re/pc-network.md` §4.1,
//! `docs/re/prior-art.md` §2.4):
//!
//! ```text
//! getServerInfo -> reqqr -> poll chk_wait_scan -> poll chk_wait_cfirm -> getLoginInfo
//! ```
//!
//! [`QrLogin`] is an explicit state machine ([`QrState`]); each
//! [`QrLogin::step`] performs at most one request and may produce a
//! [`QrEvent`]. [`QrLogin::run`] drives it to the end.
//!
//! Wire details follow the first capture of the official client
//! (`docs/re/capture-2026-12-06-qr-login.md` §2), which overrides the prior
//! art where they differ:
//!
//! - `getServerInfo` sends signed plain fields `imei, type, client_version,
//!   computer_name, sp_mtn, bkt, signkey`; `reqqr` and `getLoginInfo` send the
//!   `ParamCipher` set (`getLoginInfo` adds `nretry=0`). None of them carries
//!   `zpw_ver`/`zpw_type`. Plaintext params keep the official field order.
//! - Scan poll (`chk_wait_scan&lang=`, `awaitQRScan`): success is HTTP 200
//!   with `error_code 0` and `data`; any other 200 ends the flow at once.
//!   "Still waiting" is HTTP 408 with an empty body after a ~20 s server
//!   long-poll; a 408 or a timeout uses up one of `qr_retry` retries, and
//!   when they run out the official client rejects with -10 (here: expired).
//! - Confirm poll (`chk_wait_cfirm`, `awaitQRConfirm`): success is
//!   `error_code 0` with `data`. "Not confirmed yet" is HTTP 200
//!   `{error:-10, errorMsg}` with no `error_code`. Any non-success answer is
//!   retried while `qr_retry` lasts; then the flow fails with `error` if
//!   present, else `error_code`.
//! - A poll the network loses (the app was frozen in the background, the
//!   connection dropped) is sent again with the same code, after a short pause,
//!   while the code lasts; then the flow fails with that transport error.
//!
//! `self_g`/`qr_form` and `client_time` in seconds were first described by
//! ctdozlite's `src/qr.rs` (MIT OR Apache-2.0, © 2026 ctdoteam1110 /
//! thanhdo1110), re-implemented here over [`Transport`] and [`RequestCodec`].
//!
//! Trusted-device login (`docs/re/trusted_device_protocol.md`, "Login flow"): when
//! `getServerInfo` turns on `authentication.trusted_device.{self_g, qr_format_trust_device}`
//! the first QR is the companion linking QR (`Z1@...`, [`super::trust::LinkingState`]), the scan poll
//! may answer -20 with a second QR ([`QrEvent::SecondQr`]), the proof from the phone's
//! `link_data` goes on the confirm URL, and the confirm answer's `devices` list is verified and
//! stored ([`super::trust::TrustStore`]). It follows the bundle and was not seen on the wire (the
//! servers had the flags off), so it only runs with the `unverified-api` feature; without it
//! the flags are ignored and -20 ends the flow with an error.

mod server_info;
pub use server_info::*;
mod steps;

use super::trust;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use crate::codec::{LoginCodecs, Params, RequestCodec};
use crate::error::{ApiCode, Error, Result};
use crate::hosts::DomainType;
use crate::http::{ApiClient, ApiRequest, Method, Transport};
use crate::session::Session;

use super::trust::{ConfirmProof, LinkingState, TrustConfig, TrustStore};

/// Defaults the official client uses when `reqqr` omits them.
const DEFAULT_QR_TIMEOUT_SECS: u64 = 180;
const DEFAULT_QR_RETRY: u32 = 3;

/// `sp_mtn` and `bkt` of `getServerInfo`.
///
/// A fresh profile sends -1/-1; a logged-in restart sends stored small
/// integers (`docs/re/capture-2026-12-06-qr-login.md` §2.2). The stored
/// values come from the previous `getServerInfo` answer,
/// `setttings.features.dr_config.{supportMaintenance, bucketId}` (zca-js
/// `src/apis/login.ts`, `docs/re/prior-art.md` §2; the capture has that
/// object in both `getServerInfo` answers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerHints {
    pub sp_mtn: i64,
    pub bkt: i64,
}

impl Default for ServerHints {
    fn default() -> Self {
        Self {
            sp_mtn: -1,
            bkt: -1,
        }
    }
}

impl ServerHints {
    /// Reads `dr_config` from a `getServerInfo` `data` object (`setttings`,
    /// three t, on this endpoint; `settings` accepted too). `None` when the
    /// answer has no `dr_config`; a missing field stays -1.
    pub fn from_server_info(data: &Value) -> Option<Self> {
        let dr = ["setttings", "settings"]
            .iter()
            .find_map(|k| data.get(*k)?.get("features")?.get("dr_config"))
            .filter(|v| v.is_object())?;
        let int = |k: &str| match dr.get(k) {
            Some(Value::Number(n)) => n.as_i64(),
            Some(Value::Bool(b)) => Some(i64::from(*b)),
            Some(Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        };
        Some(Self {
            sp_mtn: int("supportMaintenance").unwrap_or(-1),
            bkt: int("bucketId").unwrap_or(-1),
        })
    }
}

/// Knobs for the QR flow.
#[derive(Debug, Clone)]
pub struct QrOptions {
    /// Pause after a "still waiting" poll answer.
    pub poll_delay: Duration,
    /// `self_g`: 0 asks the server for a PNG (`base64_qr`), 1 for the payload
    /// (`qr_cnt`) only.
    pub self_g: u8,
    /// `qr_form`; 0 is the classic QR.
    pub qr_form: u8,
    /// `logged_uids`, a JSON array as a string.
    pub logged_uids: String,
    /// `sp_mtn` / `bkt` for `getServerInfo` (stored from the last answer).
    pub server_hints: ServerHints,
    /// Where trusted-device links are remembered between logins. `None` keeps them for this
    /// login only (no re-link next time).
    pub trust_store: Option<Arc<TrustStore>>,
    /// The account known to be signing in (its session expired, or is still stored). Without
    /// it the first QR links anew, as a stored link may be another account's.
    pub expected_uid: Option<String>,
}

impl Default for QrOptions {
    fn default() -> Self {
        Self {
            poll_delay: Duration::from_millis(800),
            self_g: 0,
            qr_form: 0,
            logged_uids: "[]".into(),
            server_hints: ServerHints::default(),
            trust_store: None,
            expected_uid: None,
        }
    }
}

/// The code to show to the user.
#[derive(Clone, PartialEq, Eq)]
pub struct QrCode {
    /// PNG, base64 (no `data:` prefix), when the server rendered it.
    pub image_base64: Option<String>,
    /// The text inside the QR (`qr_cnt`, `http://zaloapp.com/qr/l?tk=...`),
    /// when the server sent it.
    pub content: Option<String>,
    /// `zaloqr:v2_...`.
    pub token_id: String,
    /// How long the code stays valid (`qr_timeout`).
    pub expires_in: Duration,
}

zalo_redact::redacted_debug!(
    struct QrCode {}
);

/// What happened, for the UI.
#[derive(Clone, PartialEq, Eq)]
pub enum QrEvent {
    /// A code is ready to display.
    QrReady(QrCode),
    /// The server asked for a second scan (error -20, trusted-device login): this code
    /// replaces the one on screen, and Zalo PC shows it on the same page.
    SecondQr(QrCode),
    /// The phone scanned the code.
    Scanned { name: String, avatar: String },
    /// The user confirmed on the phone; `getLoginInfo` follows.
    Confirmed,
    /// The code expired before it was scanned or confirmed. Terminal.
    Expired,
    /// The user declined on the phone. Terminal.
    Declined,
}

zalo_redact::redacted_debug!(
    enum QrEvent {
        Scanned,
        Confirmed,
        Expired,
        Declined,
    },
    nested { QrReady, SecondQr }
);

/// Where the state machine is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrState {
    ServerInfo,
    RequestQr,
    WaitScan,
    WaitConfirm,
    LoginInfo,
    Finished,
}

/// Everything a successful login produced. `confirm` and `login_info` hold
/// secrets (`zpw_sek`, `zpw_kt`, `dkey`, `zpw_enk`), so `Debug` lists only
/// their keys.
#[derive(Clone)]
pub struct LoginResult {
    pub session: Session,
    /// `getServerInfo` `data`.
    pub server_info: Value,
    /// `sp_mtn` / `bkt` from `server_info`, to store and send next time.
    pub server_hints: Option<ServerHints>,
    /// The QR confirm `data` (`uid, dkey, zpw_sek, zpw_kt, profile, ...`).
    pub confirm: Value,
    /// `getLoginInfo` `data` (`zpw_enk, uid, zpw_service_map_v3, settings, ...`).
    pub login_info: Value,
}

impl std::fmt::Debug for LoginResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn keys(v: &Value) -> Vec<&str> {
            v.as_object()
                .map(|m| m.keys().map(String::as_str).collect())
                .unwrap_or_default()
        }
        f.debug_struct("LoginResult")
            .field("session", &self.session)
            .field(
                "server_info",
                &format_args!("<keys {:?}>", keys(&self.server_info)),
            )
            .field("server_hints", &self.server_hints)
            .field("confirm", &format_args!("<keys {:?}>", keys(&self.confirm)))
            .field(
                "login_info",
                &format_args!("<keys {:?}>", keys(&self.login_info)),
            )
            .finish()
    }
}

/// How the flow ended.
#[derive(Debug, Clone)]
pub enum QrOutcome {
    LoggedIn(Box<LoginResult>),
    Expired,
    Declined,
}

/// Result of one [`QrLogin::step`].
#[derive(Debug, Clone)]
pub enum Step {
    /// Something the UI should show.
    Event(QrEvent),
    /// Progress without an event (a request done, a poll still waiting).
    Pending,
    /// The flow is over.
    Done(QrOutcome),
}

#[derive(Debug, Clone)]
struct Ticket {
    code: QrCode,
    chk_wait_scan: String,
    chk_wait_cfirm: String,
    qr_retry: u32,
}

/// How many second-layer QRs one login may go through before it gives up.
const MAX_SECOND_QRS: u8 = 4;

/// The QR login state machine.
pub struct QrLogin<'a, T> {
    client: &'a ApiClient<T>,
    codecs: LoginCodecs<'a>,
    opts: QrOptions,
    state: QrState,
    server_info: Value,
    ticket: Option<Ticket>,
    deadline: Option<Instant>,
    confirm: Value,
    poll_errors: u32,
    /// Polls in a row the network lost.
    lost_polls: u32,
    /// Set after error 19000: send login calls as signed plain params.
    plain_params: bool,
    outcome: Option<QrOutcome>,
    trust_cfg: TrustConfig,
    trust_store: Arc<TrustStore>,
    /// The linking state of the QR on screen (`_deviceLinkingState`).
    linking: Option<LinkingState>,
    /// The stored link's uid of the first QR (`_noiseIdOfQr1`) and of the second (`...Qr2`).
    qr1_uid: String,
    qr2_uid: String,
    /// The proof for the confirm URL (`dataSubmitWaitingScan`).
    submitted: Option<ConfirmProof>,
    second_qrs: u8,
}

impl<'a, T: Transport> QrLogin<'a, T> {
    pub fn new(client: &'a ApiClient<T>, codecs: LoginCodecs<'a>, opts: QrOptions) -> Self {
        let trust_store = opts
            .trust_store
            .clone()
            .unwrap_or_else(|| Arc::new(TrustStore::in_memory()));
        Self {
            client,
            codecs,
            opts,
            state: QrState::ServerInfo,
            server_info: Value::Null,
            ticket: None,
            deadline: None,
            confirm: Value::Null,
            poll_errors: 0,
            lost_polls: 0,
            plain_params: false,
            outcome: None,
            trust_cfg: TrustConfig::default(),
            trust_store,
            linking: None,
            qr1_uid: String::new(),
            qr2_uid: String::new(),
            submitted: None,
            second_qrs: 0,
        }
    }

    pub fn state(&self) -> QrState {
        self.state
    }

    /// Runs the flow to the end, passing every event to `on_event`.
    pub async fn run(mut self, mut on_event: impl FnMut(&QrEvent)) -> Result<QrOutcome> {
        loop {
            match self.step().await? {
                Step::Event(e) => on_event(&e),
                Step::Pending => {}
                Step::Done(o) => return Ok(o),
            }
        }
    }

    /// Advances the flow by at most one request.
    pub async fn step(&mut self) -> Result<Step> {
        match self.state {
            QrState::ServerInfo => self.server_info().await,
            QrState::RequestQr => self.request_qr().await,
            QrState::WaitScan => self.wait_scan().await,
            QrState::WaitConfirm => self.wait_confirm().await,
            QrState::LoginInfo => self.login_info().await,
            QrState::Finished => self
                .outcome
                .clone()
                .map(Step::Done)
                .ok_or_else(|| Error::Login("flow already finished".into())),
        }
    }

    fn finish(&mut self, outcome: QrOutcome) -> Step {
        self.state = QrState::Finished;
        let event = match &outcome {
            QrOutcome::Expired => Some(QrEvent::Expired),
            QrOutcome::Declined => Some(QrEvent::Declined),
            QrOutcome::LoggedIn(_) => None,
        };
        self.outcome = Some(outcome.clone());
        match event {
            Some(e) => Step::Event(e),
            None => Step::Done(outcome),
        }
    }

    /// `type` and `client_version` as the signed-plain codec needs them
    /// (appended; the order of the 19000 fallback was not captured).
    fn with_type_version(&self, mut params: Params) -> Params {
        let info = self.client.info();
        params.set("type", info.zpw_type);
        params.set("client_version", info.zpw_ver);
        params
    }

    pub(super) async fn server_info(&mut self) -> Result<Step> {
        let data = fetch_server_info(
            self.client,
            self.codecs.signed_plain,
            self.opts.server_hints,
        )
        .await?;
        self.client.hosts().apply_login(&data);
        if trust_enabled() {
            self.trust_cfg = TrustConfig::from_server_info(&data);
        }
        self.server_info = data;
        self.state = QrState::RequestQr;
        Ok(Step::Pending)
    }

    /// An auth-domain login call with `ParamCipher`, falling back to signed
    /// plain params once the server answers 19000. Login calls carry no
    /// `zpw_ver`/`zpw_type` (capture §2.2); `query` is appended unsigned.
    async fn login_call(
        &mut self,
        path: &str,
        api: &str,
        params: Params,
        query: &[(&str, &str)],
    ) -> Result<Value> {
        self.login_request(Method::Get, path, api, params, query)
            .await
    }

    /// [`Self::login_call`] with a choice of method (password login POSTs).
    pub(super) async fn login_request(
        &mut self,
        method: Method,
        path: &str,
        api: &str,
        params: Params,
        query: &[(&str, &str)],
    ) -> Result<Value> {
        let build = |params: Params, plain: bool| {
            let mut req = match method {
                Method::Get => ApiRequest::get(DomainType::Auth, path),
                Method::Post => ApiRequest::post(DomainType::Auth, path),
            };
            req = req.api(api).params(params).without_common_query();
            for (k, v) in query {
                req = req.query(*k, *v);
            }
            if plain {
                req = req.plain_response();
            }
            req
        };
        if !self.plain_params {
            let req = build(params.clone(), false);
            match self.client.call(&req, self.codecs.pre_login).await {
                Err(e) if e.api_code() == Some(ApiCode::EncryptionRefused) => {
                    self.plain_params = true;
                }
                other => return other,
            }
        }
        let req = build(self.with_type_version(params), true);
        let codec: &dyn RequestCodec = self.codecs.signed_plain;
        self.client.call(&req, codec).await
    }

    /// The step after a sign-in that answered `confirm` (`zpw_sek` already in the cookie jar):
    /// `getLoginInfo` and the session.
    #[cfg(feature = "unverified-api")]
    pub(super) async fn finish_sign_in(&mut self, confirm: Value) -> Result<LoginResult> {
        self.confirm = confirm;
        self.state = QrState::LoginInfo;
        match self.login_info().await? {
            Step::Done(QrOutcome::LoggedIn(result)) => Ok(*result),
            _ => Err(Error::Login("sign-in did not finish".into())),
        }
    }

    async fn login_info(&mut self) -> Result<Step> {
        let info = self.client.info();
        let params = Params::new()
            .with("imei", info.imei.as_str())
            .with("computer_name", info.computer_name.as_str())
            .with("language", info.language.as_str())
            .with("ts", unix_millis());
        let data = self
            .login_call(
                "/api/login/getLoginInfo",
                "getlogininfo",
                params,
                &[("nretry", "0")],
            )
            .await?;
        let zpw_enk = data
            .get("zpw_enk")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::Login("getLoginInfo: no zpw_enk".into()))?
            .to_owned();
        let uid = id_string(data.get("uid"))
            .or_else(|| id_string(self.confirm.get("uid")))
            .ok_or_else(|| Error::Login("getLoginInfo: no uid".into()))?;
        let hosts = {
            let mut h = self.client.hosts();
            h.apply_login(&data);
            h.clone()
        };
        let refresh_token = self
            .confirm
            .get("zpw_kt")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let session = Session {
            uid,
            imei: self.client.info().imei.clone(),
            zpw_enk,
            cookies: self.client.cookie_jar().snapshot(),
            refresh_token,
            hosts,
            created_at: unix_millis(),
            socket_settings: socket_settings(&data, &self.server_info),
            send2me_id: send2me_id(&data),
            extra_ver: data.get("extra_ver").filter(|v| v.is_object()).cloned(),
            task_setting: feature_settings("task_setting", &data, &self.server_info),
            important_msg_config: feature_settings(
                "important_msg_config",
                &data,
                &self.server_info,
            ),
            pin_limits: pin_limits(&data, &self.server_info),
        };
        let result = LoginResult {
            session,
            server_hints: ServerHints::from_server_info(&self.server_info),
            server_info: std::mem::take(&mut self.server_info),
            confirm: std::mem::take(&mut self.confirm),
            login_info: data,
        };
        Ok(self.finish(QrOutcome::LoggedIn(Box::new(result))))
    }
}

/// One long-poll answer.
enum PollAnswer {
    /// HTTP 408 (empty body) or a client-side timeout.
    TimedOut,
    /// A 200 body: the envelope's `data`, or its error.
    Body(Result<Value>),
}

/// How long a QR code lives: the server's `qr_timeout`, at most an hour (it is added to an
/// `Instant`).
fn qr_lifetime(secs: u64) -> Duration {
    Duration::from_secs(secs.min(3600))
}

/// Parses the `reqqr` `data` object.
fn parse_ticket(d: &Value, require_code: bool) -> Result<Ticket> {
    let s = |k: &str| {
        d.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let chk_wait_scan =
        s("chk_wait_scan").ok_or_else(|| Error::Login("reqqr: no chk_wait_scan".into()))?;
    let chk_wait_cfirm =
        s("chk_wait_cfirm").ok_or_else(|| Error::Login("reqqr: no chk_wait_cfirm".into()))?;
    let image_base64 = s("base64_qr").map(|b| strip_data_prefix(&b));
    let content = s("qr_cnt");
    if require_code && image_base64.is_none() && content.is_none() {
        return Err(Error::Login("reqqr: neither base64_qr nor qr_cnt".into()));
    }
    let qr_timeout = d
        .get("qr_timeout")
        .and_then(Value::as_u64)
        .filter(|t| *t > 0)
        .unwrap_or(DEFAULT_QR_TIMEOUT_SECS);
    let qr_retry = d
        .get("qr_retry")
        .and_then(Value::as_u64)
        .map_or(DEFAULT_QR_RETRY, |r| u32::try_from(r).unwrap_or(u32::MAX));
    Ok(Ticket {
        code: QrCode {
            image_base64,
            content,
            token_id: s("token_id").unwrap_or_default(),
            expires_in: qr_lifetime(qr_timeout),
        },
        chk_wait_scan,
        chk_wait_cfirm,
        qr_retry,
    })
}

/// The base64 of a `data:image/png;base64,...` URL; anything else as is.
fn strip_data_prefix(b: &str) -> String {
    match b.split_once("base64,") {
        Some((prefix, rest)) if prefix.starts_with("data:") => rest.to_owned(),
        _ => b.to_owned(),
    }
}

/// Whether the trusted-device flow runs (see the module docs).
const fn trust_enabled() -> bool {
    cfg!(feature = "unverified-api")
}

/// A 64-bit id given as a string or a number.
fn id_string(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests;
