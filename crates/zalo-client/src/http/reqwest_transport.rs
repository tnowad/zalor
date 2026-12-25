//! The real [`Transport`]: reqwest with rustls and the shared [`CookieJar`].

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, COOKIE, HeaderMap, HeaderName, HeaderValue, LOCATION};
use url::Url;

use super::{CookieJar, HttpRequest, HttpResponse, Method, Transport, TransportError, guard};

/// Connect timeout for every request.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default overall timeout; QR long-polls pass their own.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(35);

/// Longest API answer read; real ones are a few megabytes at most.
const MAX_RESPONSE_BYTES: u64 = 64 << 20;
/// Longest download held in memory when the caller names no limit (Sync V2 batch files).
const MAX_DOWNLOAD_BYTES: u64 = 256 << 20;
/// The URL fragment that keeps a download on Zalo's hosts, every redirect included (the same
/// text as `zalor_model::links::ZALO_ONLY`).
pub const ZALO_ONLY: &str = "zalor-zalo-only";
/// What the error of a [`ZALO_ONLY`] download sent elsewhere starts with; the host follows.
pub const NOT_ZALO: &str = "refused: not a Zalo host: ";

/// Most redirects a download follows (reqwest's own default).
const MAX_REDIRECTS: usize = 10;

/// A reqwest client (rustls, cookies from the shared jar).
#[derive(Debug, Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
    /// For downloads: follows no redirect by itself and stores no cookie.
    downloads: reqwest::Client,
    jar: CookieJar,
    /// A proxy is configured, so it, not the download client, resolves host names.
    behind_proxy: bool,
    /// Downloads from this machine are refused unless a test sets this.
    loopback: bool,
}

impl ReqwestTransport {
    /// Builds a client that sends `user_agent` and `default_headers` (for
    /// example `Origin` / `Referer`) on every request.
    pub fn new(
        user_agent: &str,
        default_headers: &[(&str, &str)],
        jar: CookieJar,
    ) -> Result<Self, TransportError> {
        Self::build(user_agent, default_headers, jar, false)
    }

    /// `loopback` is for tests: downloads may reach this machine, and no proxy is used.
    fn build(
        user_agent: &str,
        default_headers: &[(&str, &str)],
        jar: CookieJar,
        loopback: bool,
    ) -> Result<Self, TransportError> {
        let mut headers = HeaderMap::new();
        for (k, v) in default_headers {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|e| TransportError::Other(e.to_string()))?;
            let value =
                HeaderValue::from_str(v).map_err(|e| TransportError::Other(e.to_string()))?;
            headers.insert(name, value);
        }
        let builder = || {
            reqwest::Client::builder()
                .use_rustls_tls()
                .user_agent(user_agent)
                .default_headers(headers.clone())
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
        };
        let build =
            |b: reqwest::ClientBuilder| b.build().map_err(|e| TransportError::Other(e.to_string()));
        let client = build(builder().cookie_provider(Arc::new(jar.clone())))?;
        let proxies = if loopback {
            Vec::new()
        } else {
            guard::proxy_hosts(|name| std::env::var(name).ok())
        };
        let behind_proxy = !proxies.is_empty();
        let mut downloads = builder()
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(guard::Resolver { proxies, loopback }));
        if loopback {
            downloads = downloads.no_proxy();
        }
        let downloads = build(downloads)?;
        Ok(Self {
            client,
            downloads,
            jar,
            behind_proxy,
            loopback,
        })
    }

    /// `GET url`, checking the address of the request and of every redirect (see [`guard`]).
    /// The address may be one a message names, so cookies go only where [`download_cookie`]
    /// allows, hop by hop; answers cannot add to the jar.
    async fn fetch(
        &self,
        mut url: Url,
        timeout: Duration,
    ) -> Result<reqwest::Response, TransportError> {
        // Asked for without the user doing anything: it stays with Zalo, or is not fetched.
        let zalo_only = url.fragment() == Some(ZALO_ONLY);
        for _ in 0..=MAX_REDIRECTS {
            if zalo_only && !stays_with_zalo(&url) {
                let host = url.host_str().unwrap_or_default();
                return Err(TransportError::Other(format!("{NOT_ZALO}{host}")));
            }
            guard::check(&url, self.loopback, self.behind_proxy)
                .await
                .map_err(|why| TransportError::Other(format!("refused: {why}")))?;
            let mut rb = self.downloads.get(url.clone()).timeout(timeout);
            if let Some(cookie) = download_cookie(&self.jar, &url) {
                rb = rb.header(COOKIE, cookie);
            }
            let resp = rb.send().await.map_err(|e| download_error(&e))?;
            if !matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(resp);
            }
            let Some(next) = resp
                .headers()
                .get(LOCATION)
                .and_then(|l| l.to_str().ok())
                .and_then(|l| url.join(l).ok())
            else {
                return Ok(resp);
            };
            check_redirect(&url, &next)?;
            url = next;
        }
        Err(TransportError::Other("too many redirects".into()))
    }
}

