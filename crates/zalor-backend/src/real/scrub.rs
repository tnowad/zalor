//! What was recalled, deleted or has disappeared also leaves the copy the phone sync stored
//! (`history/<uid>/`) and the search index built from it (docs/history.md). The message history
//! says what was removed.

use crate::lock_order::{self, Rank, Ranked};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use std::sync::{Mutex, PoisonError};

use zalo_client::sync2::HistoryStore;
use zalo_realtime::ThreadKind;
use zalor_model::ConvId;

use super::map;
use super::stores::synced_search;
use crate::cache::history::{History, Limits};

/// The histories cleaned up since this process started.
static STARTED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Held while a file of the synced copy is read and written again: a sync must not write
/// between the two.
static SYNCED: Mutex<()> = Mutex::new(());

pub(crate) fn synced() -> Ranked<MutexGuard<'static, ()>> {
    lock_order::ranked(Rank::Synced, || {
        SYNCED.lock().unwrap_or_else(PoisonError::into_inner)
    })
}

/// How often each account's history was deleted by hand since the start, by data folder.
static DELETIONS: Mutex<BTreeMap<(PathBuf, String), u64>> = Mutex::new(BTreeMap::new());

/// Changes when `uid`'s history is deleted: what was read before must not be written after.
pub(crate) fn history_generation(root: &Path, uid: &str) -> u64 {
    let key = (root.to_path_buf(), uid.to_owned());
    let all = DELETIONS.lock().unwrap_or_else(PoisonError::into_inner);
    all.get(&key).copied().unwrap_or(0)
}

pub(crate) fn history_deleting(root: &Path, uid: &str) {
    let key = (root.to_path_buf(), uid.to_owned());
    let mut all = DELETIONS.lock().unwrap_or_else(PoisonError::into_inner);
    *all.entry(key).or_default() += 1;
}

/// Removes what searching the synced copy made: the signatures beside its files, and the old
/// index that held the messages' text.
pub(crate) fn forget_search_index(root: &Path, uid: &str) -> std::io::Result<()> {
    synced_search::forget(root, uid)
}

/// Once per start, and before anything stored is shown or searched: what disappeared while
/// zalor was not running leaves the disk, and so does what an earlier run or version removed
/// from the history only. Whoever calls this meanwhile waits for it. Not under the files' lock.
pub(crate) fn at_start(root: &Path, uid: &str) {
    crate::storage::finish_history_deletion(root, uid);
    // Of every account, not only this one: nothing reads it any more.
    synced_search::forget_legacy(root);
    let (Some(history), Some(folder)) = (
        History::open(root, uid),
        crate::cache::history::path_for(root, uid),
    ) else {
        return;
    };
    let mut started = lock_order::ranked(Rank::Started, || {
        STARTED.lock().unwrap_or_else(PoisonError::into_inner)
    });
    if started.contains(&folder) {
        return;
    }
    let now = map::now().millis();
    let (past, _) = crate::cache::files(root).with_pauses(|pause| {
        // What cannot be read makes `removed_from` fail below, so it is done again.
        let _ = history.enforce_pausing(Limits::default(), now, pause)?;
        history.removed_from(pause)
    });
    let others = expire_synced(root, uid, u64::try_from(now).unwrap_or(0));
    match (others, past) {
        (true, Ok(convs)) => {
            if removed(root, uid, &convs) {
                started.insert(folder);
            }
        }
        _ => log::warn!("cannot remove what disappeared from the message history"),
    }
}

/// The disappeared messages of the synced copy. `false` when that could not be done.
fn expire_synced(root: &Path, uid: &str, now: u64) -> bool {
    let store = HistoryStore::open(HistoryStore::dir_in(root, uid));
    let Ok(stored) = store.list() else {
        return false;
    };
    // Those that cannot be read are done again at a start that can.
    let mut done = stored.unread == 0;
    for c in stored.conversations {
        // One conversation at a time: others get the files in between.
        let _synced = synced();
        let files = crate::cache::files(root);
        if crate::cache::path_for(root, uid).is_none_or(|folder| files.signed_out(&folder)) {
            return true;
        }
        match store.prune_vanished(c.group, &c.thread_id, &[], now) {
            Ok(_) => {}
            Err(_) => done = false,
        }
    }
    done
}

/// Takes out of the other copies of `convs` what the history removed. `false` when something
/// could not be done: it is tried again at the next start. Not under the files' lock.
pub(crate) fn removed(root: &Path, uid: &str, convs: &[ConvId]) -> bool {
    let Some(history) = History::open(root, uid) else {
        return true;
    };
    let store = HistoryStore::open(HistoryStore::dir_in(root, uid));
    let mut done = true;
    for conv in convs {
        let Some((kind, thread)) = map::parse_conv(conv) else {
            continue;
        };
        let group = kind == ThreadKind::Group;
        // One conversation at a time: others get the files in between.
        let _synced = synced();
        let files = crate::cache::files(root);
        if crate::cache::path_for(root, uid).is_none_or(|folder| files.signed_out(&folder)) {
            return true;
        }
        let Ok(removal) = history.removal(conv) else {
            done = false;
            continue;
        };
        let up_to = u64::try_from(removal.deleted_before).unwrap_or(0);
        let keys: Vec<String> = removal.ids.iter().map(|i| i.as_str().to_owned()).collect();
        if keys.is_empty() && up_to == 0 {
            continue;
        }
        if store.remove(group, thread, &keys, up_to).is_err() {
            // Without the error: it names the conversation's file.
            log::warn!("cannot remove messages from the synced history");
            done = false;
        }
    }
    done
}

/// After a backup was put back: it may hold what was removed since it was made.
pub fn restored(root: &Path, uid: &str) {
    let found = History::open(root, uid).map(|history| {
        crate::cache::files(root)
            .with_pauses(|pause| history.removed_from(pause))
            .0
    });
    match found {
        Some(Ok(convs)) => {
            removed(root, uid, &convs);
        }
        Some(Err(e)) => log::warn!("cannot read the message history: {}", e.kind()),
        None => {}
    }
}

#[cfg(test)]
mod tests;
