//! The negative cache for media URLs that answered 404, after the Zalo PC main process's
//! `resp_cache` (docs/re/cache-system.md, 3.12).
//!
//! | Here | Zalo PC (`main-dist/main.js`) |
//! |---|---|
//! | a URL that answered 404 is remembered and fails at once, without a request | `RespCacheConfig` + `w.has(404, url)` before the request: `DOWNLOAD_SERVICE_NET_404` (75404), unless the action is `srcAction.Manual` |
//! | the set is saved to `resp_cache/404.json` and read at start-up | `resp_cache/404/0.zsys` (`transBatch`, `version`), written batched (`batchWrite`) |
//! | a remembered URL is asked again after [`RETRY_SECS`] | the retry window of the 404 validator (`maxRetryTime`) |
//! | at most [`MAX_ENTRIES`] URLs, oldest dropped first | a fixed-size bloom filter (`size`, `errorRate`, `isFull`) |
//!
//! Deviations: a plain map of URL digests instead of a bloom filter (no false positives, and a
//! cap instead of a fixed bit size); user-started downloads (`Command::OpenFile`, `SaveFile`) are
//! the original's `Manual` and never consult it.
//!
//! The original also drops a response whose final URL (after redirects) contains
//! `.zdn.vn/default` - Zalo's placeholder picture - instead of caching it
//! (`responseURL.indexOf(".zdn.vn/default")`). zalor's `Transport::get_bytes` returns only the
//! status and the body, so the final URL is not available and that check is not done; see
//! [`is_placeholder`] for the rule once a transport can expose it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// A URL that answered 404 is not asked again for this long.
pub const RETRY_SECS: u64 = 120;
/// The set holds at most this many URLs.
const MAX_ENTRIES: usize = 20_000;
/// The file is rewritten at most this often.
const SAVE_EVERY_SECS: u64 = 5;

/// The marker of Zalo's placeholder picture in a final URL (`.zdn.vn/default`).
#[allow(dead_code)] // for a transport that exposes the final URL
pub fn is_placeholder(final_url: &str) -> bool {
    final_url.contains(".zdn.vn/default")
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[derive(Debug, Default)]
struct Inner {
    /// URL digest to the second it answered 404.
    entries: BTreeMap<String, u64>,
    dirty: bool,
    saved: Option<Instant>,
}

#[derive(Debug)]
pub struct RespCache {
    /// `None` keeps the set in memory only.
    path: Option<PathBuf>,
    inner: Mutex<Inner>,
}

impl RespCache {
    /// A set stored in `path` (read now; a missing or broken file is an empty set).
    pub fn open(path: Option<PathBuf>) -> Self {
        let entries = path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<BTreeMap<String, u64>>(&b).ok())
            .unwrap_or_default();
        Self {
            path,
            inner: Mutex::new(Inner {
                entries,
                ..Inner::default()
            }),
        }
    }

    /// The process-wide set: `<cache dir>/resp_cache/404.json`, in memory only in tests.
    pub fn global() -> Option<&'static Self> {
        static CACHE: OnceLock<Option<RespCache>> = OnceLock::new();
        CACHE
            .get_or_init(|| {
                if cfg!(any(test, feature = "testing")) {
                    return Some(Self::open(None));
                }
                let dirs = directories::ProjectDirs::from("", "", "zalor")?;
                Some(Self::open(Some(
                    dirs.cache_dir().join("resp_cache").join("404.json"),
                )))
            })
            .as_ref()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `url` answered 404 less than [`RETRY_SECS`] before `now` (seconds).
    pub fn has(&self, url: &str, now: u64) -> bool {
        let key = super::media_cache::file_name(url);
        self.lock()
            .entries
            .get(&key)
            .is_some_and(|&at| now.abs_diff(at) < RETRY_SECS)
    }

    /// Remembers that `url` answered 404 at `now`.
    pub fn add(&self, url: &str, now: u64) {
        let key = super::media_cache::file_name(url);
        let mut inner = self.lock();
        inner.entries.insert(key, now);
        if inner.entries.len() > MAX_ENTRIES {
            // Entries past the retry window are of no use; then the oldest go.
            inner
                .entries
                .retain(|_, &mut at| now.abs_diff(at) < RETRY_SECS);
            while inner.entries.len() > MAX_ENTRIES {
                let Some(oldest) = inner
                    .entries
                    .iter()
                    .min_by_key(|(_, at)| **at)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                inner.entries.remove(&oldest);
            }
        }
        inner.dirty = true;
        if inner
            .saved
            .is_none_or(|t| t.elapsed().as_secs() >= SAVE_EVERY_SECS)
        {
            self.save_locked(&mut inner);
        }
    }

    /// Forgets every URL (sign-out: the file goes with the cache folder).
    pub fn clear(&self) {
        let mut inner = self.lock();
        inner.entries.clear();
        inner.dirty = false;
    }

    /// Writes the set now if it changed since the last write.
    #[cfg(test)]
    pub fn flush(&self) {
        let mut inner = self.lock();
        if inner.dirty {
            self.save_locked(&mut inner);
        }
    }

    fn save_locked(&self, inner: &mut Inner) {
        inner.saved = Some(Instant::now());
        inner.dirty = false;
        let Some(path) = &self.path else { return };
        let result = serde_json::to_vec(&inner.entries)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                zalo_client::session::write_private_with(path, &bytes, false)
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            log::debug!("cannot write {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_404_is_skipped_until_the_retry_window_ends() {
        let c = RespCache::open(None);
        assert!(!c.has("https://f/a.jpg", 1000));
        c.add("https://f/a.jpg", 1000);
        assert!(c.has("https://f/a.jpg", 1000));
        assert!(c.has("https://f/a.jpg", 1000 + RETRY_SECS - 1));
        assert!(!c.has("https://f/a.jpg", 1000 + RETRY_SECS));
        assert!(!c.has("https://f/b.jpg", 1000), "per URL");
    }

    #[test]
    fn the_set_survives_a_restart_and_is_capped() {
        let dir = zalo_client::testing::TempDir::new("zalor-resp-cache");
        let path = dir.path().join("resp_cache").join("404.json");
        let c = RespCache::open(Some(path.clone()));
        c.add("https://f/a.jpg", 50);
        c.flush();
        assert!(RespCache::open(Some(path)).has("https://f/a.jpg", 60));
        for i in 0..=MAX_ENTRIES {
            c.add(&format!("https://f/{i}.jpg"), 50 + (i as u64 % 3));
        }
        assert!(c.lock().entries.len() <= MAX_ENTRIES);
    }

    #[test]
    fn placeholders_are_recognised() {
        assert!(is_placeholder("https://s120-ava-talk.zdn.vn/default"));
        assert!(!is_placeholder("https://s120-ava-talk.zdn.vn/a/b.jpg"));
    }
}
