//! A persistent on-disk cache of the pictures [`super::fetch_media`] downloads (avatars, photo
//! thumbnails, stickers), so they are not downloaded again after a chat switch evicts the decoded
//! texture or after a restart. It follows the Zalo PC app's file cache (see the table below).
//!
//! | Here | Zalo PC (`app/pc-dist/compact-app-pc.*.js`, class with `saveImageData`) |
//! |---|---|
//! | file name = MD5 of the *whole* URL, hex, + extension, nothing stripped from the query | `getCachedFileName(url)`: `md5(url, utf8, hex) + extname(url).replace(/[^.a-zA-Z0-9].+$/, "")` |
//! | an existing file is a hit forever (no TTL; the URL is the version) | `_loadSticker`: `fileExists(path)` then done; only a sticker with a known checksum and a mismatching file is downloaded again |
//! | write to `<file>.tmp`, rename into place | `__saveImageData`: `writeBufferToPath(path + ".tmp")` then `rename` |
//! | an empty body is retried once, then not cached | `__saveImageData`: `retry` once on an empty buffer or a checksum mismatch |
//! | one download per URL; later requests wait for it | `cacheDownloadingOjects` / `pushToQueueWaitingResponse` / `processQueueWaitingResponse` |
//!
//! Deliberate differences: one flat directory (`<cache dir>/media`) instead of
//! `sticker/<cateId>/<id>/` and `picture/<conversation>/z<msgId>_` (the backend only has the URL
//! at this point); and the directory is trimmed to under [`MAX_BYTES`], least recently used first,
//! because the original only grows until the user clears it (`.rescache` just tracks the size).
//! Entries are the raw response bodies (still encrypted for an E2EE file).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

/// The directory is trimmed to about this many bytes.
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// The directory's size before it was first looked at: over any limit, with room to add to.
const UNKNOWN: u64 = u64::MAX / 2;

/// The extension of `url` the way the original derives it: Node's `path.extname` of the URL
/// (so it may include a query), cut at the first character that is not `.`, a letter or a digit
/// when at least two characters follow it.
fn extension(url: &str) -> &str {
    let url = url.split("?e2esession").next().unwrap_or(url);
    let base = url.rsplit('/').next().unwrap_or(url);
    let Some(dot) = base.rfind('.').filter(|&i| i > 0) else {
        return "";
    };
    let ext = &base[dot..];
    let cut = ext
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '.'))
        .map(|(i, _)| i);
    match cut {
        Some(i) if ext[i..].chars().count() >= 2 => &ext[..i],
        _ => ext,
    }
}

/// The cache file name of `url`: `md5(url)` in hex plus its extension (`getCachedFileName`).
pub fn file_name(url: &str) -> String {
    use md5::{Digest, Md5};
    let digest = Md5::digest(url.as_bytes());
    let mut name = String::with_capacity(48);
    for b in digest {
        let _ = write!(name, "{b:02x}");
    }
    // The extension only goes into a file name; keep anything odd out of the path.
    let ext = extension(url);
    if ext.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') && ext.len() <= 16 {
        name.push_str(ext);
    }
    name
}

