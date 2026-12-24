//! A small, serialisable cookie jar shared by the transport and the session.
//!
//! reqwest's own jar cannot be enumerated, and the session has to persist
//! `zpw_sek` and friends, so this implements the subset of RFC 6265 that Zalo
//! needs: `Domain`, `Path`, `Expires`, `Max-Age`, `Secure`, `HttpOnly`.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use url::Url;

/// How long `setAppCookie` keeps the session cookie (main.js: now + 7 d).
pub const APP_COOKIE_TTL_SECS: u64 = 7 * 24 * 3600;
/// Domains the official client writes `zpw_sek` for (`setAppCookie`).
pub const APP_COOKIE_DOMAINS: &[&str] = &["zaloapp.com", "zalo.me", "chat.zalo.me"];

/// One stored cookie. `Debug` hides the value (it may be `zpw_sek`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    /// Lower-case domain without a leading dot.
    pub domain: String,
    /// `true` when the cookie had no `Domain` attribute: exact host match only.
    #[serde(default)]
    pub host_only: bool,
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    /// Expiry as Unix seconds; `None` for a session cookie.
    #[serde(default)]
    pub expires: Option<u64>,
}

impl std::fmt::Debug for StoredCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredCookie")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .field("domain", &self.domain)
            .field("host_only", &self.host_only)
            .field("path", &self.path)
            .field("secure", &self.secure)
            .field("http_only", &self.http_only)
            .field("expires", &self.expires)
            .finish()
    }
}

impl StoredCookie {
    fn expired_at(&self, now: u64) -> bool {
        self.expires.is_some_and(|e| e <= now)
    }

    fn matches(&self, url: &Url, now: u64) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        let host = host.to_ascii_lowercase();
        let domain_ok = if self.host_only {
            host == self.domain
        } else {
            domain_match(&host, &self.domain)
        };
        let secure_ok = !self.secure || matches!(url.scheme(), "https" | "wss");
        domain_ok && secure_ok && path_match(url.path(), &self.path) && !self.expired_at(now)
    }
}

/// A cheaply clonable, shared cookie jar.
#[derive(Debug, Clone, Default)]
pub struct CookieJar {
    inner: Arc<Mutex<Vec<StoredCookie>>>,
}

impl CookieJar {
    pub fn new() -> Self {
        Self::default()
    }

