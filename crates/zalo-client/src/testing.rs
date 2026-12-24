//! Test doubles: a scripted in-memory transport, fake codecs, an in-memory
//! secret backend and a temp dir. No network, no real crypto.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::codec::{CodecError, EncodedParams, RequestCodec, json_object_fields};
use crate::error::{Error, Result};
use crate::http::{CookieJar, HttpRequest, HttpResponse, Transport, TransportError};
use crate::session::SecretBackend;

type Responder = Box<dyn FnOnce(&HttpRequest) -> Result<HttpResponse, TransportError> + Send>;
type Route = Box<dyn Fn(&HttpRequest) -> Result<HttpResponse, TransportError> + Send + Sync>;

struct Scripted {
    url_prefix: String,
    result: Responder,
    set_cookies: Vec<String>,
}

/// Answers requests from a queue, checking each URL against an expected
/// prefix, and records every request. Standing routes ([`Self::route`])
/// answer matching requests before the queue is consulted, for calls whose
/// timing a test does not control (receipts sent in the background).
#[derive(Default)]
pub struct ScriptedTransport {
    script: Mutex<VecDeque<Scripted>>,
    routes: Mutex<Vec<(String, Route)>>,
    log: Mutex<Vec<HttpRequest>>,
    files: Mutex<HashMap<String, (u16, Vec<u8>)>>,
    downloads: Mutex<Vec<String>>,
    heads: Mutex<Vec<String>>,
    held: Mutex<HashMap<String, tokio::sync::oneshot::Receiver<()>>>,
    held_calls: Mutex<Vec<(String, tokio::sync::oneshot::Receiver<()>)>>,
    jar: CookieJar,
}

impl ScriptedTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// A transport that stores cookies in `jar`.
    pub fn with_jar(jar: CookieJar) -> Self {
        Self {
            jar,
            ..Self::default()
        }
    }

    /// Answers every request whose URL starts with `url_prefix` with
    /// `f(request)`, for as long as the transport lives, ahead of the queue.
    pub fn route(
        &self,
        url_prefix: &str,
        f: impl Fn(&HttpRequest) -> Result<HttpResponse, TransportError> + Send + Sync + 'static,
    ) {
        self.routes
            .lock()
            .unwrap()
            .push((url_prefix.to_owned(), Box::new(f)));
    }

    /// The requests sent so far whose URL starts with `url_prefix`.
    pub fn requests_to(&self, url_prefix: &str) -> Vec<HttpRequest> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.url.as_str().starts_with(url_prefix))
            .cloned()
            .collect()
    }

    pub fn push_ok(&self, url_prefix: &str, status: u16, body: &str) {
        self.push_with_cookies(url_prefix, status, body, &[]);
    }

    pub fn push_with_cookies(
        &self,
        url_prefix: &str,
        status: u16,
        body: &str,
        set_cookies: &[&str],
    ) {
        let body = body.to_owned();
        self.script.lock().unwrap().push_back(Scripted {
            url_prefix: url_prefix.into(),
            result: Box::new(move |_| Ok(HttpResponse { status, body })),
            set_cookies: set_cookies.iter().map(|s| (*s).to_owned()).collect(),
        });
    }

    pub fn push_err(&self, url_prefix: &str, err: TransportError) {
        self.script.lock().unwrap().push_back(Scripted {
            url_prefix: url_prefix.into(),
            result: Box::new(move |_| Err(err)),
            set_cookies: Vec::new(),
        });
    }

    /// Answers the next request with `f(request)`: a fake server that can
    /// read (and decrypt) what the client sent.
    pub fn push_fn(
        &self,
        url_prefix: &str,
        f: impl FnOnce(&HttpRequest) -> Result<HttpResponse, TransportError> + Send + 'static,
    ) {
        self.script.lock().unwrap().push_back(Scripted {
            url_prefix: url_prefix.into(),
            result: Box::new(f),
            set_cookies: Vec::new(),
        });
    }

    pub fn requests(&self) -> Vec<HttpRequest> {
        self.log.lock().unwrap().clone()
    }

    pub fn remaining(&self) -> usize {
        self.script.lock().unwrap().len()
    }

    /// Serves `body` with `status` to every [`Transport::get_bytes`] of `url`.
    pub fn serve_bytes(&self, url: &str, status: u16, body: Vec<u8>) {
        self.files
            .lock()
            .unwrap()
            .insert(url.to_owned(), (status, body));
    }

    /// Keeps the next [`Transport::get_bytes`] of `url` waiting (already listed in
    /// [`Self::downloads`]) until the returned sender is used or dropped.
    pub fn hold_bytes(&self, url: &str) -> tokio::sync::oneshot::Sender<()> {
        let (release, held) = tokio::sync::oneshot::channel();
        self.held.lock().unwrap().insert(url.to_owned(), held);
        release
    }

    /// Keeps the next request whose URL starts with `url_prefix` waiting (already listed in
    /// [`Self::requests`]) until the returned sender is used or dropped.
    pub fn hold(&self, url_prefix: &str) -> tokio::sync::oneshot::Sender<()> {
        let (release, held) = tokio::sync::oneshot::channel();
        self.held_calls
            .lock()
            .unwrap()
            .push((url_prefix.to_owned(), held));
        release
    }

    /// The URLs fetched with [`Transport::get_bytes`], in order.
    pub fn downloads(&self) -> Vec<String> {
        self.downloads.lock().unwrap().clone()
    }

    /// The URLs asked with [`Transport::head`], in order.
    pub fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }
}

