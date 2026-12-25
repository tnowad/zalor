//! HTTP layer: the [`Transport`] trait, the shared [`CookieJar`], and
//! [`ApiClient`], which builds Zalo requests and unwraps the response
//! envelope.
//!
//! Request shape (`docs/re/pc-network.md` §2): `{host}{path}?zpw_ver=..&zpw_type=..`
//! followed by the codec's fields (`params=...`, or the `ParamCipher` set) for
//! GET, or with those fields as an `x-www-form-urlencoded` body for POST.
//! Only post-login session calls (and the quality-of-service upload) carry
//! `zpw_ver`/`zpw_type`; the
//! login calls (`getServerInfo`, `reqqr`, `getLoginInfo`) send `type` and
//! `client_version` inside the signed fields instead
//! (`docs/re/capture-2026-12-06-qr-login.md` §2.2), see [`CommonQuery`].
//! Responses are `{error_code, error_message, data}`; when `data` is a string
//! it is decrypted by the codec and may hold a second envelope
//! (`zca-js/src/utils.ts` `handleZaloResponse`, MIT, © RFS-ADRENO et al.).
//! The envelope rules live in [`zalo_proto::session`] ([`parse_envelope`]).

mod cookies;
mod guard;
mod multipart;
mod reqwest_transport;

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use thiserror::Error;
use url::Url;

pub use cookies::{APP_COOKIE_DOMAINS, APP_COOKIE_TTL_SECS, CookieJar, StoredCookie};
pub use multipart::{Multipart, Part};
pub use reqwest_transport::{NOT_ZALO, ReqwestTransport, ZALO_ONLY};

use zalo_proto::session as envelope;

use crate::codec::{EncodedParams, Params, RequestCodec};
use crate::endpoints;
use crate::error::{Error, Result};
use crate::hosts::{DomainType, HostMap};

/// `zpw_ver` of Zalo PC 26.11.20 (`getClientVersion()`), [`zalo_proto::ZPW_VER`].
pub const DEFAULT_ZPW_VER: u32 = zalo_proto::ZPW_VER;
/// `zpw_type` for the web bundle; Zalo PC overrides it per OS.
pub const ZPW_TYPE_WEB: u32 = 30;
pub const ZPW_TYPE_MAC: u32 = zalo_proto::ZpwType::Mac.code();
pub const ZPW_TYPE_WINDOWS: u32 = zalo_proto::ZpwType::Windows.code();
pub const ZPW_TYPE_LINUX: u32 = zalo_proto::ZpwType::Linux.code();

/// The `zpw_type` Zalo PC uses on this OS (main.js `iqBP`).
pub fn native_zpw_type() -> u32 {
    if cfg!(target_os = "macos") {
        ZPW_TYPE_MAC
    } else if cfg!(target_os = "windows") {
        ZPW_TYPE_WINDOWS
    } else {
        ZPW_TYPE_LINUX
    }
}

/// Identity of this client, sent with every request.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientInfo {
    pub zpw_ver: u32,
    pub zpw_type: u32,
    /// Device id (see [`crate::imei`]).
    pub imei: String,
    /// `os.hostname()` in the official client.
    pub computer_name: String,
    /// `vi` or `en`.
    pub language: String,
}

zalo_redact::redacted_debug!(struct ClientInfo { zpw_ver, zpw_type });

impl ClientInfo {
    pub fn new(imei: impl Into<String>, computer_name: impl Into<String>) -> Self {
        Self {
            zpw_ver: DEFAULT_ZPW_VER,
            zpw_type: native_zpw_type(),
            imei: imei.into(),
            computer_name: computer_name.into(),
            language: "vi".into(),
        }
    }

    /// `zpw_ver=..&zpw_type=..` (`_getCommonParams`).
    pub fn common_query(&self) -> [(String, String); 2] {
        [
            ("zpw_ver".into(), self.zpw_ver.to_string()),
            ("zpw_type".into(), self.zpw_type.to_string()),
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// A fully built HTTP request.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: Method,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    /// `application/x-www-form-urlencoded` body fields (POST).
    pub form: Option<Vec<(String, String)>>,
    /// A `multipart/form-data` body (POST uploads). Takes the place of `form`.
    pub multipart: Option<Multipart>,
    pub timeout: Option<Duration>,
}

/// Method, host and path only: the query, headers and body carry keys, cookies and text.
impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("host", &self.url.host_str())
            .field("path", &self.url.path())
            .finish_non_exhaustive()
    }
}

/// A raw HTTP response.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

zalo_redact::redacted_debug!(struct HttpResponse { status });

