//! What signing out removes from this computer, and the passing copies removed at start-up.
//!
//! | Removed | Where |
//! |---|---|
//! | the account's chat list and messages | `chat-cache/`, `list-cache/`, `history/<uid>/` |
//! | its search index, stickers, settings, drafts, to-dos, recent searches | `<folder>/<uid>.json` |
//! | files opened or downloaded ahead (decrypted when end-to-end encrypted) | `media/<uid>/ZaloDownloads/`, `download-index/` |
//! | queue cursors, the sync identity key when it is this account's | `queues/<uid>.json`, `sync2.json` |
//! | pictures, avatars and the "not found" list, **of every account** (they are kept by URL, so whose they are is not known; they are downloaded again) | `<cache>/media/`, `<cache>/resp_cache/` |
//! | videos and other passing copies, of whoever | [`Platform::temp_dirs`], [`Platform::handoff_dirs`], [`Platform::reminder_dir`] |
//!
//! Kept: files the user saved, settings of the app, other accounts' files, the device identity,
//! trusted-device links and the end-to-end encryption key store (`e2ee/`: without it old
//! encrypted messages may not be readable again).
//!
//! A file that cannot be removed (Windows, while a player has it open) does not stop sign-out:
//! passing copies are removed at the next start anyway, and for the rest the account is noted in
//! `signed-out/<uid>` to be tried again then. Links are never followed, and nothing is logged
//! about a file but the kind of error.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalo_client::sync2::{HistoryStore, IDENTITY_FILE, SyncIdentity};

use super::download_index;
use crate::real::composer::sticker_store;
use crate::real::platform::Platform;
use crate::real::stores::{draft_store, list_store, recent_store, search_index, versions_store};
use crate::real::todo::todo_store;

/// `<root>/signed-out/<uid>`: a removal that has to be tried again.
const OWED: &str = "signed-out";

/// A plain account id, never a path.
fn plain(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn failed(e: &io::Error) {
    log::warn!("cannot remove one of zalor's files: {}", e.kind());
}

/// Runs `remove` on every item, also after one failed. Returns whether all succeeded.
fn each<T>(items: impl IntoIterator<Item = T>, mut remove: impl FnMut(T) -> bool) -> bool {
    let mut all = true;
    for item in items {
        all &= remove(item);
    }
    all
}

/// Removes a file, a link (not what it points at) or a folder with all in it. Returns whether
/// nothing is left; what can be removed is, whatever else cannot.
fn remove(path: &Path) -> bool {
    let result = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path).or_else(|_| {
            // One file in the way must not keep the others.
            for entry in fs::read_dir(path)?.flatten() {
                remove(&entry.path());
            }
            fs::remove_dir(path)
        }),
        // A link to a folder is removed like a folder on Windows.
        Ok(m) => fs::remove_file(path).or_else(|e| {
            if m.file_type().is_symlink() {
                fs::remove_dir(path)
            } else {
                Err(e)
            }
        }),
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => {
            failed(&e);
            false
        }
    }
}

/// [`remove`] for `path` below `root`, unless a folder on the way there is a link: what is
/// behind it is not zalor's to delete.
fn remove_below(root: &Path, path: &Path) -> bool {
    let linked = path
        .ancestors()
        .skip(1)
        .take_while(|folder| *folder != root)
        .any(|folder| fs::symlink_metadata(folder).is_ok_and(|m| m.file_type().is_symlink()));
    if linked {
        log::warn!("a folder of zalor's data is a link: what it holds is left");
        return true;
    }
    remove(path)
}

/// Removes what is in `dir` and keeps the folder. A `dir` that is a link is left alone.
fn empty(dir: &Path) -> bool {
    if !is_real_dir(dir) {
        return true;
    }
    match fs::read_dir(dir) {
        Ok(entries) => each(entries.flatten(), |e| remove(&e.path())),
        Err(e) => {
            failed(&e);
            false
        }
    }
}

