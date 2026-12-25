//! The download index: which URL was downloaded to which file, so [`super::files`] reopens a
//! downloaded file instead of downloading it again (docs/re/cache-system.md, 3.9).
//!
//! | Here | Zalo PC |
//! |---|---|
//! | one JSON file per account, `download-index/<uid>.json`: URL to `{path, size, ...}` | `Media.db` `file(localPath, folderPath, ...)`; "a file with `localPath` that exists is opened, not downloaded again" |
//! | a file opened with the system's app is kept in `<data>/media/<uid>/ZaloDownloads/` | `media/<uid>/ZaloDownloads/` |
//! | an entry is used only while the file exists and has the recorded size | the `localPath` existence check (and `verifyChecksum` for a forwarded file) |
//! | an entry of a kept (not saved) file is dropped, and its file deleted, [`SHELF_LIFE_MS`] after the download; the file only while it is still what was downloaded ([`DownloadIndex::may_delete`]) | `enable_expired: true`, `min_shelf_life*: 7` days (`getMediaTTL`) |
//!
//! Deviations: the original counts the shelf life from when the server stops serving the file;
//! zalor counts from the download. A file saved to the user's own downloads folder never expires
//! and is never deleted (the original does not touch a user-chosen folder either).

use crate::lock_order::{self, Rank, Ranked};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

/// `min_shelf_life: 7` days.
pub const SHELF_LIFE_MS: u64 = 7 * 86_400_000;
const VERSION: u32 = 1;
/// How much later than the entry a file may have been modified and still be its download (FAT
/// keeps times to 2 s).
const MTIME_SLACK_MS: u128 = 2_000;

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

    /// Records that `url` was just written to `path`, a new file: whatever else was recorded
    /// there is gone, so its entry goes too.
    pub fn record(&mut self, url: &str, path: &Path, size: u64, saved: bool, now_ms: u64) {
        self.version = VERSION;
        let taken = path.display().to_string();
        self.files.retain(|_, e| e.path != taken);
        self.files.insert(
            url.to_owned(),
            Entry {
                path: taken,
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

    /// Whether the file of `entry`, already dropped from the index, is its download and may be
    /// deleted: no other entry has the path, and the file has the recorded size and was not
    /// modified since. The user may have deleted it and let another file take the name, or
    /// edited it.
    pub fn may_delete(&self, entry: &Entry) -> bool {
        if self.files.values().any(|e| e.path == entry.path) {
            return false;
        }
        let Ok(meta) = std::fs::metadata(&entry.path) else {
            return false;
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        meta.is_file()
            && meta.len() == entry.size
            && modified.is_some_and(|m| m.as_millis() <= u128::from(entry.at_ms) + MTIME_SLACK_MS)
    }

    /// Drops the entry of `url` (the caller deletes the file, if it [may](Self::may_delete)).
    pub fn forget(&mut self, url: &str) -> Option<Entry> {
        self.files.remove(url)
    }

    /// Puts back an entry whose file could not be removed after all.
    pub fn restore(&mut self, url: String, entry: Entry) {
        self.files.insert(url, entry);
    }

    /// Drops the entries past their shelf life and those whose file is gone; returns the files
    /// of expired kept entries that [may be deleted](Self::may_delete), for the caller to do so.
    pub fn prune(&mut self, now_ms: u64) -> Vec<PathBuf> {
        let mut expired = Vec::new();
        self.files.retain(|_, e| {
            if e.saved {
                return Path::new(&e.path).is_file();
            }
            if now_ms.abs_diff(e.at_ms) >= SHELF_LIFE_MS {
                expired.push(e.clone());
                return false;
            }
            Path::new(&e.path).is_file()
        });
        expired
            .iter()
            .filter(|e| self.may_delete(e))
            .map(|e| PathBuf::from(&e.path))
            .collect()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.files.len()
    }
}

/// `<root>/download-index/<uid>.json`; `None` for a uid that is not a plain id.
pub(in crate::real) fn index_path(root: &Path, uid: &str) -> Option<PathBuf> {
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
        .and_then(|b| parse(&b))
        .unwrap_or_default()
}

fn parse(bytes: &[u8]) -> Option<DownloadIndex> {
    serde_json::from_slice::<DownloadIndex>(bytes)
        .ok()
        .filter(|i| i.version == VERSION)
}

/// Where the one copy of an index that could not be understood is kept.
pub(in crate::real) fn bad_copy(path: &Path) -> PathBuf {
    path.with_extension("json.bad")
}

/// Moves an index that cannot be understood aside, so that the next save does not replace it.
/// The last such copy is the one kept.
fn set_aside(path: &Path) {
    if std::fs::read(path).is_ok_and(|b| parse(&b).is_none()) {
        let copy = bad_copy(path);
        log::warn!(
            "the download index is unreadable; keeping it as {}",
            zalo_redact::file_label(&copy)
        );
        if let Err(e) = std::fs::rename(path, &copy) {
            log::warn!("cannot keep {}: {e}", zalo_redact::file_label(&copy));
        }
        // Whatever wrote the bad file, the copy is the owner's alone, like the index.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let private = std::fs::Permissions::from_mode(0o600);
            if let Err(e) = std::fs::set_permissions(&copy, private) {
                log::warn!("cannot restrict {}: {e}", zalo_redact::file_label(&copy));
            }
        }
    }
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
        log::warn!(
            "cannot write the download index {}: {e}",
            zalo_redact::file_label(&path)
        );
    }
}

/// Held from loading an index to saving it, so that no change is lost to another one made
/// meanwhile (and the two do not write the same temporary file).
static CHANGING: Mutex<()> = Mutex::new(());

pub(in crate::real) fn changing() -> Ranked<MutexGuard<'static, ()>> {
    lock_order::ranked(Rank::Downloads, || {
        CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
    })
}

