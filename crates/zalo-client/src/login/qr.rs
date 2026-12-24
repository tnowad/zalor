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

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::{Instant, sleep};

use crate::codec::{EncodedParams, LoginCodecs, Params, RequestCodec};
use crate::error::{ApiCode, Error, Result};
use crate::hosts::DomainType;
use crate::http::{ApiClient, ApiRequest, Method, Transport, TransportError, parse_envelope};
use crate::session::{PinLimits, Session};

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

    async fn request_qr(&mut self) -> Result<Step> {
        let info = self.client.info();
        let params = Params::new()
            .with("language", info.language.as_str())
            .with("client_time", unix_secs())
            .with("imei", info.imei.as_str())
            .with("computer_name", info.computer_name.as_str())
            .with("logged_uids", self.opts.logged_uids.as_str())
            .with("self_g", self.opts.self_g | u8::from(self.trust_cfg.self_g))
            .with(
                "qr_form",
                self.opts.qr_form | u8::from(self.trust_cfg.qr_format_trust_device),
            );
        let data = self
            .login_call("/api/login/reqqr", "reqqr", params, &[])
            .await?;
        let trusted = self.trust_qr();
        let mut ticket = parse_ticket(&data, !trusted)?;
        self.linking = None;
        self.submitted = None;
        if trusted {
            // `genFirstQR`: the code is ours, made from a fresh or stored identity.
            let state = LinkingState::create(&self.trust_store, None);
            state
                .link_uid()
                .unwrap_or_default()
                .clone_into(&mut self.qr1_uid);
            ticket.code.image_base64 = None;
            ticket.code.content = Some(state.generate_qr(&ticket.code.token_id, unix_millis()));
            self.linking = Some(state);
        }
        self.deadline = Some(Instant::now() + ticket.code.expires_in);
        self.poll_errors = 0;
        self.second_qrs = 0;
        let code = ticket.code.clone();
        self.ticket = Some(ticket);
        self.state = QrState::WaitScan;
        Ok(Step::Event(QrEvent::QrReady(code)))
    }

    /// The first QR is the companion linking QR (`genFirstQR`: `self_g` and
    /// `qr_format_trust_device` both on).
    fn trust_qr(&self) -> bool {
        trust_enabled() && self.trust_cfg.self_g && self.trust_cfg.qr_format_trust_device
    }

    /// Error -20 on the scan poll: the new ticket and QR of `genSecondQR`
    /// (`PC@login-startup:1431`). `data` is the answer's `data`; what it lacks stays as in the
    /// first ticket.
    fn second_layer(&mut self, data: &Value) -> Result<Step> {
        self.second_qrs += 1;
        if self.second_qrs > MAX_SECOND_QRS {
            return Err(Error::Login("too many second-layer QR codes".into()));
        }
        let old = self.ticket()?.clone();
        let s = |k: &str| {
            data.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let ntk = s("ntk");
        let qr_cnt = s("qr_cnt");
        let image = s("base64_qr").map(|b| strip_data_prefix(&b));
        let key = ntk.clone().or_else(|| qr_cnt.clone()).unwrap_or_default();
        let (uid, master_id) = (s("uid"), s("master_id"));
        let regen = data.get("regen_qr").and_then(Value::as_i64).unwrap_or(0);

        let mut code = old.code.clone();
        code.image_base64 = None;
        code.content = None;
        if let Some(t) = s("token_id") {
            code.token_id = t;
        }
        if let Some(t) = data
            .get("qr_timeout")
            .and_then(Value::as_u64)
            .filter(|t| *t > 0)
        {
            code.expires_in = Duration::from_secs(t);
        }
        self.submitted = None;
        if qr_cnt.is_some() && ntk.is_none() {
            // Old format, forced self-generation.
            code.content = Some(key);
        } else if image.is_some() {
            code.image_base64 = image;
        } else {
            self.qr2_uid = self.qr1_uid.clone();
            let reuse = match (&uid, &master_id, &self.linking) {
                (Some(u), Some(m), Some(l)) => {
                    *u == self.qr1_uid && l.master_id() == Some(m.as_str())
                }
                _ => false,
            };
            if reuse && regen == 1 {
                // Same state, a fresh code.
            } else {
                if let (true, Some(u)) = (reuse, &uid) {
                    self.trust_store.delete_uid(u)?;
                }
                let state = LinkingState::create(&self.trust_store, master_id.as_deref());
                state
                    .link_uid()
                    .unwrap_or_default()
                    .clone_into(&mut self.qr2_uid);
                self.linking = Some(state);
            }
            let state = self
                .linking
                .as_ref()
                .ok_or_else(|| Error::Login("no linking state".into()))?;
            code.content = Some(state.generate_qr(&key, unix_millis()));
        }
        let ticket = Ticket {
            code: code.clone(),
            chk_wait_scan: s("chk_wait_scan").unwrap_or(old.chk_wait_scan),
            chk_wait_cfirm: s("chk_wait_cfirm").unwrap_or(old.chk_wait_cfirm),
            qr_retry: data
                .get("qr_retry")
                .and_then(Value::as_u64)
                .map_or(old.qr_retry, |r| u32::try_from(r).unwrap_or(u32::MAX)),
        };
        self.deadline = Some(Instant::now() + ticket.code.expires_in);
        self.ticket = Some(ticket);
        self.poll_errors = 0;
        Ok(Step::Event(QrEvent::SecondQr(code)))
    }

    /// After a successful scan: the phone's `link_data` becomes the proof for the confirm URL
    /// (`verifyDataWaitingScan`).
    fn verify_scan(&mut self, data: &Value) -> Result<()> {
        let field = |k: &str| {
            data.get("link_data")
                .and_then(|l| l.get(k))
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        let (link, mac) = (field("enc_link_data"), field("enc_link_hmac"));
        if link.is_empty() || mac.is_empty() {
            return Ok(());
        }
        let state = self.linking.as_mut().ok_or_else(|| {
            Error::Login("device linking state is corrupt, terminating flow".into())
        })?;
        self.submitted = Some(state.create_proof(link, mac)?);
        Ok(())
    }

    /// After the confirm: with a linking state the signed device list must verify and is stored
    /// (`nr` in the bundle, `completeLinkingDevice`); without one a stored link of the account
    /// is marked dormant.
    fn finish_link(&mut self, confirm: &Value) -> Result<()> {
        if !trust_enabled() {
            return Ok(());
        }
        let uid = id_string(confirm.get("uid")).unwrap_or_default();
        if let Some(state) = &self.linking {
            let devices = confirm
                .get("devices")
                .filter(|d| d.is_object())
                .ok_or_else(|| Error::Login("trusted device: received device list NULL".into()))?;
            return state.complete(&self.trust_store, &uid, devices);
        }
        if !uid.is_empty()
            && let Err(e) = self.trust_store.set_dormant(&uid)
        {
            log::warn!("trust: cannot mark the link dormant: {e}");
        }
        Ok(())
    }

    fn ticket(&self) -> Result<&Ticket> {
        self.ticket
            .as_ref()
            .ok_or_else(|| Error::Login("no QR ticket".into()))
    }

    fn expired(&self) -> bool {
        self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    /// One long-poll GET. HTTP 408 and a client-side timeout are
    /// [`PollAnswer::TimedOut`]; a 200 body goes through the envelope
    /// decoder; any other status is an error.
    async fn poll(&self, url: String) -> Result<PollAnswer> {
        let ticket = self.ticket()?;
        let req = ApiRequest::get_url(url)
            .without_common_query()
            .timeout(ticket.code.expires_in);
        let resp = match self.client.call_raw(&req).await {
            Err(Error::Transport(TransportError::Timeout)) => return Ok(PollAnswer::TimedOut),
            other => other?,
        };
        match resp.status {
            408 => Ok(PollAnswer::TimedOut),
            200 => Ok(PollAnswer::Body(parse_envelope(
                &resp.body,
                None,
                &EncodedParams::default(),
            ))),
            status => Err(Error::Http {
                status,
                body: resp.body,
            }),
        }
    }

    /// Counts a failed poll. While `qr_retry` lasts the state polls again;
    /// after that the flow ends with `failure`.
    async fn retry_or_give_up(&mut self, failure: Error) -> Result<Step> {
        self.poll_errors += 1;
        if self.poll_errors > self.ticket()?.qr_retry {
            return self.give_up(failure);
        }
        sleep(self.opts.poll_delay).await;
        Ok(Step::Pending)
    }

    /// Ends the flow on a poll failure: expiry and decline codes become
    /// outcomes, everything else an error.
    fn give_up(&mut self, failure: Error) -> Result<Step> {
        match failure.api_code() {
            Some(
                ApiCode::QrPending
                | ApiCode::QrTimeout
                | ApiCode::RequestTimeout
                | ApiCode::QrExpired,
            ) => Ok(self.finish(QrOutcome::Expired)),
            Some(ApiCode::QrDeclined) => Ok(self.finish(QrOutcome::Declined)),
            Some(code @ (ApiCode::QrSecondLayer | ApiCode::QrRelinkFailed)) => {
                Err(Error::Login(format!(
                    "trusted-device QR flow (error {}) is not supported",
                    code.code()
                )))
            }
            _ => Err(failure),
        }
    }

    /// `awaitQRScan`: success is a 200 `error_code 0` answer with `data`.
    /// Any other 200 ends the flow at once; a 408 or a timeout uses up one
    /// retry, and running out of retries is -10 (expired).
    async fn wait_scan(&mut self) -> Result<Step> {
        if self.expired() {
            return Ok(self.finish(QrOutcome::Expired));
        }
        let url = format!(
            "{}&lang={}",
            self.ticket()?.chk_wait_scan,
            self.client.info().language
        );
        let data = match self.poll(url).await? {
            PollAnswer::TimedOut => {
                let waiting = Error::api(ApiCode::QrPending.code(), "QR scan timed out", None);
                return self.retry_or_give_up(waiting).await;
            }
            PollAnswer::Body(Ok(data)) if data.is_object() => data,
            PollAnswer::Body(Ok(_)) => {
                return Err(Error::Login("QR scan answer has no data".into()));
            }
            PollAnswer::Body(Err(Error::Api {
                code: ApiCode::QrSecondLayer,
                data: Some(data),
                ..
            })) if trust_enabled() => return self.second_layer(&data),
            PollAnswer::Body(Err(e))
                if trust_enabled() && e.api_code() == Some(ApiCode::QrRelinkFailed) =>
            {
                // `triggerClearRecordAfterQR2RelinkFailed`: forget the stored link; the next
                // code starts a new one.
                if !self.qr2_uid.is_empty() {
                    self.trust_store.delete_uid(&self.qr2_uid)?;
                }
                return Err(Error::Login(
                    "trusted device: the phone refused the re-link (error -21); scan a new code"
                        .into(),
                ));
            }
            PollAnswer::Body(Err(e)) => return self.give_up(e),
        };
        if trust_enabled() {
            self.verify_scan(&data)?;
        }
        self.state = QrState::WaitConfirm;
        self.poll_errors = 0;
        let text = |k: &str| {
            data.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Ok(Step::Event(QrEvent::Scanned {
            name: text("display_name"),
            avatar: text("avatar"),
        }))
    }

    /// `awaitQRConfirm`: success is `error_code 0` with `data`. Every other
    /// answer, including the usual `{error:-10, errorMsg}` "not confirmed
    /// yet" after a ~20 s long-poll, is retried while `qr_retry` lasts; then
    /// the flow ends with that answer's code (`error` before `error_code`).
    async fn wait_confirm(&mut self) -> Result<Step> {
        if self.expired() {
            return Ok(self.finish(QrOutcome::Expired));
        }
        let mut url = self.ticket()?.chk_wait_cfirm.clone();
        if let Some(proof) = &self.submitted {
            url = proof.append_to(&url);
        }
        let failure = match self.poll(url).await {
            Ok(PollAnswer::Body(Ok(data))) if data.is_object() => {
                if let Some(sek) = data
                    .get("zpw_sek")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.client.cookie_jar().set_session_cookie(sek);
                }
                self.finish_link(&data)?;
                self.confirm = data;
                self.state = QrState::LoginInfo;
                return Ok(Step::Event(QrEvent::Confirmed));
            }
            Ok(PollAnswer::Body(Ok(_))) => Error::Login("QR confirm answer has no data".into()),
            Ok(PollAnswer::Body(Err(e))) | Err(e @ Error::Http { .. }) => e,
            Ok(PollAnswer::TimedOut) => {
                Error::api(ApiCode::QrPending.code(), "QR confirm timed out", None)
            }
            Err(e) => return Err(e),
        };
        self.retry_or_give_up(failure).await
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

/// `getServerInfo`: the PC client asks it at every start, and it carries `setttings.features`
/// (`task_setting` among them). Sent as the login flow sends it.
pub async fn fetch_server_info<T: Transport>(
    client: &ApiClient<T>,
    signed_plain: &dyn RequestCodec,
    hints: ServerHints,
) -> Result<Value> {
    let info = client.info();
    // Official order: imei, type, client_version, computer_name, sp_mtn, bkt.
    let params = Params::new()
        .with("imei", info.imei.as_str())
        .with("type", info.zpw_type)
        .with("client_version", info.zpw_ver)
        .with("computer_name", info.computer_name.as_str())
        .with("sp_mtn", hints.sp_mtn)
        .with("bkt", hints.bkt);
    let req = ApiRequest::get(DomainType::Auth, "/api/login/getServerInfo")
        .api("getserverinfo")
        .params(params)
        .without_common_query()
        .plain_response();
    client.call(&req, signed_plain).await
}

/// The To-do switch of a `getServerInfo` answer: `setttings.features.task_setting` (as the PC
/// merges it over its default, `enable_feature: 0`). A features object without it means off;
/// no features object at all means the answer says nothing.
pub fn task_setting_of_server_info(server_info: &Value) -> Option<Value> {
    let features = ["setttings", "settings"]
        .into_iter()
        .find_map(|k| server_info.get(k)?.get("features"))
        .filter(|f| f.is_object())?;
    Some(
        match features.get("task_setting").filter(|v| v.is_object()) {
            Some(t) => t.clone(),
            None => serde_json::json!({"enable_feature": 0}),
        },
    )
}

/// `settings.features.socket` of the `getLoginInfo` answer, else of the
/// `getServerInfo` answer (`setttings` there, `settings` accepted too).
fn socket_settings(login_info: &Value, server_info: &Value) -> Option<Value> {
    feature_settings("socket", login_info, server_info)
}

/// `settings.features.<name>` of the `getLoginInfo` answer, else of the `getServerInfo` answer.
fn feature_settings(name: &str, login_info: &Value, server_info: &Value) -> Option<Value> {
    [
        (login_info, "settings"),
        (server_info, "setttings"),
        (server_info, "settings"),
    ]
    .into_iter()
    .find_map(|(v, k)| v.get(k)?.get("features")?.get(name))
    .filter(|v| v.is_object())
    .cloned()
}

/// The pinned-conversation limits of the sign-in answers; `None` when neither carries settings.
fn pin_limits(login_info: &Value, server_info: &Value) -> Option<PinLimits> {
    let settings: Vec<&Value> = [
        (login_info, "settings"),
        (server_info, "setttings"),
        (server_info, "settings"),
    ]
    .into_iter()
    .filter_map(|(v, k)| v.get(k).filter(|s| s.is_object()))
    .collect();
    if settings.is_empty() {
        return None;
    }
    let limit = |path: [&str; 3]| {
        settings
            .iter()
            .find_map(|s| {
                let v = path
                    .iter()
                    .filter(|k| !k.is_empty())
                    .try_fold(*s, |v, k| v.get(k))?;
                u32::try_from(v.as_u64()?).ok().filter(|n| *n > 0)
            })
            .unwrap_or(5)
    };
    Some(PinLimits {
        focused: limit(["common", "limit_pin_messages", ""]),
        other: limit(["features", "pin_setting", "maxPinOther"]),
    })
}

/// `send2me_id` of the `getLoginInfo` answer (a number or a string), if set.
fn send2me_id(login_info: &Value) -> Option<String> {
    match login_info.get("send2me_id")? {
        Value::String(s) if !s.is_empty() && s != "0" => Some(s.clone()),
        Value::Number(n) if n.as_u64().is_some_and(|n| n != 0) => Some(n.to_string()),
        _ => None,
    }
}

/// One long-poll answer.
enum PollAnswer {
    /// HTTP 408 (empty body) or a client-side timeout.
    TimedOut,
    /// A 200 body: the envelope's `data`, or its error.
    Body(Result<Value>),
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
            expires_in: Duration::from_secs(qr_timeout),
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
mod tests {
    use super::*;
    use crate::hosts::HostMap;
    use crate::http::ClientInfo;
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
            &json!({"error_code": 0, "data": {"display_name": "Lan", "avatar": "https://ava/1.jpg"}}).to_string(),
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
        let d = json!({"setttings": {"features": {"dr_config": {"supportMaintenance": 0, "bucketId": 3}}}});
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
}
