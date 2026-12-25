//! The words read in photos, for search, on disk: one 0600 JSON file per account,
//! `ocr-index/<uid>.json` (`docs/ocr.md`), sealed like the other files kept on this device when
//! the account has a key (`zalo_client::at_rest`). The cache writer reads it once and writes it
//! with the cache, under the files' lock; sign-out removes it (it is on `PER_ACCOUNT`).
//!
//! While the list cannot be read (locked), what is removed is noted beside it, in
//! `<uid>.gone.json`: chat and message ids, no words, not sealed. It is applied when the list is
//! read, and removed once the list without them is written.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalo_client::at_rest::{self, Blob};
use zalor_model::{MAX_GONE, PhotoGone, PhotoText, Timestamp};
use zalor_ui::SharedModel;

/// The directory of the files, in the data directory.
const DIR: &str = "ocr-index";
/// A larger file than the model's limits can make is not read.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// A larger note of removals than [`MAX_GONE`] of them make is not read.
const MAX_NOTE_BYTES: u64 = 4 * 1024 * 1024;
/// What the file is sealed as.
const CONTEXT: &str = "ocr-index";

fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    zalo_client::session::is_account_id(uid).then(|| root.join(DIR).join(format!("{uid}.json")))
}

fn note_path(root: &Path, uid: &str) -> Option<PathBuf> {
    path(root, uid).map(|p| p.with_extension("gone.json"))
}

/// The removals noted while the list could not be read. A note that cannot be read means that
/// nobody knows what was removed: the list goes.
fn read_note(root: &Path, uid: &str) -> Vec<PhotoGone> {
    let Some(note) = note_path(root, uid) else {
        return Vec::new();
    };
    let found = match fs::metadata(&note) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Ok(m) if m.len() <= MAX_NOTE_BYTES => fs::read(&note)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok()),
        _ => None,
    };
    found.unwrap_or_else(|| {
        log::warn!("the photo text removals are not readable; the index is removed");
        write(root, uid, &[]);
        forget_note(root, uid);
        Vec::new()
    })
}

/// Stores the removals. Too many of them, or a failure to write, remove the list itself, which
/// needs no key. Says whether it worked.
pub(super) fn note(root: &Path, uid: &str, gone: &[PhotoGone]) -> bool {
    let Some(note) = note_path(root, uid) else {
        return true;
    };
    let written = gone.len() <= MAX_GONE
        && serde_json::to_vec(gone).is_ok_and(|bytes| {
            zalo_client::session::write_private_with(&note, &bytes, false).is_ok()
        });
    written || write(root, uid, &[])
}

/// The list is written without what the note names.
pub(super) fn forget_note(root: &Path, uid: &str) {
    if let Some(note) = note_path(root, uid)
        && let Err(e) = fs::remove_file(note)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove the photo text removals: {}", e.kind());
    }
}

/// The stored list, read into the model once per account.
pub(super) fn load_once(model: &SharedModel, root: &Path, account: &(String, u64)) {
    let loaded = model.lock().state().photo_texts_loaded();
    if loaded {
        return;
    }
    // Outside the model's lock: they read files. The note first: it is in the model also while
    // the list stays locked, so that a new note does not replace it.
    let noted = read_note(root, &account.0);
    {
        let mut core = model.lock();
        let state = core.state_mut();
        if state.data_epoch() == account.1 {
            state.restore_photo_gone(noted);
        }
    }
    let Some(stored) = read(root, &account.0) else {
        // Sealed and no key yet: the file stays as it is, and it is asked again later.
        return;
    };
    let mut core = model.lock();
    let state = core.state_mut();
    if state.data_epoch() == account.1 {
        state.load_photo_texts(stored);
    }
}

/// The stored list, empty for none and for one that is of no use; `None` when it is locked.
fn read(root: &Path, uid: &str) -> Option<Vec<PhotoText>> {
    let Some(path) = path(root, uid) else {
        return Some(Vec::new());
    };
    let bytes = match fs::metadata(&path) {
        Ok(m) if m.len() > MAX_BYTES => return Some(Vec::new()),
        Ok(_) => fs::read(&path),
        Err(e) => Err(e),
    };
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot read the photo text index: {}", e.kind());
            }
            return Some(Vec::new());
        }
    };
    let list = match at_rest::open_blob(root, uid, CONTEXT, bytes) {
        Blob::Bytes { bytes, .. } => serde_json::from_slice(&bytes).ok(),
        Blob::Locked => return None,
        Blob::Damaged => None,
    };
    Some(list.unwrap_or_else(|| {
        log::warn!("the photo text index is not readable; it is set aside and made again");
        let mut aside = path.clone().into_os_string();
        aside.push(".damaged");
        drop(fs::rename(&path, aside));
        Vec::new()
    }))
}

/// Removes every account's file, and what an interrupted write left. Says whether nothing
/// stays.
pub(super) fn erase(root: &Path) -> bool {
    let dir = root.join(DIR);
    let _files = super::files(root);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) => return e.kind() == io::ErrorKind::NotFound,
    };
    let mut gone = true;
    for entry in entries.flatten() {
        if let Err(e) = fs::remove_file(entry.path())
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("cannot remove a photo text index: {}", e.kind());
            gone = false;
        }
    }
    gone
}

/// Writes the list; an empty one removes the file. Says whether it worked.
pub(super) fn write(root: &Path, uid: &str, list: &[PhotoText]) -> bool {
    let Some(path) = path(root, uid) else {
        return true;
    };
    let done = if list.is_empty() {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    } else {
        serde_json::to_vec(list)
            .map_err(|e| e.to_string())
            .and_then(|plain| {
                at_rest::seal_blob(root, uid, CONTEXT, &plain).map_err(|e| e.to_string())
            })
            .and_then(|bytes| {
                zalo_client::session::write_private_with(&path, &bytes, false)
                    .map_err(|e| e.to_string())
            })
    };
    if let Err(e) = &done {
        log::warn!(
            "cannot write the photo text index: {}",
            zalo_redact::scrub(e)
        );
    }
    done.is_ok()
}

/// The oldest time the history's limit of `days` (0 for none) keeps.
pub(super) fn not_before(days: u32, now_ms: i64) -> Option<Timestamp> {
    (days > 0).then(|| Timestamp(now_ms - i64::from(days) * 86_400_000))
}
