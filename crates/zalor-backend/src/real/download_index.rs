//! The download index: which URL was downloaded to which file, so [`super::files`] reopens a
//! downloaded file instead of downloading it again (docs/re/cache-system.md, 3.9).
//!
//! | Here | Zalo PC |
//! |---|---|
//! | one JSON file per account, `download-index/<uid>.json`: URL to `{path, size, ...}` | `Media.db` `file(localPath, folderPath, ...)`; "a file with `localPath` that exists is opened, not downloaded again" |
//! | a file opened with the system's app is kept in `<data>/media/<uid>/ZaloDownloads/` | `media/<uid>/ZaloDownloads/` |
//! | an entry is used only while the file exists and has the recorded size | the `localPath` existence check (and `verifyChecksum` for a forwarded file) |
//! | an entry of a kept (not saved) file is dropped, and its file deleted, [`SHELF_LIFE_MS`] after the download | `enable_expired: true`, `min_shelf_life*: 7` days (`getMediaTTL`) |
//!
//! Deviations: the original counts the shelf life from when the server stops serving the file;
//! zalor counts from the download. A file saved to the user's own downloads folder never expires
//! and is never deleted (the original does not touch a user-chosen folder either).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

/// `min_shelf_life: 7` days.
pub const SHELF_LIFE_MS: u64 = 7 * 86_400_000;
const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    /// When it was downloaded (ms since the epoch).
    pub at_ms: u64,
    /// In the user's own folder: never expires, never deleted.
    pub saved: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadIndex {
    version: u32,
    files: BTreeMap<String, Entry>,
}

impl DownloadIndex {
    /// The file `url` was downloaded to, if it is still there, still the same size and within
    /// its shelf life.
    pub fn lookup(&self, url: &str, now_ms: u64) -> Option<PathBuf> {
        let e = self.files.get(url)?;
        if !e.saved && now_ms.abs_diff(e.at_ms) >= SHELF_LIFE_MS {
            return None;
        }
        let meta = std::fs::metadata(&e.path).ok()?;
        (meta.is_file() && meta.len() == e.size).then(|| PathBuf::from(&e.path))
    }

    pub fn record(&mut self, url: &str, path: &Path, size: u64, saved: bool, now_ms: u64) {
        self.version = VERSION;
        self.files.insert(
            url.to_owned(),
            Entry {
                path: path.display().to_string(),
                size,
                at_ms: now_ms,
                saved,
            },
        );
    }

    /// Every entry: the URL, and where the file went.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.files.iter().map(|(url, e)| (url.as_str(), e))
    }

    /// Drops the entry of `url` (the caller deletes the file).
    pub fn forget(&mut self, url: &str) -> Option<Entry> {
        self.files.remove(url)
    }

    /// Drops the entries past their shelf life and those whose file is gone; returns the files
    /// of expired kept entries, for the caller to delete.
    pub fn prune(&mut self, now_ms: u64) -> Vec<PathBuf> {
        let mut doomed = Vec::new();
        self.files.retain(|_, e| {
            if e.saved {
                return Path::new(&e.path).is_file();
            }
            if now_ms.abs_diff(e.at_ms) >= SHELF_LIFE_MS {
                doomed.push(PathBuf::from(&e.path));
                return false;
            }
            Path::new(&e.path).is_file()
        });
        doomed
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.files.len()
    }
}

/// `<root>/download-index/<uid>.json`; `None` for a uid that is not a plain id.
fn index_path(root: &Path, uid: &str) -> Option<PathBuf> {
    plain(uid).then(|| root.join("download-index").join(format!("{uid}.json")))
}

fn plain(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `<root>/media/<uid>/ZaloDownloads`, where kept files go.
pub fn downloads_dir(root: &Path, uid: &str) -> Option<PathBuf> {
    plain(uid).then(|| root.join("media").join(uid).join("ZaloDownloads"))
}

pub fn load(root: &Path, uid: &str) -> DownloadIndex {
    index_path(root, uid)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<DownloadIndex>(&b).ok())
        .filter(|i| i.version == VERSION)
        .unwrap_or_default()
}