/// Loads the index, lets `change` edit it and saves it if it did, as one step: every change goes
/// through here. Blocks on the disk and on other changes, so call it from a blocking thread.
pub fn update<R>(root: &Path, uid: &str, change: impl FnOnce(&mut DownloadIndex) -> R) -> R {
    let _one = changing();
    if let Some(path) = index_path(root, uid) {
        set_aside(&path);
    }
    let mut index = load(root, uid);
    let before = index.clone();
    let out = change(&mut index);
    if index != before {
        save(root, uid, &index);
    }
    out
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
        let now = wall_ms();
        i.record("k", &kept, 1, false, now);
        i.record("s", &saved, 1, true, now);
        let late = now + SHELF_LIFE_MS;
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
                        let path = format!("/x{n}");
                        i.record(&format!("u{n}"), Path::new(&path), 1, true, 5);
                    });
                });
            }
        });
        assert_eq!(load(dir.path(), "1").len(), 16);
    }

    /// A bad index is not silently overwritten: one copy of it is kept.
    #[test]
    fn a_corrupt_index_is_kept_aside_before_it_is_replaced() {
        let dir = zalo_client::testing::TempDir::new("zalor-download-corrupt");
        let folder = dir.path().join("download-index");
        std::fs::create_dir_all(&folder).unwrap();
        for bad in ["{broken", "also broken"] {
            std::fs::write(folder.join("1.json"), bad).unwrap();
            update(dir.path(), "1", |i| {
                i.record("u", Path::new("/x"), 1, true, 5);
            });
            assert_eq!(load(dir.path(), "1").len(), 1);
            assert_eq!(
                std::fs::read_to_string(folder.join("1.json.bad")).unwrap(),
                bad
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let meta = std::fs::metadata(folder.join("1.json.bad")).unwrap();
                assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            }
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
        // The two files sign-out removes.
        let index = index_path(dir.path(), "1").unwrap();
        std::fs::remove_file(bad_copy(&index)).unwrap();
        std::fs::remove_file(index).unwrap();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    }

    fn wall_ms() -> u64 {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        u64::try_from(since.unwrap().as_millis()).unwrap()
    }

    /// The user deletes a downloaded file by hand and a later download takes its name: expiry of
    /// the first must not delete the second.
    #[test]
    fn expiry_spares_a_later_download_of_the_same_name() {
        let dir = zalo_client::testing::TempDir::new("zalor-download-reused");
        let path = dir.path().join("a.pdf");
        std::fs::write(&path, b"new!").unwrap();
        let now = wall_ms();
        let mut index = DownloadIndex::default();
        index.record("old", &path, 4, false, now - SHELF_LIFE_MS);
        index.record("new", &path, 4, false, now);
        assert!(index.prune(now).is_empty());
        assert_eq!(index.lookup("new", now), Some(path));
        assert_eq!(index.lookup("old", now), None);
    }

    /// A file that appeared at an expired entry's path is not that entry's download.
    #[test]
    fn expiry_spares_a_file_that_is_not_the_one_downloaded() {
        let dir = zalo_client::testing::TempDir::new("zalor-download-foreign");
        let newer = dir.path().join("newer");
        let other_size = dir.path().join("other-size");
        std::fs::write(&newer, b"mine").unwrap();
        std::fs::write(&other_size, b"longer than before").unwrap();
        let now = wall_ms();
        let mut index = DownloadIndex::default();
        index.record("a", &newer, 4, false, now - SHELF_LIFE_MS);
        index.record("b", &other_size, 4, false, now);
        assert!(index.prune(now + SHELF_LIFE_MS).is_empty());
        assert_eq!(index.len(), 0);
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
