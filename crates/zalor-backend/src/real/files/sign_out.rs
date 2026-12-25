//! What signing out removes from this computer, and the passing copies removed at start-up.
//!
//! | Removed | Where |
//! |---|---|
//! | the account's chat list and messages | `chat-cache/<uid>/` (and `<uid>.json`), `list-cache/`, `history/<uid>/` |
//! | its search index, stickers, own stickers, settings, drafts, to-dos, recent searches | `<folder>/<uid>.json` |
//! | messages waiting to be sent, and their files | `outbox/<uid>.json`, `outbox/<uid>/` |
//! | what else its folders hold by its name | [`PER_ACCOUNT`] |
//! | files opened or downloaded ahead (decrypted when end-to-end encrypted) | `media/<uid>/ZaloDownloads/`, `download-index/` |
//! | queue cursors, the sync identity key when it is this account's | `queues/<uid>.json`, `sync2.json` |
//! | pictures, avatars and the "not found" list, **of every account** (they are kept by URL, so whose they are is not known; they are downloaded again) | `<cache>/media/`, `<cache>/resp_cache/` |
//! | videos and other passing copies, of whoever | [`Platform::temp_dirs`], [`Platform::handoff_dirs`], [`Platform::reminder_dir`] |
//!
//! Kept: files the user saved, settings of the app, other accounts' files, the device identity,
//! trusted-device links and the end-to-end encryption key store (`e2ee/`: without it old
//! encrypted messages may not be readable again; the plaintexts it keeps for messages not yet
//! saved are removed from it).
//!
//! Nothing is emptied that is not an absolute path below a root, or that holds the folder the
//! user saves files to. In the picture cache only files are removed, never a folder.
//!
//! The account is noted in `signed-out/<uid>` before anything is removed, and the note goes when
//! all of its files have: a file that cannot be removed (Windows, while a player has it open) or
//! an app that ends half way leaves it for the next start. Passing copies are removed at the next
//! start anyway. Links are never followed, and nothing is logged
//! about a file but the kind of error.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zalo_client::at_rest::account as data_key;

use zalo_client::accounts::{PER_ACCOUNT, account_entries};
use zalo_client::session::{
    SIGNED_OUT_DIR, is_account_id as plain, note_signed_out, write_private,
};
use zalo_client::sync2::{IDENTITY_FILE, SyncIdentity};

use super::download_index;
use crate::real::e2ee;
use crate::real::platform::Platform;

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

/// A folder zalor may delete from: a full path, and not a root (an empty `TMPDIR` or cache
/// variable would otherwise make a path relative to wherever the app was started).
pub(super) fn usable(dir: &Path) -> bool {
    dir.is_absolute() && dir.parent().is_some()
}

/// Whether the folder the user saves files to is `path` or inside it.
fn holds_saved<P: Platform>(platform: &P, path: &Path) -> bool {
    let Some(saved) = platform.downloads_dir() else {
        return false;
    };
    let resolved = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let holds = resolved(&saved).starts_with(resolved(path));
    if holds {
        log::warn!("the folder files are saved to is inside one of zalor's own: it is left");
    }
    holds
}

