//! Client configuration and URL building.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::queue::{MemoryQueueStore, QueueStore};

/// `Origin` sent by zca-js and ctdozlite on the handshake.
pub const DEFAULT_ORIGIN: &str = "https://chat.zalo.me";

/// `settings.features.socket.ping_interval` as served in capture web-1
/// (getServerInfo and getLoginInfo): 180000 ms.
pub const DEFAULT_PING_INTERVAL: Duration = Duration::from_mins(3);

/// Everything the client needs. All plain values; the caller pulls them out of
/// its session (`zpw_ws` from `getLoginInfo`, the `chat.zalo.me` cookie jar).
#[derive(Clone)]
pub struct RealtimeConfig {
    /// `zpw_ws` URLs, tried in order and rotated on failure.
    pub ws_urls: Vec<String>,
    /// `Cookie` header value (must contain `zpw_sek`). Secret.
    pub cookie: String,
    pub user_agent: String,
    /// `Origin` header; `None` to omit it.
    pub origin: Option<String>,
    pub zpw_ver: u32,
    pub zpw_type: u32,
    /// `settings.features.socket.ping_interval` (see
    /// [`Self::apply_socket_settings`]). A `ping_interval` in the AUTHEN data,
    /// if the server sends one, takes precedence for that connection. The
    /// first ping goes out right after AUTHEN, as in the capture.
    pub ping_interval: Duration,
    /// How long to wait for a pong carrying the ping's `eventId` (official: 5 s).
    pub pong_timeout: Duration,
    /// Connect + cmd 1 handshake deadline (`establish_timeout`).
    pub establish_timeout: Duration,
    pub backoff: Backoff,
    /// Consecutive failed attempts (without a completed handshake in between)
    /// before giving up. `None` retries forever.
    pub max_retries: Option<u32>,
    /// Server close codes that end the client instead of reconnecting.
    pub terminal_close_codes: Vec<u16>,
    /// Frames queued by [`crate::RealtimeHandle::send`] while not
    /// authenticated; further frames are dropped.
    pub max_pending_frames: usize,
    /// Default timeout of [`crate::RealtimeHandle::request`] (official 590: 10 s).
    pub request_timeout: Duration,
    /// Pull the AUTHEN queues after each handshake (official behaviour).
    pub pull_queues: bool,
    /// Follow-up pulls per queue and connection while answers say `more`.
    pub max_pull_rounds: u32,
    /// Queue cursors (`lastId`), shared across reconnects.
    pub queue_store: Arc<dyn QueueStore>,
}

impl std::fmt::Debug for RealtimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealtimeConfig")
            .field("ws_urls", &self.ws_urls)
            .field("cookie", &format_args!("<{} bytes>", self.cookie.len()))
            .field("user_agent", &self.user_agent)
            .field("origin", &self.origin)
            .field("zpw_ver", &self.zpw_ver)
            .field("zpw_type", &self.zpw_type)
            .field("ping_interval", &self.ping_interval)
            .field("pong_timeout", &self.pong_timeout)
            .field("establish_timeout", &self.establish_timeout)
            .field("backoff", &self.backoff)
            .field("max_retries", &self.max_retries)
            .field("terminal_close_codes", &self.terminal_close_codes)
            .field("max_pending_frames", &self.max_pending_frames)
            .field("request_timeout", &self.request_timeout)
            .field("pull_queues", &self.pull_queues)
            .field("max_pull_rounds", &self.max_pull_rounds)
            .finish_non_exhaustive()
    }
}

impl RealtimeConfig {
    /// Defaults: ping every 180 s ([`DEFAULT_PING_INTERVAL`], the server's
    /// value in capture web-1), pong timeout 5 s, establish timeout 10 s,
    /// backoff 1 s doubling to 30 s with 20 % jitter, unlimited retries,
    /// terminal close codes 3000 (`NOT_AUTHENTICATED`; zca-js: duplicate
    /// connection), 3001 (`READ_MAX_CONNECTION`), 3003 (`KICK_CONNECTION`),
    /// request timeout 10 s, queue pulls on with up to 20 follow-ups, and an
    /// in-memory [`MemoryQueueStore`].
    pub fn new(
        ws_urls: Vec<String>,
        cookie: impl Into<String>,
        user_agent: impl Into<String>,
        zpw_ver: u32,
        zpw_type: u32,
    ) -> Self {
        Self {
            ws_urls,
            cookie: cookie.into(),
            user_agent: user_agent.into(),
            origin: Some(DEFAULT_ORIGIN.to_owned()),
            zpw_ver,
            zpw_type,
            ping_interval: DEFAULT_PING_INTERVAL,
            pong_timeout: Duration::from_secs(5),
            establish_timeout: Duration::from_secs(10),
            backoff: Backoff::default(),
            max_retries: None,
            terminal_close_codes: vec![3000, 3001, 3003],
            max_pending_frames: 256,
            request_timeout: Duration::from_secs(10),
            pull_queues: true,
            max_pull_rounds: 20,
            queue_store: Arc::new(MemoryQueueStore::new()),
        }
    }