pub fn save(root: &Path, uid: &str, index: &DownloadIndex) {
    let Some(path) = index_path(root, uid) else {
        return;
    };
    let result = serde_json::to_vec(index)
        .map_err(|e| e.to_string())
        .and_then(|b| {
            zalo_client::session::write_private_with(&path, &b, false).map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the download index {}: {e}", path.display());
    }
}

/// Held from loading an index to saving it, so that no change is lost to another one made
/// meanwhile (and the two do not write the same temporary file).
static CHANGING: Mutex<()> = Mutex::new(());

fn changing() -> MutexGuard<'static, ()> {
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Loads the index, lets `change` edit it and saves it if it did, as one step: every change goes
/// through here. Blocks on the disk and on other changes, so call it from a blocking thread.
pub fn update<R>(root: &Path, uid: &str, change: impl FnOnce(&mut DownloadIndex) -> R) -> R {
    let _one = changing();
    let mut index = load(root, uid);
    let before = index.clone();
    let out = change(&mut index);
    if index != before {
        save(root, uid, &index);
    }
    out
}

/// Sign-out: removes the index and the kept files (the user's own saved files stay).
pub fn remove(root: &Path, uid: &str) {
    if let Some(p) = index_path(root, uid) {
        let _one = changing();
        let _ = std::fs::remove_file(p);
    }
    if let Some(d) = downloads_dir(root, uid) {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_is_found_while_the_file_is_intact() {
        let dir = zalo_client::testing::TempDir::new("zalor-download-index");
        let f = dir.path().join("a.pdf");
        std::fs::write(&f, b"hello").unwrap();
        let mut i = DownloadIndex::default();
        i.record("https://f/a", &f, 5, false, 1000);
        assert_eq!(i.lookup("https://f/a", 2000), Some(f.clone()));
        assert_eq!(i.lookup("https://f/b", 2000), None);
        std::fs::write(&f, b"changed!").unwrap();
        assert_eq!(i.lookup("https://f/a", 2000), None, "size differs");
        std::fs::remove_file(&f).unwrap();
        assert_eq!(i.lookup("https://f/a", 2000), None, "file is gone");
    }

    #[test]
    fn kept_files_expire_after_a_week_but_saved_ones_do_not() {
        let dir = zalo_client::testing::TempDir::new("zalor-download-shelf");
        let (kept, saved) = (dir.path().join("k"), dir.path().join("s"));
        std::fs::write(&kept, b"k").unwrap();
        std::fs::write(&saved, b"s").unwrap();
        let mut i = DownloadIndex::default();
        i.record("k", &kept, 1, false, 1000);
        i.record("s", &saved, 1, true, 1000);
        let late = 1000 + SHELF_LIFE_MS;
        assert!(i.lookup("k", late - 1).is_some());
        assert!(i.lookup("k", late).is_none());
        assert!(i.lookup("s", late).is_some());
        assert_eq!(i.prune(late - 1), Vec::<PathBuf>::new());
        assert_eq!(i.prune(late), vec![kept]);
        assert_eq!(i.len(), 1);
    }

    /// Two downloads finishing together both stay in the index: the second update waits for
    /// the first instead of loading what the first is about to overwrite.
    #[test]
    fn concurrent_updates_do_not_lose_entries() {
        use std::sync::mpsc;
        use std::time::Duration;

        let dir = zalo_client::testing::TempDir::new("zalor-download-update");
        let (loaded_tx, loaded_rx) = mpsc::channel();
        let (second_tx, second_rx) = mpsc::channel::<()>();
        let root = dir.path();
        std::thread::scope(|s| {
            s.spawn(move || {
                update(root, "1", |i| {
                    loaded_tx.send(()).unwrap();
                    // Stay between load and save while the other one tries to get in.
                    let _ = second_rx.recv_timeout(Duration::from_millis(300));
                    i.record("first", Path::new("/a"), 1, true, 5);
                });
            });
            loaded_rx.recv().unwrap();
            update(root, "1", |i| {
                i.record("second", Path::new("/b"), 1, true, 5);
            });
            let _ = second_tx.send(());
        });
        let urls: Vec<String> = load(root, "1")
            .entries()
            .map(|(url, _)| url.to_owned())
            .collect();
        assert_eq!(urls, ["first", "second"]);
    }

    #[test]
    fn many_updates_at_once_all_stay() {
        let dir = zalo_client::testing::TempDir::new("zalor-download-many");
        let start = std::sync::Barrier::new(16);
        std::thread::scope(|s| {
            for n in 0..16 {
                let (start, root) = (&start, dir.path());
                s.spawn(move || {
                    start.wait();
                    update(root, "1", |i| {
                        i.record(&format!("u{n}"), Path::new("/x"), 1, true, 5);
                    });
                });
            }
        });
        assert_eq!(load(dir.path(), "1").len(), 16);
    }

    #[test]
    fn the_index_round_trips_per_account() {
        let dir = zalo_client::testing::TempDir::new("zalor-download-store");
        let mut i = DownloadIndex::default();
        i.record("u", Path::new("/x"), 1, true, 5);
        save(dir.path(), "1", &i);
        assert_eq!(load(dir.path(), "1"), i);
        assert_eq!(load(dir.path(), "2"), DownloadIndex::default());
        assert_eq!(load(dir.path(), "../1"), DownloadIndex::default());
        assert!(
            downloads_dir(dir.path(), "1")
                .unwrap()
                .ends_with("media/1/ZaloDownloads")
        );
        assert!(downloads_dir(dir.path(), "a/b").is_none());
    }
}