/// Removes a file, a link (not what it points at) or a folder with all in it. Returns whether
/// nothing is left; what can be removed is, whatever else cannot.
pub(super) fn remove(path: &Path) -> bool {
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

/// Removes what is in `dir` and keeps the folder; with `folders` false, only its files and
/// links. A `dir` that is a link, or not [`usable`], is left alone.
fn empty<P: Platform>(platform: &P, dir: &Path, folders: bool) -> bool {
    if !usable(dir) || !is_real_dir(dir) || holds_saved(platform, dir) {
        return true;
    }
    match fs::read_dir(dir) {
        Ok(entries) => each(entries.flatten(), |e| {
            (!folders && e.file_type().is_ok_and(|t| t.is_dir())) || remove(&e.path())
        }),
        Err(e) => {
            failed(&e);
            false
        }
    }
}

/// What the note in `signed-out/<uid>` says when the imported history is to go too.
const AND_IMPORTED: &[u8] = b"imported";

/// Whether the note of `uid` asks for its imported history as well.
fn imported_owed(root: &Path, uid: &str) -> bool {
    plain(uid)
        && fs::read(root.join(SIGNED_OUT_DIR).join(uid)).is_ok_and(|note| note == AND_IMPORTED)
}

fn remove_imported(root: &Path, uid: &str) -> bool {
    each(
        account_entries(&root.join("imported-history"), uid),
        |path| remove_below(root, &path),
    )
}

/// Removes what was imported of `uid`'s history, when asked for at sign-out. Noted first: a
/// file that cannot be removed now, or an app that ends here, leaves it for [`retry`].
pub(in crate::real) fn delete_imported<P: Platform>(platform: &P, uid: &str) {
    let Ok(root) = platform.sync_root() else {
        return;
    };
    if plain(uid) {
        owe(platform, uid);
        let note = root.join(SIGNED_OUT_DIR).join(uid);
        if let Err(e) = write_private(&note, AND_IMPORTED) {
            log::warn!("cannot note what is to be removed: {e}");
        }
    }
    remove_imported(&root, uid);
}

/// Every file of account `uid` under the data folder `root` (not the login, not the keys).
fn account_paths(root: &Path, uid: &str) -> Vec<PathBuf> {
    // The chat cache first: its folder goes before the stub.
    let mut paths = crate::cache::account_paths(root, uid);
    for dir in PER_ACCOUNT.iter().filter(|d| d.sign_out) {
        for path in account_entries(&root.join(dir.name), uid) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths.extend(download_index::downloads_dir(root, uid));
    paths
}

/// Removes `uid`'s backup key from the keyring or Keystore. False only when `setup` says one is
/// stored there and it cannot be removed now.
fn forget_backup_key<P: Platform>(platform: &P, setup: Option<&Path>, uid: &str) -> bool {
    let Some(setup) = setup else {
        return true;
    };
    if !setup.exists() {
        return true;
    }
    let kept = crate::backup::auto::says_kept(setup);
    let failed = match platform.e2ee_keyring() {
        Some(secrets) => crate::backup::auto::forget_key(secrets.as_ref(), uid).is_err(),
        None => true,
    };
    if failed && kept {
        log::warn!("the backup key cannot be removed yet");
    }
    !(failed && kept)
}

/// Removes the files of account `uid`. Returns whether all are gone. A sync key that does not
/// say whose it is goes only when `unnamed_key` (the account is the one signing out).
fn remove_account<P: Platform>(platform: &P, root: &Path, uid: &str, unnamed_key: bool) -> bool {
    crate::real::composer::my_stickers::forget(root, uid);
    // The cache writer may be writing this account from what the model held a moment ago.
    let _files = crate::cache::signing_out(root, uid);
    let _one = download_index::changing();
    // The backup key first: while it cannot be removed, the file that says it is stored stays,
    // and the next start tries again.
    let backup = crate::backup::auto::setup_path(root, uid);
    let mut key_left = !forget_backup_key(platform, backup.as_deref(), uid);
    // The key of the encrypted files: what cannot be removed below cannot be read either.
    let sealed = data_key::has_sealed(root, uid);
    let keyring = platform.e2ee_keyring();
    key_left |= !data_key::forget(root, uid, keyring.as_deref()) && sealed;
    let mut all = !key_left;
    if imported_owed(root, uid) {
        all &= remove_imported(root, uid);
    }
    all &= each(account_paths(root, uid), |path| {
        (key_left && Some(&path) == backup.as_ref())
            || holds_saved(platform, &path)
            || remove_below(root, &path)
    });
    if plain(uid) {
        // Empty now, unless something else is in it.
        let folder = root.join("media").join(uid);
        if is_real_dir(&root.join("media")) && is_real_dir(&folder) {
            let _ = fs::remove_dir(folder);
        }
    }
    let identity = root.join(IDENTITY_FILE);
    // A sealed key that cannot be opened now may be another account's.
    if !zalo_client::seal::is_unopenable(&identity)
        && SyncIdentity::owner(&identity).map_or(unnamed_key, |owner| owner == uid)
    {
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
    // Files only: were the cache folder the data folder, `media/<uid>/` would be in there.
    each(["media", "resp_cache"], |dir| {
        empty(platform, &cache.join(dir), false)
    })
}

/// How long the calendar file another process wrote may still be on its way to the calendar.
const REMINDER_IN_USE: Duration = Duration::from_mins(10);

/// Removes the calendar files of reminders (`zalor-reminder-<pid>.ics`) from `dir`, which is
/// not zalor's own folder: nothing else in it is touched, nor a fresh one of another running
/// copy.
fn remove_reminders(dir: &Path) {
    if !dir.is_absolute() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.strip_prefix("zalor-reminder-"))
            .and_then(|rest| rest.strip_suffix(".ics"))
            .filter(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= REMINDER_IN_USE);
        if meta.is_file() && (old || pid == std::process::id().to_string()) {
            remove(&entry.path());
        }
    }
}

/// Removes the passing copies: at sign-out, and at start-up what an earlier run left. Blocks.
pub(in crate::real) fn remove_temporary<P: Platform>(platform: &P) {
    for dir in platform.temp_dirs() {
        empty(platform, &dir, true);
    }
    platform.sweep_temp();
    // An export to Android's picker is written here first.
    if let Ok(root) = platform.sync_root() {
        empty(platform, &root.join("export-tmp"), true);
    }
    if let Some(dir) = platform.reminder_dir() {
        remove_reminders(&dir);
    }
}

/// Whether the files of `uid` are noted to be removed ([`owe`], `zalor logout`). Blocks.
pub(in crate::real) fn noted<P: Platform>(platform: &P, uid: &str) -> bool {
    platform
        .sync_root()
        .is_ok_and(|root| plain(uid) && crate::cache::files(&root).noted(&root, uid))
}

/// Notes that the files of `uid` are to be removed, until [`run`] has removed them all. Blocks.
pub(in crate::real) fn owe<P: Platform>(platform: &P, uid: &str) {
    let Ok(root) = platform.sync_root() else {
        return;
    };
    if let Err(e) = zalo_client::accounts::remember_accounts(&root, [uid]) {
        log::warn!("cannot note the account: {e}");
    }
    // A note that is there may ask for more than a new one would.
    if !imported_owed(&root, uid)
        && let Err(e) = note_signed_out(&root, uid)
    {
        log::warn!("cannot note what is to be removed: {e}");
    }
}

/// Everything sign-out removes, after the account's writes have stopped. `uid` is `None` when
/// no account is known. Blocks.
pub(in crate::real) fn run<P: Platform>(platform: &P, uid: Option<&str>) {
    zalor_ui::diagnostics::clear();
    platform.clear_queue_store(uid);
    let mut all = remove_shared_cache(platform);
    remove_temporary(platform);
    for dir in platform.handoff_dirs() {
        empty(platform, &dir, true);
    }
    let (Some(uid), Ok(root)) = (uid, platform.sync_root()) else {
        return;
    };
    all &= remove_account(platform, &root, uid, true);
    let keyring = platform.e2ee_keyring();
    all &= e2ee::purge_journal(&root, uid, keyring.as_deref());
    if all && plain(uid) {
        remove_below(&root, &root.join(SIGNED_OUT_DIR).join(uid));
    }
}

/// Tries again what earlier sign-outs could not remove, except for `signed_in`, whose files
/// are in use. Blocks.
pub(in crate::real) fn retry<P: Platform>(platform: &P, signed_in: Option<&str>) {
    let Ok(root) = platform.sync_root() else {
        return;
    };
    let owed = root.join(SIGNED_OUT_DIR);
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
        let keyring = platform.e2ee_keyring();
        let journal = e2ee::purge_journal(&root, uid, keyring.as_deref());
        if remove_account(platform, &root, uid, signed_in.is_none()) && cache && journal {
            remove(&entry.path());
        }
    }
}