#[derive(Debug)]
pub struct MediaCache {
    dir: PathBuf,
    max_bytes: u64,
    /// The bytes the directory holds, so that it is only read when over the limit: as of the
    /// last trim, plus what was written since. Counting a replaced file twice just brings the
    /// next trim sooner.
    size: AtomicU64,
    /// Reads of the whole directory.
    #[cfg(test)]
    scans: AtomicU64,
    tmp: AtomicU64,
    /// One lock per key being downloaded, so concurrent requests for the same picture (under
    /// different URLs that share a key) download it once and the rest read it from disk.
    inflight: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl MediaCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self::with_limit(dir, MAX_BYTES)
    }

    fn with_limit(dir: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            dir: dir.into(),
            max_bytes,
            size: AtomicU64::new(UNKNOWN),
            #[cfg(test)]
            scans: AtomicU64::new(0),
            tmp: AtomicU64::new(0),
            inflight: Mutex::new(HashMap::new()),
        }
    }

    /// The process-wide cache under zalor's cache directory, trimmed once on first use. `None`
    /// in tests (they must not touch the user's cache) or without a home directory.
    pub fn global() -> Option<&'static Self> {
        static CACHE: OnceLock<Option<MediaCache>> = OnceLock::new();
        CACHE
            .get_or_init(|| {
                if cfg!(any(test, feature = "testing")) {
                    return None;
                }
                let dirs = directories::ProjectDirs::from("", "", "zalor")?;
                let cache = Self::new(dirs.cache_dir().join("media"));
                cache.trim();
                Some(cache)
            })
            .as_ref()
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(file_name(key))
    }

    /// The file holding the cached body for `key`, if there is one (for a desktop notification's
    /// picture: it is read by another process, so only the path is handed out).
    pub fn existing_path(&self, key: &str) -> Option<PathBuf> {
        let path = self.path(key);
        fs::metadata(&path)
            .ok()
            .filter(|m| m.is_file() && m.len() > 0)
            .map(|_| path)
    }

    /// The cached body for `key`, marking it as just used.
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let path = self.path(key);
        let bytes = fs::read(&path).ok()?;
        if bytes.is_empty() {
            return None;
        }
        if let Ok(file) = fs::File::options().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(bytes)
    }

    /// The cached body for `key`, without counting it as used: reading it in the background
    /// is not a reason to keep it longer than what the user looks at.
    pub fn peek(&self, key: &str) -> Option<Vec<u8>> {
        fs::read(self.path(key)).ok().filter(|b| !b.is_empty())
    }

    /// Stores `body` for `key` (best effort: a full disk only means a later download).
    pub fn put(&self, key: &str, body: &[u8]) {
        if body.is_empty() {
            return;
        }
        if let Err(e) = self.write(key, body) {
            log::debug!("cannot cache a picture in {}: {e}", self.dir.display());
            return;
        }
        let added = body.len() as u64;
        let before = self.size.fetch_add(added, Ordering::Relaxed);
        if before.saturating_add(added) > self.max_bytes {
            self.trim();
        }
    }

    fn write(&self, key: &str, body: &[u8]) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let n = self.tmp.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(format!(".tmp-{}-{n}", std::process::id()));
        let result = fs::File::create(&tmp)
            .and_then(|mut f| f.write_all(body))
            .and_then(|()| fs::rename(&tmp, self.path(key)));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Over the limit, deletes the least recently used files down to nine tenths of it, so that
    /// the next pictures do not each bring another trim. Removes any temporary file a crash left
    /// behind.
    pub fn trim(&self) {
        #[cfg(test)]
        self.scans.fetch_add(1, Ordering::Relaxed);
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let path = entry.path();
            let stale_tmp = entry.file_name().to_string_lossy().starts_with(".tmp-");
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if stale_tmp && modified.elapsed().is_ok_and(|age| age.as_secs() > 3600) {
                let _ = fs::remove_file(&path);
                continue;
            }
            files.push((modified, meta.len(), path));
        }
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        if total > self.max_bytes {
            files.sort_unstable_by_key(|f| f.0);
            let target = self.max_bytes - self.max_bytes / 10;
            for (_, len, path) in files {
                if total <= target {
                    break;
                }
                if fs::remove_file(&path).is_ok() {
                    total -= len;
                }
            }
        }
        self.size.store(total, Ordering::Relaxed);
    }

    /// The lock to hold while downloading `key`.
    pub fn download_lock(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.inflight.lock().unwrap_or_else(PoisonError::into_inner);
        // Drop locks nobody else holds, so the map does not grow with every picture.
        map.retain(|_, lock| Arc::strong_count(lock) > 1);
        map.entry(key.to_owned()).or_default().clone()
    }

    #[cfg(test)]
    fn dir(&self) -> &std::path::Path {
        &self.dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zalor-media-cache-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn file_names_follow_the_pc_app() {
        // md5("abc") = 900150983cd24fb0d6963f7d28e17f72
        assert_eq!(file_name("abc"), "900150983cd24fb0d6963f7d28e17f72");
        let a = file_name("https://f1.zdn.vn/a/b.jpg?w=100&sig=abc");
        assert!(a.rsplit('.').next() == Some("jpg"), "{a}");
        assert_eq!(a.len(), 32 + 4);
        // Nothing is stripped from the query: another signature is another file.
        assert_ne!(a, file_name("https://f1.zdn.vn/a/b.jpg?w=100&sig=xyz"));
        assert_eq!(extension("https://h/a/b.png"), ".png");
        assert_eq!(extension("https://h/a/b"), "");
        assert_eq!(extension("https://h/a.b/c"), "");
        assert_eq!(extension("https://h/a/b.webp?e2esession=1"), ".webp");
    }

    #[test]
    fn round_trip_and_lru_trim() {
        let dir = temp("lru");
        let cache = MediaCache::with_limit(&dir, 25);
        assert_eq!(cache.get("a"), None);
        cache.put("a", &[1; 10]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        cache.put("b", &[2; 10]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        // Reading `a` makes `b` the least recently used.
        assert_eq!(cache.get("a"), Some(vec![1; 10]));
        std::thread::sleep(std::time::Duration::from_millis(20));
        cache.put("c", &[3; 10]);
        cache.trim();
        assert_eq!(cache.get("b"), None);
        assert_eq!(cache.get("a"), Some(vec![1; 10]));
        assert_eq!(cache.get("c"), Some(vec![3; 10]));
        let leftovers = fs::read_dir(cache.dir())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_directory_is_read_only_when_over_the_limit() {
        let dir = temp("scans");
        let cache = MediaCache::with_limit(&dir, 1_000);
        let scans = || cache.scans.load(Ordering::Relaxed);
        for n in 0..100 {
            cache.put(&n.to_string(), &[1; 10]);
        }
        assert_eq!(scans(), 1, "once, to learn the size");
        // Over: trimmed to 900, with room for ten more.
        cache.put("over", &[1; 10]);
        assert_eq!(scans(), 2);
        for n in 100..110 {
            cache.put(&n.to_string(), &[1; 10]);
        }
        assert_eq!(scans(), 2);
        let held: u64 = fs::read_dir(cache.dir())
            .unwrap()
            .flatten()
            .map(|e| e.metadata().unwrap().len())
            .sum();
        assert!(held <= 1_000, "{held}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn one_lock_per_key() {
        let cache = MediaCache::new(temp("lock"));
        let a = cache.download_lock("k");
        let b = cache.download_lock("k");
        assert!(Arc::ptr_eq(&a, &b));
        let g = a.lock().await;
        assert!(b.try_lock().is_err());
        drop(g);
        assert!(!Arc::ptr_eq(&a, &cache.download_lock("other")));
    }
}
