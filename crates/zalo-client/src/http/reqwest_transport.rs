//! The real [`Transport`]: reqwest with rustls and the shared [`CookieJar`].

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};

use super::{CookieJar, HttpRequest, HttpResponse, Method, Transport, TransportError};

/// Connect timeout for every request.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default overall timeout; QR long-polls pass their own.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(35);

/// A reqwest client (rustls, cookies from the shared jar).
#[derive(Debug, Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
    jar: CookieJar,
}

impl ReqwestTransport {
    /// Builds a client that sends `user_agent` and `default_headers` (for
    /// example `Origin` / `Referer`) on every request.
    pub fn new(
        user_agent: &str,
        default_headers: &[(&str, &str)],
        jar: CookieJar,
    ) -> Result<Self, TransportError> {
        let mut headers = HeaderMap::new();
        for (k, v) in default_headers {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|e| TransportError::Other(e.to_string()))?;
            let value =
                HeaderValue::from_str(v).map_err(|e| TransportError::Other(e.to_string()))?;
            headers.insert(name, value);
        }
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .user_agent(user_agent)
            .default_headers(headers)
            .cookie_provider(Arc::new(jar.clone()))
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| TransportError::Other(e.to_string()))?;
        Ok(Self { client, jar })
    }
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
        let body = resp.text().await.map_err(|e| map_err(&e))?;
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
        let resp = self
            .client
            .get(url)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| map_err(&e))?;
        let status = resp.status().as_u16();
        let body = resp.bytes().await.map_err(|e| map_err(&e))?;
        Ok((status, body.to_vec()))
    }

    async fn get_bytes_progress(
        &self,
        url: url::Url,
        timeout: Duration,
        max_bytes: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<(u16, Vec<u8>), TransportError> {
        let mut resp = self
            .client
            .get(url)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| map_err(&e))?;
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
        while let Some(chunk) = resp.chunk().await.map_err(|e| map_err(&e))? {
            body.extend_from_slice(&chunk);
            if resp.status().is_success() {
                if body.len() as u64 > max_bytes {
                    return Err(TransportError::Other(format!(
                        "too large (over {max_bytes} bytes)"
                    )));
                }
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
        let mut resp = self
            .client
            .get(url)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| map_err(&e))?;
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
            while let Some(chunk) = resp.chunk().await.map_err(|e| map_err(&e))? {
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

impl reqwest::cookie::CookieStore for CookieJar {
    fn set_cookies(&self, cookie_headers: &mut dyn Iterator<Item = &HeaderValue>, url: &url::Url) {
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