/// What was asked for over https is not fetched over plain http because a server says so.
fn check_redirect(from: &Url, to: &Url) -> Result<(), TransportError> {
    if from.scheme() == "https" && to.scheme() != "https" {
        return Err(TransportError::Other(
            "refused: redirect from https to plain http".into(),
        ));
    }
    Ok(())
}

impl Transport for ReqwestTransport {
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let mut rb = match req.method {
            Method::Get => self.client.get(req.url),
            Method::Post => self.client.post(req.url),
        };
        for (k, v) in &req.headers {
            rb = rb.header(k.as_str(), v.as_str());
        }
        if let Some(form) = &req.form {
            let body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form)
                .finish();
            rb = rb
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(body);
        } else if let Some(m) = &req.multipart {
            rb = rb.header(CONTENT_TYPE, m.content_type()).body(m.encode());
        }
        if let Some(t) = req.timeout {
            rb = rb.timeout(t);
        }
        let resp = rb.send().await.map_err(|e| map_err(&e))?;
        let status = resp.status().as_u16();
        // What `Response::text` does for UTF-8, the only charset Zalo sends, with a limit.
        let bytes = read_limited(resp, MAX_RESPONSE_BYTES).await?;
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let body = String::from_utf8_lossy(bytes).into_owned();
        Ok(HttpResponse { status, body })
    }

    fn cookie_jar(&self) -> &CookieJar {
        &self.jar
    }

    async fn get_bytes(
        &self,
        url: url::Url,
        timeout: Duration,
    ) -> Result<(u16, Vec<u8>), TransportError> {
        let resp = self.fetch(url, timeout).await?;
        let status = resp.status().as_u16();
        let body = read_limited(resp, MAX_DOWNLOAD_BYTES).await?;
        Ok((status, body))
    }

    async fn get_bytes_progress(
        &self,
        url: url::Url,
        timeout: Duration,
        max_bytes: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<(u16, Vec<u8>), TransportError> {
        let mut resp = self.fetch(url, timeout).await?;
        let status = resp.status().as_u16();
        let total = resp.content_length();
        if resp.status().is_success()
            && let Some(total) = total.filter(|t| *t > max_bytes)
        {
            return Err(TransportError::Other(format!("too large ({total} bytes)")));
        }
        let mut body = Vec::with_capacity(
            usize::try_from(total.unwrap_or(0).min(max_bytes).min(1 << 24)).unwrap_or(0),
        );
        // An error page is kept too (the caller reports its status), within the same bounds.
        let limit = if resp.status().is_success() {
            max_bytes
        } else {
            max_bytes.min(MAX_RESPONSE_BYTES)
        };
        while let Some(chunk) = resp.chunk().await.map_err(|e| download_error(&e))? {
            body.extend_from_slice(&chunk);
            if body.len() as u64 > limit {
                if !resp.status().is_success() {
                    body.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
                    break;
                }
                return Err(TransportError::Other(format!(
                    "too large (over {max_bytes} bytes)"
                )));
            }
            if resp.status().is_success() {
                progress(body.len() as u64, total);
            }
        }
        Ok((status, body))
    }

    async fn download(
        &self,
        url: url::Url,
        timeout: Duration,
        dest: &std::path::Path,
        max_bytes: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<u16, TransportError> {
        use std::io::Write;
        let mut resp = self.fetch(url, timeout).await?;
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            return Ok(status);
        }
        let total = resp.content_length();
        if let Some(total) = total.filter(|t| *t > max_bytes) {
            return Err(TransportError::Other(format!("too large ({total} bytes)")));
        }
        let io = |e: std::io::Error| TransportError::Other(e.to_string());
        let mut file = std::fs::File::create(dest).map_err(io)?;
        let mut done = 0u64;
        let result = async {
            while let Some(chunk) = resp.chunk().await.map_err(|e| download_error(&e))? {
                done += chunk.len() as u64;
                if done > max_bytes {
                    return Err(TransportError::Other(format!(
                        "too large (over {max_bytes} bytes)"
                    )));
                }
                file.write_all(&chunk).map_err(io)?;
                progress(done, total);
            }
            file.flush().map_err(io)
        }
        .await;
        if result.is_err() {
            drop(file);
            let _ = std::fs::remove_file(dest);
        }
        result.map(|()| status)
    }
}

