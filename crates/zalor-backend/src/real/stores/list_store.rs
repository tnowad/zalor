//! The chat-list cache on disk ([`zalo_client::list_cache::ListCache`]): one 0600 JSON file per
//! account under the data directory, `list-cache/<uid>.json`.
//!
//! The official client keeps this data in its per-account `SQLite` store (`Index.db`: `group`,
//! `group_info`, `friend`, ...; docs/re/cache-system.md). Deviations: JSON instead of `SQLite`,
//! and the file is removed on sign-out (the official client keeps its databases, which stay
//! readable by anyone with the profile directory).

use crate::lock_order::{self, Rank, Ranked};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use zalo_client::list_cache::ListCache;

/// `<root>/list-cache/<uid>.json`; `None` for a uid that is not a plain id (never a path).
pub(in crate::real) fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join("list-cache").join(format!("{uid}.json")))
}

/// The stored cache; an empty one when the file is missing, unreadable or of another version.
pub(in crate::real) fn load(root: &Path, uid: &str) -> ListCache {
    let Some(path) = path(root, uid) else {
        return ListCache::new();
    };
    match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<ListCache>(&bytes) {
            Ok(cache) => cache.compatible(),
            Err(e) => {
                log::warn!(
                    "the list cache {} is not valid: {}",
                    zalo_redact::file_label(&path),
                    zalo_redact::scrub(&e.to_string())
                );
                ListCache::new()
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => ListCache::new(),
        Err(e) => {
            log::warn!(
                "cannot read the list cache {}: {e}",
                zalo_redact::file_label(&path)
            );
            ListCache::new()
        }
    }
}

pub(in crate::real) fn save(root: &Path, uid: &str, cache: &ListCache) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let result = serde_json::to_vec(cache)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!(
            "cannot write the list cache {}: {e}",
            zalo_redact::file_label(&path)
        );
    }
}

/// Orders the background writes of one account's cache and stops them at sign-out.
///
/// Saves run on blocking threads, so two of them can finish out of order (an older snapshot
/// overwriting a newer one), and one still in flight when the user signs out would recreate the
/// file the sign-out just removed. Every snapshot gets a ticket when it is taken; a write is
/// skipped when a newer ticket was written already or the writer is [closed](Self::close).
#[derive(Clone, Default)]
pub(in crate::real) struct Writer(Arc<WriterState>);

#[derive(Default)]
struct WriterState {
    next: AtomicU64,
    closing: AtomicBool,
    inner: Mutex<WriterInner>,
}

#[derive(Default)]
struct WriterInner {
    closed: bool,
    written: u64,
}

impl Writer {
    fn lock(&self) -> Ranked<MutexGuard<'_, WriterInner>> {
        lock_order::ranked(Rank::Writer, || {
            self.0.inner.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    /// A ticket for a snapshot taken now; take it while holding the cache lock.
    pub(in crate::real) fn ticket(&self) -> u64 {
        self.0.next.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Writes `cache` unless a newer snapshot is on disk or the writer is closed.
    pub(in crate::real) fn save(&self, root: &Path, uid: &str, cache: &ListCache, ticket: u64) {
        self.run(ticket, || save(root, uid, cache));
    }

    /// Runs `write` (a file write of the snapshot that got `ticket`) unless a newer snapshot was
    /// written already or the writer is closed. Writes are serialised, so a late one cannot
    /// replace newer data or bring back a file removed at sign-out.
    pub(in crate::real) fn run(&self, ticket: u64, write: impl FnOnce()) {
        let mut inner = self.lock();
        if inner.closed || ticket <= inner.written {
            return;
        }
        inner.written = ticket;
        write();
    }

    /// No write starts after this returns (one in flight has finished): call before removing
    /// the file at sign-out.
    pub(in crate::real) fn close(&self) {
        self.0.closing.store(true, Ordering::SeqCst);
        self.lock().closed = true;
    }

    /// [`Self::is_closed`], or about to be: without waiting for a write under way.
    pub(in crate::real) fn is_closing(&self) -> bool {
        self.0.closing.load(Ordering::SeqCst)
    }

    pub(in crate::real) fn is_closed(&self) -> bool {
        self.lock().closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_isolation_and_removal() {
        let dir = std::env::temp_dir().join(format!("zalor-list-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(load(&dir, "1"), ListCache::new(), "nothing stored yet");
        let mut cache = ListCache::new();
        cache.groups_listed_ms = 42;
        save(&dir, "1", &cache);
        assert_eq!(load(&dir, "1").groups_listed_ms, 42);
        assert_eq!(load(&dir, "2").groups_listed_ms, 0, "per account");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path(&dir, "1").unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "private");
        }
        fs::write(path(&dir, "1").unwrap(), b"{broken").unwrap();
        assert_eq!(load(&dir, "1"), ListCache::new());
        save(&dir, "1", &cache);
        std::fs::remove_file(path(&dir, "1").unwrap()).unwrap();
        assert_eq!(load(&dir, "1"), ListCache::new());
        assert!(path(&dir, "../x").is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_closed_or_older_write_does_not_touch_the_file() {
        let dir = std::env::temp_dir().join(format!("zalor-list-writer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let w = Writer::default();
        let (old, new) = (w.ticket(), w.ticket());
        let mut cache = ListCache::new();
        cache.groups_listed_ms = 2;
        w.save(&dir, "1", &cache, new);
        cache.groups_listed_ms = 1;
        w.save(&dir, "1", &cache, old);
        assert_eq!(load(&dir, "1").groups_listed_ms, 2, "older snapshot lost");
        // Sign-out: close, remove; the write still in flight must not bring the file back.
        w.close();
        assert!(w.is_closed());
        std::fs::remove_file(path(&dir, "1").unwrap()).unwrap();
        w.save(&dir, "1", &cache, w.ticket());
        assert!(!path(&dir, "1").unwrap().exists());
        let _ = fs::remove_dir_all(dir);
    }
}
