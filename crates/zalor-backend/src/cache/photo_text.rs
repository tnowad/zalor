//! The words read in photos, for search, on disk: one 0600 JSON file per account,
//! `ocr-index/<uid>.json` (`docs/ocr.md`). The cache writer reads it once and writes it with the
//! cache, under the files' lock; sign-out removes it (it is on `PER_ACCOUNT`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalor_model::{PhotoText, Timestamp};
use zalor_ui::SharedModel;

/// The directory of the files, in the data directory.
const DIR: &str = "ocr-index";
/// A larger file than the model's limits can make is not read.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    zalo_client::session::is_account_id(uid).then(|| root.join(DIR).join(format!("{uid}.json")))
}

/// The stored list, read into the model once per account.
pub(super) fn load_once(model: &SharedModel, root: &Path, account: &(String, u64)) {
    let loaded = model.lock().state().photo_texts_loaded();
    if loaded {
        return;
    }
    // Outside the model's lock: it reads a file.
    let stored = path(root, &account.0).map_or_else(Vec::new, |p| read(&p));
    let mut core = model.lock();
    let state = core.state_mut();
    if state.data_epoch() == account.1 {
        state.load_photo_texts(stored);
    }
}

fn read(path: &Path) -> Vec<PhotoText> {
    let bytes = match fs::metadata(path) {
        Ok(m) if m.len() > MAX_BYTES => return Vec::new(),
        Ok(_) => fs::read(path),
        Err(e) => Err(e),
    };
    match bytes {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            log::warn!("the photo text index is not valid; it is made again");
            Vec::new()
        }),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot read the photo text index: {}", e.kind());
            }
            Vec::new()
        }
    }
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