    /// Take `ping_interval` (ms) from the server's socket settings. Accepts
    /// the `settings` object of getLoginInfo / getServerInfo (`setttings`
    /// there), its `features.socket`, or the socket object itself. Returns
    /// whether a value was applied.
    pub fn apply_socket_settings(&mut self, settings: &Value) -> bool {
        let ms = [
            &["ping_interval"][..],
            &["features", "socket", "ping_interval"],
            &["socket", "ping_interval"],
        ]
        .iter()
        .find_map(|path| {
            path.iter()
                .try_fold(settings, |v, k| v.get(k))
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()))
        })
        .filter(|ms| *ms >= 1000);
        if let Some(ms) = ms {
            self.ping_interval = Duration::from_millis(ms);
        }
        ms.is_some()
    }

    /// `zpw_ws[idx]?zpw_ver=..&zpw_type=..&t=<t_ms>`.
    ///
    /// An authority-only URL gets an explicit `/` path: per ctdozlite the
    /// server answers `GET ?zpw_ver=..` (empty path) with 501.
    pub fn url_for(&self, idx: usize, t_ms: u64) -> Option<String> {
        let base = self.ws_urls.get(idx)?.trim();
        let (head, query) = match base.split_once('?') {
            Some((h, q)) => (h, Some(q)),
            None => (base, None),
        };
        let after_scheme = head.split_once("://").map_or(head, |(_, rest)| rest);
        let mut url = String::with_capacity(base.len() + 64);
        url.push_str(head);
        if !after_scheme.contains('/') {
            url.push('/');
        }
        url.push('?');
        if let Some(q) = query.filter(|q| !q.is_empty()) {
            url.push_str(q);
            url.push('&');
        }
        let _ = write!(
            url,
            "zpw_ver={}&zpw_type={}&t={t_ms}",
            self.zpw_ver, self.zpw_type
        );
        Some(url)
    }

    pub(crate) fn headers(&self) -> Vec<(String, String)> {
        let mut h = vec![
            ("Cookie".to_owned(), self.cookie.clone()),
            ("User-Agent".to_owned(), self.user_agent.clone()),
        ];
        if let Some(o) = &self.origin {
            h.push(("Origin".to_owned(), o.clone()));
        }
        h
    }
}

/// Exponential reconnect backoff with jitter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backoff {
    /// Delay before the first retry.
    pub initial: Duration,
    pub max: Duration,
    /// Multiplier per consecutive failure.
    pub factor: u32,
    /// Random spread of each delay, in percent (0 = deterministic). The
    /// official client adds noise too (`retry_noise_factor`).
    pub jitter_percent: u8,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(1),
            max: Duration::from_secs(30),
            factor: 2,
            jitter_percent: 20,
        }
    }
}

impl Backoff {
    /// Delay before retry number `failures` (1-based). `random` is any u64,
    /// used for the jitter.
    pub fn delay(&self, failures: u32, random: u64) -> Duration {
        let exp = failures.saturating_sub(1).min(32);
        let mult = u128::from(self.factor.max(1)).saturating_pow(exp);
        let base = self
            .initial
            .as_millis()
            .saturating_mul(mult)
            .min(self.max.as_millis());
        let spread = base * u128::from(self.jitter_percent.min(100)) / 100;
        let ms = if spread == 0 {
            base
        } else {
            // base - spread ..= base + spread
            base - spread + u128::from(random) % (2 * spread + 1)
        };
        Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(urls: &[&str]) -> RealtimeConfig {
        RealtimeConfig::new(
            urls.iter().map(|s| (*s).to_owned()).collect(),
            "zpw_sek=x",
            "ua",
            698,
            25,
        )
    }

    #[test]
    fn url_building() {
        let c = cfg(&[
            "wss://ws1-msg.chat.zalo.me",
            "wss://ws2-msg.chat.zalo.me/",
            "wss://h/p?a=1",
        ]);
        assert_eq!(
            c.url_for(0, 42).unwrap(),
            "wss://ws1-msg.chat.zalo.me/?zpw_ver=698&zpw_type=25&t=42"
        );
        assert_eq!(
            c.url_for(1, 42).unwrap(),
            "wss://ws2-msg.chat.zalo.me/?zpw_ver=698&zpw_type=25&t=42"
        );
        assert_eq!(
            c.url_for(2, 1).unwrap(),
            "wss://h/p?a=1&zpw_ver=698&zpw_type=25&t=1"
        );
        assert!(c.url_for(3, 1).is_none());
    }

    #[test]
    fn backoff_grows_and_caps() {
        let b = Backoff {
            jitter_percent: 0,
            ..Backoff::default()
        };
        let secs: Vec<u64> = (1..=7).map(|n| b.delay(n, 0).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 30, 30]);
        assert_eq!(b.delay(1000, 0), Duration::from_secs(30));
        let j = Backoff::default();
        for r in [0, 1, u64::MAX, 12345] {
            let d = j.delay(1, r).as_millis();
            assert!((800..=1200).contains(&d), "{d}");
        }
    }

    #[test]
    fn socket_settings() {
        let mut c = cfg(&["wss://a"]);
        assert_eq!(c.ping_interval, DEFAULT_PING_INTERVAL);
        let settings = serde_json::json!({"features": {"socket": {"ping_interval": 60000}}});
        assert!(c.apply_socket_settings(&settings));
        assert_eq!(c.ping_interval, Duration::from_mins(1));
        assert!(c.apply_socket_settings(&settings["features"]["socket"]));
        assert!(!c.apply_socket_settings(&serde_json::json!({"ping_interval": 5})));
        assert_eq!(c.ping_interval, Duration::from_mins(1));
    }

    #[test]
    fn debug_hides_cookie() {
        let s = format!("{:?}", cfg(&["wss://a"]));
        assert!(!s.contains("zpw_sek"));
    }
}