/// `uid` is signed in again: its files are wanted. Returns false if the note of an earlier
/// sign-out cannot be removed; it is then told apart from a later one. Blocks.
#[must_use]
pub(in crate::real) fn keep<P: Platform>(platform: &P, uid: &str) -> bool {
    let Ok(root) = platform.sync_root() else {
        return true;
    };
    if !plain(uid) {
        return true;
    }
    remove_below(&root, &root.join(SIGNED_OUT_DIR).join(uid));
    crate::cache::signed_in(&root, uid);
    crate::cache::files(&root).outlive_note(&root, uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command line's `logout --remove` goes by the other list.
    #[test]
    fn what_signing_out_removes_is_part_of_what_removing_an_account_does() {
        let root = Path::new("/data");
        let all = zalo_client::accounts::account_files(root, None, "42");
        for path in account_paths(root, "42") {
            assert!(
                all.iter().any(|a| path.starts_with(a)),
                "{}",
                path.display()
            );
        }
    }

    #[test]
    fn only_a_full_path_below_a_root_is_emptied() {
        for path in ["", "zalor", "./zalor", "../cache/media", "/"] {
            assert!(!usable(Path::new(path)), "{path:?}");
        }
        assert!(usable(&std::env::temp_dir().join("zalor")));
    }
}