impl Transport for ScriptedTransport {
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let url = req.url.clone();
        self.log.lock().unwrap().push(req.clone());
        let held = {
            let mut held = self.held_calls.lock().unwrap();
            let at = held.iter().position(|(p, _)| url.as_str().starts_with(p));
            at.map(|at| held.remove(at).1)
        };
        if let Some(held) = held {
            let _ = held.await;
        }
        {
            let routes = self.routes.lock().unwrap();
            if let Some((_, f)) = routes.iter().find(|(p, _)| url.as_str().starts_with(p)) {
                return f(&req);
            }
        }
        let Some(next) = self.script.lock().unwrap().pop_front() else {
            return Err(TransportError::Other(format!("script exhausted at {url}")));
        };
        if !url.as_str().starts_with(&next.url_prefix) {
            return Err(TransportError::Other(format!(
                "expected a request to {}, got {url}",
                next.url_prefix
            )));
        }
        for c in &next.set_cookies {
            self.jar.store_set_cookie(&url, c);
        }
        (next.result)(&req)
    }

    fn cookie_jar(&self) -> &CookieJar {
        &self.jar
    }

    /// Announces the length of what [`Self::serve_bytes`] serves at `url`.
    async fn head(
        &self,
        url: url::Url,
        _timeout: std::time::Duration,
    ) -> Result<(u16, Option<u64>), TransportError> {
        self.heads.lock().unwrap().push(url.to_string());
        self.files
            .lock()
            .unwrap()
            .get(url.as_str())
            .map(|(status, body)| (*status, Some(body.len() as u64)))
            .ok_or_else(|| TransportError::Other(format!("no file served at {url}")))
    }

    async fn get_bytes(
        &self,
        url: url::Url,
        _timeout: std::time::Duration,
    ) -> Result<(u16, Vec<u8>), TransportError> {
        self.downloads.lock().unwrap().push(url.to_string());
        let held = self.held.lock().unwrap().remove(url.as_str());
        if let Some(held) = held {
            let _ = held.await;
        }
        self.files
            .lock()
            .unwrap()
            .get(url.as_str())
            .cloned()
            .ok_or_else(|| TransportError::Other(format!("no file served at {url}")))
    }
}

/// Stands in for the `ParamCipher` codec: `params = "p:" + json`, and checks
/// that the response is decoded with the request's own `zcid`.
pub struct FakePreLogin;

impl RequestCodec for FakePreLogin {
    fn encode_params(&self, api: &str, json: &str) -> Result<EncodedParams, CodecError> {
        Ok(EncodedParams::new(vec![
            ("zcid".into(), "ZCID".into()),
            ("zcid_ext".into(), "ext".into()),
            ("enc_ver".into(), "v2".into()),
            ("params".into(), format!("p:{json}")),
            ("type".into(), "25".into()),
            ("client_version".into(), "698".into()),
            ("signkey".into(), format!("sig:{api}")),
        ]))
    }

    fn decode_response(&self, request: &EncodedParams, data: &str) -> Result<String, CodecError> {
        if request.get("zcid") != Some("ZCID") {
            return Err(CodecError::Decode("no zcid in request".into()));
        }
        data.strip_prefix("p:")
            .map(str::to_owned)
            .ok_or_else(|| CodecError::Decode(format!("not pre-login data: {data}")))
    }
}

/// Stands in for the signed-plain codec.
pub struct FakePlain;

impl RequestCodec for FakePlain {
    fn encode_params(&self, api: &str, json: &str) -> Result<EncodedParams, CodecError> {
        let mut fields = json_object_fields(json)?;
        fields.push(("signkey".into(), format!("sig:{api}")));
        Ok(EncodedParams::new(fields))
    }

    fn decode_response(&self, _: &EncodedParams, data: &str) -> Result<String, CodecError> {
        Ok(data.to_owned())
    }
}

/// Stands in for the session codec: `params = "s:" + json`.
pub struct FakeSession;

impl RequestCodec for FakeSession {
    fn encode_params(&self, _: &str, json: &str) -> Result<EncodedParams, CodecError> {
        Ok(EncodedParams::new(vec![(
            "params".into(),
            format!("s:{json}"),
        )]))
    }

    fn decode_response(&self, _: &EncodedParams, data: &str) -> Result<String, CodecError> {
        data.strip_prefix("s:")
            .map(str::to_owned)
            .ok_or_else(|| CodecError::Decode(format!("not session data: {data}")))
    }
}

/// In-memory [`SecretBackend`]; `failing()` rejects every write.
#[derive(Clone, Default)]
pub struct MemorySecrets {
    map: Arc<Mutex<HashMap<String, String>>>,
    fail: bool,
}

impl MemorySecrets {
    pub fn failing() -> Self {
        Self {
            fail: true,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.map.lock().unwrap().is_empty()
    }
}

impl SecretBackend for MemorySecrets {
    fn get(&self, account: &str) -> Result<Option<String>> {
        Ok(self.map.lock().unwrap().get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> Result<()> {
        if self.fail {
            return Err(Error::Storage("backend unavailable".into()));
        }
        self.map
            .lock()
            .unwrap()
            .insert(account.into(), secret.into());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<()> {
        self.map.lock().unwrap().remove(account);
        Ok(())
    }
}

/// A directory under the system temp dir, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zalo-client-test-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