    /// A jar holding `cookies` (e.g. from a persisted session).
    pub fn from_cookies(cookies: impl IntoIterator<Item = StoredCookie>) -> Self {
        let jar = Self::new();
        for c in cookies {
            jar.insert(c);
        }
        jar
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<StoredCookie>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// All unexpired cookies, for persisting.
    pub fn snapshot(&self) -> Vec<StoredCookie> {
        let now = unix_now();
        self.lock()
            .iter()
            .filter(|c| !c.expired_at(now))
            .cloned()
            .collect()
    }

    /// Adds or replaces a cookie (same name, domain and path). An already
    /// expired cookie deletes the stored one.
    pub fn insert(&self, cookie: StoredCookie) {
        let now = unix_now();
        let mut v = self.lock();
        v.retain(|c| {
            !(c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path)
        });
        if !cookie.expired_at(now) {
            v.push(cookie);
        }
    }

    /// Stores one `Set-Cookie` header value received from `url`. Invalid
    /// headers and cookies for a foreign domain are ignored.
    pub fn store_set_cookie(&self, url: &Url, header: &str) {
        if let Some(c) = parse_set_cookie(url, header, unix_now()) {
            self.insert(c);
        }
    }

    /// The `Cookie` header value for a request to `url`, if any cookie applies.
    pub fn cookie_header(&self, url: &Url) -> Option<String> {
        let now = unix_now();
        let v = self.lock();
        let mut matching: Vec<&StoredCookie> = v.iter().filter(|c| c.matches(url, now)).collect();
        if matching.is_empty() {
            return None;
        }
        // Longer paths first (RFC 6265 §5.4).
        matching.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        Some(
            matching
                .iter()
                .map(|c| format!("{}={}", c.name, c.value))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    /// The value of cookie `name` that would be sent to `url`.
    pub fn get(&self, url: &Url, name: &str) -> Option<String> {
        let now = unix_now();
        self.lock()
            .iter()
            .filter(|c| c.name == name && c.matches(url, now))
            .max_by_key(|c| c.path.len())
            .map(|c| c.value.clone())
    }

    /// Writes `zpw_sek` the way the official `setAppCookie` does: secure,
    /// http-only, 7 days, for `zaloapp.com`, `zalo.me` and `chat.zalo.me`.
    pub fn set_session_cookie(&self, zpw_sek: &str) {
        let expires = unix_now() + APP_COOKIE_TTL_SECS;
        for domain in APP_COOKIE_DOMAINS {
            self.insert(StoredCookie {
                name: "zpw_sek".into(),
                value: zpw_sek.into(),
                domain: (*domain).into(),
                host_only: false,
                path: "/".into(),
                secure: true,
                http_only: true,
                expires: Some(expires),
            });
        }
    }

    pub fn clear(&self) {
        self.lock().clear();
    }
}

/// Current time as Unix seconds.
pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn domain_match(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

fn path_match(req: &str, cookie: &str) -> bool {
    let req = if req.is_empty() { "/" } else { req };
    req == cookie
        || (req.starts_with(cookie)
            && (cookie.ends_with('/') || req.as_bytes().get(cookie.len()) == Some(&b'/')))
}

fn default_path(url: &Url) -> String {
    let p = url.path();
    match p.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => p[..i].into(),
    }
}

/// Parses a `Set-Cookie` value received from `url` at time `now`.
pub(crate) fn parse_set_cookie(url: &Url, header: &str, now: u64) -> Option<StoredCookie> {
    let host = url.host_str()?.to_ascii_lowercase();
    let mut parts = header.split(';');
    let (name, value) = parts.next()?.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut c = StoredCookie {
        name: name.into(),
        value: value.trim().trim_matches('"').into(),
        domain: host.clone(),
        host_only: true,
        path: default_path(url),
        secure: false,
        http_only: false,
        expires: None,
    };
    let mut max_age: Option<i64> = None;
    for attr in parts {
        let (k, v) = attr.split_once('=').unwrap_or((attr, ""));
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                let d = v.trim_start_matches('.').to_ascii_lowercase();
                if !d.is_empty() {
                    // A top-level domain is shared by sites that have nothing to do
                    // with each other (RFC 6265 §5.3, public suffixes).
                    if !domain_match(&host, &d) || (d != host && !d.contains('.')) {
                        return None;
                    }
                    c.domain = d;
                    c.host_only = false;
                }
            }
            "path" if v.starts_with('/') => c.path = v.into(),
            "max-age" => max_age = v.parse().ok(),
            "expires" => {
                if let Some(t) = parse_http_date(v) {
                    c.expires = Some(t);
                }
            }
            "secure" => c.secure = true,
            "httponly" => c.http_only = true,
            _ => {}
        }
    }
    // Max-Age wins over Expires.
    if let Some(ma) = max_age {
        c.expires = Some(if ma <= 0 {
            0
        } else {
            now.saturating_add(ma.unsigned_abs())
        });
    }
    Some(c)
}

/// Parses `Wed, 21 Oct 2015 07:28:00 GMT` (and the `21-Oct-2015` variant)
/// into Unix seconds.
pub(crate) fn parse_http_date(s: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let tokens: Vec<&str> = s
        .split([' ', ',', '-', ':'])
        .filter(|t| !t.is_empty())
        .collect();
    let mut day = None;
    let mut month = None;
    let mut year = None;
    let mut time = Vec::new();
    for t in tokens {
        let lower = t.to_ascii_lowercase();
        if let Some(m) = MONTHS.iter().position(|m| lower.starts_with(m)) {
            month = Some(m as u64 + 1);
        } else if let Ok(n) = t.parse::<u64>() {
            if day.is_none() && month.is_none() && t.len() <= 2 {
                day = Some(n);
            } else if year.is_none() && month.is_some() && day.is_some() {
                year = Some(match (t.len(), n) {
                    (2, 0..=69) => 2000 + n,
                    (2, _) => 1900 + n,
                    _ => n,
                });
            } else if time.len() < 3 {
                time.push(n);
            }
        }
    }
    let (day, month, year) = (day?, month?, year?);
    // Bounded so that the arithmetic below cannot overflow.
    if time.len() != 3
        || !(1..=31).contains(&day)
        || !(1970..=9999).contains(&year)
        || time.iter().any(|&t| t > 60)
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + time[0] * 3600 + time[1] * 60 + time[2])
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`), for years >= 1970.
fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn http_dates() {
        assert_eq!(
            parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(1_445_412_480)
        );
        assert_eq!(parse_http_date("Thu, 01-Jan-1970 00:00:10 GMT"), Some(10));
        assert_eq!(
            parse_http_date("Sun, 29 Feb 2032 12:00:00 GMT"),
            Some(1_961_668_800)
        );
        assert_eq!(parse_http_date("garbage"), None);
    }

    #[test]
    fn domain_cookie_is_shared_with_subdomains() {
        let jar = CookieJar::new();
        jar.store_set_cookie(
            &u("https://qr-id.zaloapp.com/polling/qr/pc-status?code=1"),
            "zpw_sek=abc; Domain=.zaloapp.com; Path=/; Secure; HttpOnly; Max-Age=600",
        );
        assert_eq!(
            jar.cookie_header(&u("https://wpa.zaloapp.com/api/login/getLoginInfo"))
                .as_deref(),
            Some("zpw_sek=abc")
        );
        // Not over plain http, not to another site.
        assert_eq!(jar.cookie_header(&u("http://wpa.zaloapp.com/")), None);
        assert_eq!(
            jar.cookie_header(&u("https://zaloapp.com.evil.test/")),
            None
        );
        let snap = jar.snapshot();
        assert_eq!(snap.len(), 1);
        assert!(snap[0].secure && snap[0].http_only && !snap[0].host_only);
    }

    #[test]
    fn host_only_path_and_deletion() {
        let jar = CookieJar::new();
        let url = u("https://chat.zalo.me/api/message/sms");
        jar.store_set_cookie(&url, "a=1; Path=/");
        jar.store_set_cookie(&url, "b=2; Path=/other");
        // Without Path the default is the request path's directory.
        jar.store_set_cookie(&url, "d=4");
        assert_eq!(
            jar.get(&u("https://chat.zalo.me/api/message/seen"), "d")
                .as_deref(),
            Some("4")
        );
        assert_eq!(jar.get(&u("https://chat.zalo.me/api/x"), "d"), None);
        assert_eq!(
            jar.cookie_header(&u("https://chat.zalo.me/api/x"))
                .as_deref(),
            Some("a=1")
        );
        assert_eq!(
            jar.cookie_header(&u("https://sub.chat.zalo.me/api/x")),
            None
        );
        assert_eq!(
            jar.get(&u("https://chat.zalo.me/other/y"), "b").as_deref(),
            Some("2")
        );
        // A foreign Domain attribute is rejected.
        jar.store_set_cookie(&url, "c=3; Domain=example.com");
        assert_eq!(jar.snapshot().len(), 3);
        // Max-Age=0 deletes.
        jar.store_set_cookie(&url, "a=gone; Path=/; Max-Age=0");
        assert_eq!(jar.get(&u("https://chat.zalo.me/api/x"), "a"), None);
    }

    #[test]
    fn session_cookie_like_set_app_cookie() {
        let jar = CookieJar::new();
        jar.set_session_cookie("sek");
        for host in [
            "https://wpa.zaloapp.com/",
            "https://chat.zalo.me/",
            "https://tt-chat3-wpa.chat.zalo.me/",
        ] {
            assert_eq!(
                jar.get(&u(host), "zpw_sek").as_deref(),
                Some("sek"),
                "{host}"
            );
        }
        assert_eq!(jar.snapshot().len(), 3);
        let jar2 = CookieJar::from_cookies(jar.snapshot());
        assert_eq!(jar2.snapshot(), jar.snapshot());
    }

    #[test]
    fn a_whole_top_level_domain_cannot_be_claimed() {
        let jar = CookieJar::new();
        jar.store_set_cookie(
            &u("https://evil.com/a.jpg"),
            "zpw_sek=theirs; Domain=com; Path=/",
        );
        assert_eq!(jar.cookie_header(&u("https://wpa.zaloapp.com/api/x")), None);
        // A host without a dot may still name itself.
        jar.store_set_cookie(&u("http://localhost/"), "a=1; Domain=localhost");
        assert_eq!(jar.get(&u("http://localhost/"), "a").as_deref(), Some("1"));
    }

    #[test]
    fn huge_dates_do_not_overflow() {
        for s in [
            "Thu, 01 Jan 18446744073709551615 00:00:00 GMT",
            "Thu, 01 Jan 2030 18446744073709551615:00:00 GMT",
            "Thu, 01 Jan 2030 00:00:18446744073709551615 GMT",
        ] {
            assert_eq!(parse_http_date(s), None, "{s}");
        }
    }

    #[test]
    fn mangled_set_cookie_headers_never_panic() {
        const PIECES: [&str; 18] = [
            "a",
            "=",
            ";",
            " ",
            "Domain",
            ".",
            "Path",
            "/",
            "Expires",
            "Max-Age",
            "Jan",
            "-",
            ":",
            "0",
            "99999999999999999999",
            "é",
            ",",
            "\"",
        ];
        let url = u("https://chat.zalo.me/a/b");
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        for _ in 0..20_000 {
            let header: String = (0..24)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    PIECES[usize::from(x.to_le_bytes()[0]) % PIECES.len()]
                })
                .collect();
            let _ = parse_set_cookie(&url, &header, u64::MAX);
            let _ = parse_http_date(&header);
        }
    }
}