fn map_err(e: &reqwest::Error) -> TransportError {
    if e.is_timeout() {
        TransportError::Timeout
    } else if e.is_connect() {
        TransportError::Connect(message_without_query(e))
    } else {
        TransportError::Other(message_without_query(e))
    }
}

/// The body of `resp`, refused as soon as it is known to be longer than `max` bytes.
async fn read_limited(mut resp: reqwest::Response, max: u64) -> Result<Vec<u8>, TransportError> {
    let too_large = || TransportError::Other(format!("too large (over {max} bytes)"));
    if resp.content_length().is_some_and(|len| len > max) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| download_error(&e))? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > max {
            return Err(too_large());
        }
    }
    Ok(body)
}

/// [`map_err`] for downloads, whose URL path is as good as the file itself: the message
/// names the scheme and host only.
fn download_error(e: &reqwest::Error) -> TransportError {
    match map_err(e) {
        TransportError::Connect(msg) => TransportError::Connect(without_path(msg, e)),
        TransportError::Other(msg) => TransportError::Other(without_path(msg, e)),
        TransportError::Timeout => TransportError::Timeout,
    }
}

/// `msg` with the path of the URL it names cut off (its query is gone already).
fn without_path(msg: String, e: &reqwest::Error) -> String {
    match e.url() {
        Some(url) => {
            let mut bare = url.clone();
            bare.set_query(None);
            let full = bare.as_str().to_owned();
            bare.set_path("/");
            msg.replace(&full, bare.as_str())
        }
        None => msg,
    }
}

/// reqwest's message names the URL; drop its query, which carries the
/// encrypted `params` (and the imei on some login calls).
fn message_without_query(e: &reqwest::Error) -> String {
    let msg = e.to_string();
    match e.url() {
        Some(url) if url.query().is_some() => {
            let mut bare = url.clone();
            bare.set_query(None);
            msg.replace(url.as_str(), bare.as_str())
        }
        _ => msg,
    }
}

/// The `Cookie` header of a download: only over https and only for Zalo's own hosts, whatever
/// else the jar holds. Over plain http a cookie without `Secure` could be read on the way.
fn download_cookie(jar: &CookieJar, url: &Url) -> Option<String> {
    (url.scheme() == "https" && is_zalo_host(url))
        .then(|| jar.cookie_header(url))
        .flatten()
}

/// Where a download that nobody pressed for may go: Zalo's own hosts, and the two more its
/// files and videos come from (the same list as `zalor_model::links::is_zalo_media`). Those
/// two never get cookies.
fn stays_with_zalo(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    is_zalo_host(url)
        || ["dlfl.vn", "dlmd.me"].iter().any(|d| {
            host.strip_suffix(d)
                .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
        })
}

/// The domains Zalo serves its API, login and chat from.
fn is_zalo_host(url: &Url) -> bool {
    const DOMAINS: [&str; 6] = [
        "zalo.me",
        "zaloapp.com",
        "zalo.vn",
        "zdn.vn",
        "zadn.vn",
        "zapps.vn",
    ];
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    DOMAINS.iter().any(|d| {
        host.strip_suffix(d)
            .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
    })
}

impl reqwest::cookie::CookieStore for CookieJar {
    fn set_cookies(&self, cookie_headers: &mut dyn Iterator<Item = &HeaderValue>, url: &url::Url) {
        // Only Zalo's own hosts may add to the session's jar: a `com.vn`-like suffix passes
        // the jar's domain rule, and nothing else has a reason to set a cookie here.
        if !is_zalo_host(url) {
            return;
        }
        for h in cookie_headers {
            if let Ok(s) = h.to_str() {
                self.store_set_cookie(url, s);
            }
        }
    }

    fn cookies(&self, url: &url::Url) -> Option<HeaderValue> {
        self.cookie_header(url)
            .and_then(|s| HeaderValue::from_str(&s).ok())
    }
}

#[cfg(test)]
mod tests;