/// Every file of account `uid` under the data folder `root` (not the login, not the keys).
fn account_paths(root: &Path, uid: &str) -> Vec<PathBuf> {
    let index = download_index::index_path(root, uid);
    let files = [
        crate::cache::path_for(root, uid),
        list_store::path(root, uid),
        search_index::path(root, uid),
        sticker_store::path(root, uid),
        versions_store::path(root, uid),
        draft_store::path(root, uid),
        recent_store::path(root, uid),
        recent_store::words_path(root, uid),
        todo_store::path(root, uid),
        index.clone(),
    ];
    let mut paths = Vec::new();
    for file in files.into_iter().flatten() {
        // What a killed process left while writing it.
        let mut tmp = file.as_os_str().to_owned();
        tmp.push(".tmp");
        paths.push(PathBuf::from(tmp));
        paths.push(file);
    }
    paths.extend(index.map(|i| download_index::bad_copy(&i)));
    if plain(uid) {
        paths.push(HistoryStore::dir_in(root, uid));
    }
    paths.extend(download_index::downloads_dir(root, uid));
    paths
}

/// Removes the files of account `uid`. Returns whether all are gone.
fn remove_account(root: &Path, uid: &str) -> bool {
    search_index::forget(uid);
    let _one = download_index::changing();
    let mut all = each(account_paths(root, uid), |path| remove_below(root, &path));
    if plain(uid) {
        // Empty now, unless something else is in it.
        let folder = root.join("media").join(uid);
        if is_real_dir(&root.join("media")) && is_real_dir(&folder) {
            let _ = fs::remove_dir(folder);
        }
    }
    let identity = root.join(IDENTITY_FILE);
    if SyncIdentity::owner(&identity).is_none_or(|owner| owner == uid) {
        all &= remove(&identity);
    }
    all
}

/// The picture cache and the "not found" list.
fn remove_shared_cache<P: Platform>(platform: &P) -> bool {
    platform.forget_failed_urls();
    let Some(cache) = platform.cache_dir() else {
        return true;
    };
    each(["media", "resp_cache"], |dir| empty(&cache.join(dir)))
}

/// Removes the calendar files of reminders (`zalor-reminder-<pid>.ics`) from `dir`, which is
/// not zalor's own folder: nothing else in it is touched.
fn remove_reminders(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_str().is_some_and(|name| {
            name.strip_prefix("zalor-reminder-")
                .and_then(|rest| rest.strip_suffix(".ics"))
                .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
        });
        if ours && entry.file_type().is_ok_and(|t| t.is_file()) {
            remove(&entry.path());
        }
    }
}

/// Removes the passing copies: at sign-out, and at start-up what an earlier run left. Blocks.
pub(in crate::real) fn remove_temporary<P: Platform>(platform: &P) {
    for dir in platform.temp_dirs() {
        empty(&dir);
    }
    if let Some(dir) = platform.reminder_dir() {
        remove_reminders(&dir);
    }
}

/// Everything sign-out removes, after the account's writes have stopped. `uid` is `None` when
/// no account is known. Blocks.
pub(in crate::real) fn run<P: Platform>(platform: &P, uid: Option<&str>) {
    platform.clear_queue_store(uid);
    let mut all = remove_shared_cache(platform);
    remove_temporary(platform);
    for dir in platform.handoff_dirs() {
        empty(&dir);
    }
    let (Some(uid), Ok(root)) = (uid, platform.sync_root()) else {
        return;
    };
    all &= remove_account(&root, uid);
    if !all && plain(uid) {
        let note = root.join(OWED).join(uid);
        if let Err(e) = zalo_client::session::write_private_with(&note, b"", false) {
            log::warn!("cannot note what is left to remove: {e}");
        }
    }
}

/// Tries again what earlier sign-outs could not remove, except for `signed_in`, whose files
/// are in use. Blocks.
pub(in crate::real) fn retry<P: Platform>(platform: &P, signed_in: Option<&str>) {
    let Ok(root) = platform.sync_root() else {
        return;
    };
    let owed = root.join(OWED);
    if !is_real_dir(&owed) {
        return;
    }
    let Ok(entries) = fs::read_dir(&owed) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(uid) = name.to_str().filter(|uid| plain(uid)) else {
            continue;
        };
        if Some(uid) == signed_in {
            continue;
        }
        platform.clear_queue_store(Some(uid));
        let cache = remove_shared_cache(platform);
        if remove_account(&root, uid) && cache {
            remove(&entry.path());
        }
    }
}

/// `uid` is signed in again: its files are wanted. Blocks.
pub(in crate::real) fn keep<P: Platform>(platform: &P, uid: &str) {
    if let Ok(root) = platform.sync_root()
        && plain(uid)
    {
        remove_below(&root, &root.join(OWED).join(uid));
    }
}