/// Failure below HTTP.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum TransportError {
    /// DNS, TCP or TLS failure: the request never reached the server.
    #[error("connect: {0}")]
    Connect(String),
    #[error("timed out")]
    Timeout,
    #[error("{0}")]
    Other(String),
}

/// Sends HTTP requests. Implementations must attach cookies from
/// [`Transport::cookie_jar`] and store every `Set-Cookie` they receive in it.
///
/// [`ReqwestTransport`] is the real one; tests use an in-memory fake.
pub trait Transport: Send + Sync {
    fn send(
        &self,
        req: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, TransportError>> + Send;
    fn cookie_jar(&self) -> &CookieJar;

    /// `GET url` and return the status and the raw body bytes, for binary
    /// downloads (Sync V2 batch files). Cookies from the jar are attached as
    /// for [`Transport::send`]. Transports that cannot download say so.
    fn get_bytes(
        &self,
        url: Url,
        timeout: Duration,
    ) -> impl Future<Output = Result<(u16, Vec<u8>), TransportError>> + Send {
        let _ = (url, timeout);
        async {
            Err(TransportError::Other(
                "this transport cannot download files".into(),
            ))
        }
    }

    /// [`Transport::get_bytes`] that reports `progress(bytes so far, total if known)` as the
    /// body arrives, for chat pictures, voice messages and files. A body longer than `max_bytes`
    /// is refused as soon as it is known to be (from `Content-Length`, else while it streams in).
    /// The default fetches the whole body with [`Transport::get_bytes`] and reports once at the
    /// end; [`ReqwestTransport`] reports per chunk.
    fn get_bytes_progress(
        &self,
        url: Url,
        timeout: Duration,
        max_bytes: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> impl Future<Output = Result<(u16, Vec<u8>), TransportError>> + Send {
        async move {
            let (status, body) = self.get_bytes(url, timeout).await?;
            let len = body.len() as u64;
            if (200..300).contains(&status) {
                if len > max_bytes {
                    return Err(TransportError::Other(format!("too large ({len} bytes)")));
                }
                progress(len, Some(len));
            }
            Ok((status, body))
        }
    }

    /// `GET url` into the file `dest` (created, replaced), reporting `progress(bytes so far,
    /// total if known)` as the body arrives, for downloads too big to hold in memory (videos).
    /// A body longer than `max_bytes` is refused (from `Content-Length` before downloading when
    /// the server sends it) and `dest` is removed. Returns the HTTP status; on a non-2xx status
    /// nothing is kept. The default goes through [`Transport::get_bytes`] (the whole body in
    /// memory, one progress call at the end); [`ReqwestTransport`] streams to disk.
    fn download(
        &self,
        url: Url,
        timeout: Duration,
        dest: &std::path::Path,
        max_bytes: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> impl Future<Output = Result<u16, TransportError>> + Send {
        async move {
            let (status, body) = self.get_bytes(url, timeout).await?;
            if !(200..300).contains(&status) {
                return Ok(status);
            }
            let len = body.len() as u64;
            if len > max_bytes {
                return Err(TransportError::Other(format!("too large ({len} bytes)")));
            }
            std::fs::write(dest, &body).map_err(|e| TransportError::Other(e.to_string()))?;
            progress(len, Some(len));
            Ok(status)
        }
    }
}

/// A shared transport (one connection pool and cookie jar for several
/// clients, or a test double the test keeps a handle to).
impl<T: Transport> Transport for std::sync::Arc<T> {
    fn send(
        &self,
        req: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, TransportError>> + Send {
        T::send(self, req)
    }

    fn cookie_jar(&self) -> &CookieJar {
        T::cookie_jar(self)
    }

    fn get_bytes(
        &self,
        url: Url,
        timeout: Duration,
    ) -> impl Future<Output = Result<(u16, Vec<u8>), TransportError>> + Send {
        T::get_bytes(self, url, timeout)
    }

    fn get_bytes_progress(
        &self,
        url: Url,
        timeout: Duration,
        max_bytes: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> impl Future<Output = Result<(u16, Vec<u8>), TransportError>> + Send {
        T::get_bytes_progress(self, url, timeout, max_bytes, progress)
    }

    fn download(
        &self,
        url: Url,
        timeout: Duration,
        dest: &std::path::Path,
        max_bytes: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> impl Future<Output = Result<u16, TransportError>> + Send {
        T::download(self, url, timeout, dest, max_bytes, progress)
    }
}

/// Where a request goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// `{active host of domain}{path}`, with failover.
    Domain(DomainType, String),
    /// An absolute URL (QR polling URLs, websocket-adjacent URLs).
    Url(String),
}

/// The common fields put at the start of the query string.
///
/// Observed on the wire (`docs/re/capture-2026-12-06-qr-login.md` §2.2):
/// the login calls `getServerInfo`, `reqqr` and `getLoginInfo` and the QR
/// long-polls carry none ([`CommonQuery::None`]); post-login session calls
/// (`keepalive`, `changefgtobg`, ...) carry `zpw_ver` and `zpw_type`
/// ([`CommonQuery::Version`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommonQuery {
    /// Nothing: the login calls and absolute poll URLs.
    None,
    /// `zpw_ver` and `zpw_type` (`_getCommonParams`), the default, for
    /// post-login session calls.
    Version,
    /// `zpw_ver`, `zpw_type` and `imei`. Never seen on the wire: no captured
    /// call has `imei` next to `zpw_ver`/`zpw_type` (capture ambiguity 4).
    /// Kept for the anti-censorship path (`pc-network.md` §1.5), unverified.
    VersionAndImei,
}

/// One Zalo API call, before encoding.
#[derive(Clone, PartialEq)]
pub struct ApiRequest {
    pub method: Method,
    pub target: Target,
    /// The signkey tag passed to the codec (`reqqr`, `getlogininfo`, ...).
    pub api: String,
    /// Plaintext params object, handed to the codec as JSON in field order.
    /// `None` sends no params.
    pub params: Option<Params>,
    /// Extra unsigned query fields, appended after the codec's fields.
    pub query: Vec<(String, String)>,
    /// Which common fields start the query string.
    pub common_query: CommonQuery,
    /// Decrypt a string `data` with the codec (`false` for plain endpoints).
    pub encrypted_response: bool,
    /// Retry on the next host after a 4xx/5xx (connect errors always retry).
    /// Defaults to `true` for GET and `false` for POST, so a POST that may
    /// have been processed is never sent twice.
    pub retry_on_status: bool,
    pub timeout: Option<Duration>,
    /// A `multipart/form-data` body. When set (POST), the codec's fields go
    /// in the query string, as the official uploads send them
    /// (`docs/re/attachments.md` §2), and the body is this.
    pub multipart: Option<Multipart>,
    /// POST with the codec's fields in the query string and no body (the official
    /// `updateAutoDeleteConvers` builds its URL that way).
    pub post_query: bool,
}

zalo_redact::redacted_debug!(struct ApiRequest { encrypted_response, retry_on_status, post_query });

impl ApiRequest {
    pub fn new(method: Method, target: Target) -> Self {
        Self {
            method,
            target,
            api: String::new(),
            params: None,
            query: Vec::new(),
            common_query: CommonQuery::Version,
            encrypted_response: true,
            retry_on_status: method == Method::Get,
            timeout: None,
            multipart: None,
            post_query: false,
        }
    }

    pub fn get(domain: DomainType, path: impl Into<String>) -> Self {
        Self::new(Method::Get, Target::Domain(domain, path.into()))
    }

    pub fn post(domain: DomainType, path: impl Into<String>) -> Self {
        Self::new(Method::Post, Target::Domain(domain, path.into()))
    }

    pub fn get_url(url: impl Into<String>) -> Self {
        Self::new(Method::Get, Target::Url(url.into()))
    }

    /// A request for an Appendix A command id.
    pub fn command(method: Method, command_id: u32) -> Option<Self> {
        let e = endpoints::by_command(command_id)?;
        Some(Self::new(
            method,
            Target::Domain(e.domain, e.path.to_owned()),
        ))
    }

    #[must_use]
    pub fn api(mut self, api: impl Into<String>) -> Self {
        self.api = api.into();
        self
    }

    #[must_use]
    pub fn params(mut self, params: Params) -> Self {
        self.params = Some(params);
        self
    }

    #[must_use]
    pub fn query(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.query.push((key.into(), value.into()));
        self
    }

    #[must_use]
    pub fn without_common_query(mut self) -> Self {
        self.common_query = CommonQuery::None;
        self
    }

    /// `zpw_ver`, `zpw_type` and `imei` in the query.
    #[must_use]
    pub fn with_imei_query(mut self) -> Self {
        self.common_query = CommonQuery::VersionAndImei;
        self
    }

    #[must_use]
    pub fn plain_response(mut self) -> Self {
        self.encrypted_response = false;
        self
    }

    #[must_use]
    pub fn retry_on_status(mut self, retry: bool) -> Self {
        self.retry_on_status = retry;
        self
    }

    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Sends `body` as `multipart/form-data`, with `params` in the query.
    #[must_use]
    pub fn multipart(mut self, body: Multipart) -> Self {
        self.multipart = Some(body);
        self
    }

    /// Puts the codec's fields in the query string of a POST that has no body.
    #[must_use]
    pub fn post_with_query_params(mut self) -> Self {
        self.post_query = true;
        self
    }

    /// Whether the codec's fields go in the query string.
    fn params_in_query(&self) -> bool {
        self.method == Method::Get || self.multipart.is_some() || self.post_query
    }
}

/// Zalo API client over a [`Transport`].
pub struct ApiClient<T> {
    transport: T,
    info: ClientInfo,
    hosts: Mutex<HostMap>,
    on_session_expired: Option<Arc<dyn Fn() + Send + Sync>>,
    ended: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl<T: Transport> ApiClient<T> {
    pub fn new(transport: T, info: ClientInfo, hosts: HostMap) -> Self {
        Self {
            transport,
            info,
            hosts: Mutex::new(hosts),
            on_session_expired: None,
            ended: None,
        }
    }

    /// Calls `f` whenever a [`Self::call`] fails with [`Error::SessionExpired`], so an app can
    /// notice an expired session from any request, not only the one that checks. `f` runs
    /// inside the call and must not block; it may run many times.
    #[must_use]
    pub fn with_session_expired_hook(mut self, f: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_session_expired = Some(Arc::new(f));
        self
    }

    /// Sends nothing more once `ended` says so (the account signed out here): whatever task
    /// still holds this client gets an error instead. `ended` must not block.
    #[must_use]
    pub fn with_end_check(mut self, ended: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.ended = Some(Arc::new(ended));
        self
    }

    fn check_not_ended(&self) -> Result<()> {
        if self.ended.as_ref().is_some_and(|ended| ended()) {
            return Err(TransportError::Connect("signed out".into()).into());
        }
        Ok(())
    }

    pub fn info(&self) -> &ClientInfo {
        &self.info
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn cookie_jar(&self) -> &CookieJar {
        self.transport.cookie_jar()
    }

    /// The host map. Do not hold the guard across an `.await`.
    pub fn hosts(&self) -> MutexGuard<'_, HostMap> {
        self.hosts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends `req` encoded with `codec` and returns the envelope's `data`,
    /// decrypted and parsed.
    pub async fn call(&self, req: &ApiRequest, codec: &dyn RequestCodec) -> Result<Value> {
        let encoded = match &req.params {
            Some(p) => codec.encode_params(&req.api, &p.to_json())?,
            None => EncodedParams::default(),
        };
        let resp = self.send_with_failover(req, &encoded).await?;
        let codec = req.encrypted_response.then_some(codec);
        let result = parse_envelope(&resp.body, codec, &encoded);
        if let (Err(e), Some(hook)) = (&result, &self.on_session_expired)
            && e.is_session_expired()
        {
            hook();
        }
        result
    }

    /// Sends `req` without params encoding or envelope handling and returns
    /// the raw response, whatever its status. Used for QR long-polls, where
    /// HTTP 408 means "still waiting".
    pub async fn call_raw(&self, req: &ApiRequest) -> Result<HttpResponse> {
        let url = self.build_url(req, &self.base_for(req)?, &EncodedParams::default())?;
        let http = Self::http_request(req, url, &EncodedParams::default());
        self.check_not_ended()?;
        Ok(self.transport.send(http).await?)
    }

    fn base_for(&self, req: &ApiRequest) -> Result<String> {
        match &req.target {
            Target::Domain(d, _) => self.hosts().active_host(*d).ok_or(Error::NoHost(*d)),
            Target::Url(u) => Ok(u.clone()),
        }
    }

    async fn send_with_failover(
        &self,
        req: &ApiRequest,
        encoded: &EncodedParams,
    ) -> Result<HttpResponse> {
        let attempts = match &req.target {
            Target::Domain(d, _) => self.hosts().host_count(*d).max(1),
            Target::Url(_) => 1,
        };
        let mut attempt = 0;
        loop {
            attempt += 1;
            let base = self.base_for(req)?;
            let url = self.build_url(req, &base, encoded)?;
            let http = Self::http_request(req, url, encoded);
            let domain = match &req.target {
                Target::Domain(d, _) => Some(*d),
                Target::Url(_) => None,
            };
            let can_retry = attempt < attempts;
            self.check_not_ended()?;
            match self.transport.send(http).await {
                Err(TransportError::Connect(msg)) => {
                    let switched = domain.is_some_and(|d| self.hosts().report_failure(d, &base));
                    if !(switched && can_retry) {
                        return Err(TransportError::Connect(msg).into());
                    }
                }
                Err(e) => return Err(e.into()),
                Ok(resp) if resp.status >= 400 => {
                    let switched = domain.is_some_and(|d| self.hosts().report_failure(d, &base));
                    if !(switched && can_retry && req.retry_on_status) {
                        return Err(Error::Http {
                            status: resp.status,
                            body: resp.body,
                        });
                    }
                }
                Ok(resp) => return Ok(resp),
            }
        }
    }

    fn build_url(&self, req: &ApiRequest, base: &str, encoded: &EncodedParams) -> Result<Url> {
        let raw = match &req.target {
            Target::Domain(_, path) => format!("{base}{path}"),
            Target::Url(_) => base.to_owned(),
        };
        let mut url = Url::parse(&raw).map_err(|e| Error::Url(format!("{raw}: {e}")))?;
        let mut pairs: Vec<(String, String)> = Vec::new();
        if req.common_query != CommonQuery::None {
            pairs.extend(self.info.common_query());
        }
        if req.common_query == CommonQuery::VersionAndImei {
            pairs.push(("imei".into(), self.info.imei.clone()));
        }
        if req.params_in_query() {
            pairs.extend(encoded.fields.iter().cloned());
        }
        pairs.extend(req.query.iter().cloned());
        if !pairs.is_empty() {
            let mut q = url.query_pairs_mut();
            for (k, v) in &pairs {
                q.append_pair(k, v);
            }
        }
        Ok(url)
    }

    fn http_request(req: &ApiRequest, url: Url, encoded: &EncodedParams) -> HttpRequest {
        let form =
            (req.method == Method::Post && !req.params_in_query()).then(|| encoded.fields.clone());
        HttpRequest {
            method: req.method,
            url,
            headers: Vec::new(),
            form,
            multipart: req.multipart.clone(),
            timeout: req.timeout,
        }
    }
}

/// Unwraps `{error_code, error_message, data}` with
/// [`zalo_proto::session`]'s decoder.
///
/// A non-zero code (`error_code`, a numeric string, or `error` when
/// `error_code` is absent) becomes [`Error::Api`]. A string `data` is
/// decrypted with `codec` (when given): an inner envelope is checked the same
/// way and its `data` returned, other JSON is returned as-is, and text that is
/// not JSON comes back as a string. Any other `data` is returned as-is.
pub fn parse_envelope(
    body: &str,
    codec: Option<&dyn RequestCodec>,
    encoded: &EncodedParams,
) -> Result<Value> {
    // The body is from outside: a panic (an overflow is one) fails this call, nothing more.
    zalo_redact::catching(AssertUnwindSafe(|| unwrap_envelope(body, codec, encoded)))
        .unwrap_or_else(|_| Err(Error::Envelope("the response could not be read".into())))
}

fn unwrap_envelope(
    body: &str,
    codec: Option<&dyn RequestCodec>,
    encoded: &EncodedParams,
) -> Result<Value> {
    match (envelope::decode_outer(body.as_bytes())?, codec) {
        (Value::String(s), Some(codec)) => Ok(envelope::decode_inner(
            &codec.decode_response(encoded, &s)?,
        )?),
        (data, _) => Ok(data),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ApiCode;
    use crate::testing::{FakeSession, ScriptedTransport};
    use serde_json::json;

    fn client(t: ScriptedTransport, hosts: HostMap) -> ApiClient<ScriptedTransport> {
        let mut info = ClientInfo::new("imei-1", "box");
        info.zpw_type = ZPW_TYPE_LINUX;
        ApiClient::new(t, info, hosts)
    }

    fn chat_hosts() -> HostMap {
        HostMap::from_login(&json!({
            "zpw_service_map_v3": { "chat": ["https://a.chat", "https://b.chat"] }
        }))
    }

    #[tokio::test]
    async fn get_bytes_progress_reports_and_enforces_the_cap() {
        let t = ScriptedTransport::new();
        t.serve_bytes("https://f.test/ok", 200, b"0123456789".to_vec());
        t.serve_bytes("https://f.test/gone", 404, b"nope".to_vec());
        let seen = Mutex::new(Vec::new());
        let progress = |done, total| seen.lock().unwrap().push((done, total));
        let url = |u: &str| Url::parse(u).unwrap();
        let secs = Duration::from_secs(1);
        let (status, body) = t
            .get_bytes_progress(url("https://f.test/ok"), secs, 100, &progress)
            .await
            .unwrap();
        assert_eq!((status, body), (200, b"0123456789".to_vec()));
        assert_eq!(*seen.lock().unwrap(), vec![(10, Some(10))]);
        // Too big: refused. A failing status passes through without progress.
        let err = t
            .get_bytes_progress(url("https://f.test/ok"), secs, 5, &progress)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("too large"), "{err}");
        let (status, _) = t
            .get_bytes_progress(url("https://f.test/gone"), secs, 100, &progress)
            .await
            .unwrap();
        assert_eq!(status, 404);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn download_writes_a_file_reports_progress_and_enforces_the_cap() {
        let dir = crate::testing::TempDir::new("download");
        let t = ScriptedTransport::new();
        t.serve_bytes("https://f.test/ok", 200, b"0123456789".to_vec());
        t.serve_bytes("https://f.test/gone", 404, b"nope".to_vec());
        let seen = Mutex::new(Vec::new());
        let progress = |done, total| seen.lock().unwrap().push((done, total));
        let dest = dir.path().join("a.bin");
        let url = |u: &str| Url::parse(u).unwrap();
        let secs = Duration::from_secs(1);
        let status = t
            .download(url("https://f.test/ok"), secs, &dest, 100, &progress)
            .await
            .unwrap();
        assert_eq!(status, 200);
        assert_eq!(std::fs::read(&dest).unwrap(), b"0123456789");
        assert_eq!(*seen.lock().unwrap(), vec![(10, Some(10))]);
        // Over the cap: refused, nothing written.
        let small = dir.path().join("b.bin");
        let err = t
            .download(url("https://f.test/ok"), secs, &small, 5, &progress)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("too large"), "{err}");
        assert!(!small.exists());
        // A failing status keeps nothing.
        let none = dir.path().join("c.bin");
        let status = t
            .download(url("https://f.test/gone"), secs, &none, 100, &progress)
            .await
            .unwrap();
        assert_eq!(status, 404);
        assert!(!none.exists());
    }

    #[tokio::test]
    async fn get_builds_query_and_decodes_two_layer_envelope() {
        let t = ScriptedTransport::new();
        let inner = r#"{"error_code":0,"error_message":"","data":{"ok":1}}"#;
        t.push_ok(
            "https://a.chat/api/message/typing",
            200,
            &json!({
                "error_code": 0, "error_message": "", "data": format!("s:{inner}")
            })
            .to_string(),
        );
        let c = client(t, chat_hosts());
        let req = ApiRequest::get(DomainType::Chat, "/api/message/typing")
            .params(Params::new().with("toid", "1"))
            .query("nretry", "0");
        let data = c.call(&req, &FakeSession).await.unwrap();
        assert_eq!(data, json!({"ok": 1}));
        let sent = c.transport().requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].url.as_str(),
            "https://a.chat/api/message/typing?zpw_ver=698&zpw_type=25&params=s%3A%7B%22toid%22%3A%221%22%7D&nretry=0"
        );
        assert!(sent[0].form.is_none());
    }

    #[tokio::test]
    async fn post_puts_params_in_form_body() {
        let t = ScriptedTransport::new();
        t.push_ok(
            "https://a.chat/api/message/sms",
            200,
            r#"{"error_code":0,"data":{"msgId":"9"}}"#,
        );
        let c = client(t, chat_hosts());
        let req = ApiRequest::command(Method::Post, 11151)
            .unwrap()
            .params(Params::new().with("message", "hi"));
        let data = c.call(&req, &FakeSession).await.unwrap();
        assert_eq!(data["msgId"], "9");
        let sent = c.transport().requests();
        assert_eq!(
            sent[0].url.as_str(),
            "https://a.chat/api/message/sms?zpw_ver=698&zpw_type=25"
        );
        assert_eq!(
            sent[0].form,
            Some(vec![(
                "params".to_owned(),
                r#"s:{"message":"hi"}"#.to_owned()
            )])
        );
    }

    #[tokio::test]
    async fn multipart_post_puts_params_in_query_and_parts_in_body() {
        let t = ScriptedTransport::new();
        t.push_ok(
            "https://a.chat/api/up",
            200,
            r#"{"error_code":0,"data":{"ok":1}}"#,
        );
        let c = client(t, chat_hosts());
        let body = Multipart::with_boundary("B").part(Part::file(
            "chunkContent",
            "a.jpg",
            "application/octet-stream",
            b"xy".to_vec(),
        ));
        let req = ApiRequest::post(DomainType::Chat, "/api/up")
            .params(Params::new().with("chunkId", 1))
            .query("type", "2")
            .multipart(body.clone());
        assert_eq!(c.call(&req, &FakeSession).await.unwrap(), json!({"ok": 1}));
        let sent = c.transport().requests();
        assert_eq!(
            sent[0].url.as_str(),
            "https://a.chat/api/up?zpw_ver=698&zpw_type=25&params=s%3A%7B%22chunkId%22%3A1%7D&type=2"
        );
        assert!(sent[0].form.is_none());
        assert_eq!(sent[0].multipart, Some(body));
    }

    #[tokio::test]
    async fn outer_and_inner_error_codes_map_to_api_errors() {
        let t = ScriptedTransport::new();
        t.push_ok(
            "https://a.chat/",
            200,
            r#"{"error_code":18060,"error_message":"Invalid encryption protocol","data":null}"#,
        );
        t.push_ok("https://a.chat/", 200, &json!({
            "error_code": 0,
            "data": "s:{\"error_code\":18022,\"error_message\":\"Invalid Signature\",\"data\":null}"
        }).to_string());
        t.push_ok("https://a.chat/", 200, "<html>");
        let c = client(t, chat_hosts());
        let req = ApiRequest::get(DomainType::Chat, "/x").params(Params::new());
        let e = c.call(&req, &FakeSession).await.unwrap_err();
        assert_eq!(e.api_code(), Some(ApiCode::InvalidEncryptionProtocol));
        let e = c.call(&req, &FakeSession).await.unwrap_err();
        assert_eq!(e.api_code(), Some(ApiCode::InvalidSignature));
        let e = c.call(&req, &FakeSession).await.unwrap_err();
        assert!(matches!(e, Error::Envelope(_)), "{e:?}");
    }

    #[tokio::test]
    async fn the_hook_hears_about_expiry_only() {
        let t = ScriptedTransport::new();
        t.push_ok(
            "https://a.chat/",
            200,
            r#"{"error_code":600,"error_message":"k"}"#,
        );
        t.push_ok(
            "https://a.chat/",
            200,
            r#"{"error_code":18060,"error_message":"x"}"#,
        );
        t.push_ok("https://a.chat/", 200, r#"{"error_code":0,"data":1}"#);
        let heard = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let h = heard.clone();
        let c = client(t, chat_hosts()).with_session_expired_hook(move || {
            h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        let req = ApiRequest::get(DomainType::Chat, "/x").params(Params::new());
        for _ in 0..3 {
            let _ = c.call(&req, &FakeSession).await;
        }
        assert_eq!(heard.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A task that outlived the sign-out still holds the client: it sends nothing.
    #[tokio::test]
    async fn an_ended_client_sends_nothing() {
        let t = ScriptedTransport::new();
        t.push_ok("https://a.chat/", 200, r#"{"error_code":0,"data":1}"#);
        let c = client(t, chat_hosts()).with_end_check(|| true);
        let req = ApiRequest::get(DomainType::Chat, "/x").params(Params::new());
        assert!(c.call(&req, &FakeSession).await.is_err());
        assert!(c.call_raw(&req).await.is_err());
        assert!(c.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn expiry_codes_map_to_session_expired() {
        let t = ScriptedTransport::new();
        t.push_ok(
            "https://a.chat/",
            200,
            r#"{"error_code":600,"error_message":"kickout","data":null}"#,
        );
        t.push_ok(
            "https://a.chat/",
            200,
            &json!({
                "error_code": 0,
                "data": "s:{\"error_code\":102,\"error_message\":\"session timeout\",\"data\":null}"
            })
            .to_string(),
        );
        let c = client(t, chat_hosts());
        let req = ApiRequest::get(DomainType::Chat, "/x").params(Params::new());
        let e = c.call(&req, &FakeSession).await.unwrap_err();
        assert!(
            matches!(
                &e,
                Error::SessionExpired {
                    code: ApiCode::Kickout,
                    ..
                }
            ),
            "{e:?}"
        );
        let e = c.call(&req, &FakeSession).await.unwrap_err();
        assert!(
            matches!(
                &e,
                Error::SessionExpired {
                    code: ApiCode::SessionTimeout,
                    ..
                }
            ),
            "{e:?}"
        );
    }

    #[tokio::test]
    async fn connect_error_fails_over_to_next_host() {
        let t = ScriptedTransport::new();
        t.push_err("https://a.chat/", TransportError::Connect("refused".into()));
        t.push_ok("https://b.chat/", 200, r#"{"error_code":0,"data":{"n":2}}"#);
        let c = client(t, chat_hosts());
        let req = ApiRequest::get(DomainType::Chat, "/y");
        assert_eq!(c.call(&req, &FakeSession).await.unwrap(), json!({"n": 2}));
        assert_eq!(
            c.hosts().active_host(DomainType::Chat).as_deref(),
            Some("https://b.chat")
        );
    }

    #[tokio::test]
    async fn http_5xx_retries_get_but_not_post() {
        let t = ScriptedTransport::new();
        t.push_ok("https://a.chat/", 502, "bad gateway");
        t.push_ok("https://b.chat/", 200, r#"{"error_code":0,"data":1}"#);
        let c = client(t, chat_hosts());
        let req = ApiRequest::get(DomainType::Chat, "/z");
        assert_eq!(c.call(&req, &FakeSession).await.unwrap(), json!(1));

        // POST: the host is switched for later calls, but the request is not resent.
        let t = ScriptedTransport::new();
        t.push_ok("https://a.chat/", 500, "oops");
        let c = client(t, chat_hosts());
        let req = ApiRequest::post(DomainType::Chat, "/z").params(Params::new());
        let e = c.call(&req, &FakeSession).await.unwrap_err();
        assert!(matches!(e, Error::Http { status: 500, .. }), "{e:?}");
        assert_eq!(
            c.hosts().active_host(DomainType::Chat).as_deref(),
            Some("https://b.chat")
        );
        assert_eq!(c.transport().requests().len(), 1);
    }

    #[tokio::test]
    async fn all_hosts_down_reports_last_error() {
        let t = ScriptedTransport::new();
        t.push_err("https://a.chat/", TransportError::Connect("down".into()));
        t.push_err("https://b.chat/", TransportError::Connect("down".into()));
        let c = client(t, chat_hosts());
        let e = c
            .call(&ApiRequest::get(DomainType::Chat, "/"), &FakeSession)
            .await
            .unwrap_err();
        assert!(
            matches!(e, Error::Transport(TransportError::Connect(_))),
            "{e:?}"
        );
        assert_eq!(c.transport().requests().len(), 2);
    }

    #[tokio::test]
    async fn imei_query_and_raw_calls() {
        let t = ScriptedTransport::new();
        t.push_ok(
            "https://wpa.zaloapp.com/api/login/x?zpw_ver=698&zpw_type=25&imei=imei-1&a=b",
            408,
            "",
        );
        let c = client(t, HostMap::new());
        let req = ApiRequest::get(DomainType::Auth, "/api/login/x")
            .with_imei_query()
            .query("a", "b");
        let resp = c.call_raw(&req).await.unwrap();
        assert_eq!(resp.status, 408);
    }

    #[tokio::test]
    async fn unknown_domain_has_no_host() {
        let c = client(ScriptedTransport::new(), HostMap::new());
        let e = c
            .call(&ApiRequest::get(DomainType::Profile, "/p"), &FakeSession)
            .await
            .unwrap_err();
        assert!(matches!(e, Error::NoHost(DomainType::Profile)));
    }

    #[test]
    fn plain_data_is_passed_through() {
        let enc = EncodedParams::default();
        let v = parse_envelope(r#"{"error_code":0,"data":"plain"}"#, None, &enc).unwrap();
        assert_eq!(v, json!("plain"));
        let e = parse_envelope(r#"{"error_code":"19000","error_message":"x"}"#, None, &enc)
            .unwrap_err();
        assert_eq!(e.api_code(), Some(ApiCode::EncryptionRefused));
        // `error` stands in for a missing `error_code` (QR confirm "waiting").
        let e = parse_envelope(r#"{"error":-10,"errorMsg":"wait"}"#, None, &enc).unwrap_err();
        assert_eq!(e.api_code(), Some(ApiCode::QrPending));
        assert_eq!(e.to_string(), "Zalo error -10: wait");
        let e = parse_envelope(r#"{"data":1}"#, None, &enc).unwrap_err();
        assert!(matches!(e, Error::Envelope(_)), "{e:?}");
        // Decrypted text that is not JSON is returned as a string.
        let v = parse_envelope(
            r#"{"error_code":0,"data":"s:hello"}"#,
            Some(&FakeSession),
            &enc,
        )
        .unwrap();
        assert_eq!(v, json!("hello"));
    }
}

#[cfg(test)]
mod panic_tests {
    use super::*;
    use crate::codec::CodecError;

    struct Panics;

    impl RequestCodec for Panics {
        fn encode_params(&self, _: &str, _: &str) -> Result<EncodedParams, CodecError> {
            Ok(EncodedParams::default())
        }
        fn decode_response(&self, _: &EncodedParams, _: &str) -> Result<String, CodecError> {
            panic!("a fault in reading the answer");
        }
    }

    #[test]
    fn a_panic_while_reading_a_response_is_an_error() {
        let body = r#"{"error_code":0,"data":"x"}"#;
        let read = parse_envelope(body, Some(&Panics), &EncodedParams::default());
        assert!(matches!(read, Err(Error::Envelope(_))));
    }
}
