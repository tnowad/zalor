//! Taking a chat cache that waited for its key into the running one. The model merges what the
//! folder holds with what it has; the writer writes that; the old folder is removed only once
//! what was written has been read back and holds what only this device had.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use zalor_model::{CACHED_MESSAGES, ClientEvent, ConversationKind, MessageBody, MsgId, Snapshot};
use zalor_ui::SharedModel;

use super::store::{self, beside};
use super::{path_for, vanish, waiting_folders};

/// A waiting folder that is in the model and not yet known to be on the disk.
pub(super) struct Joining {
    folder: PathBuf,
    older: Snapshot,
    /// Some of it did not read, or is not part of what the model takes.
    partial: bool,
}

/// Puts what waits of `uid` into `model`. Nothing while the key is not at hand, or for a model
/// of another account. Returns what is to be settled after the next write.
pub(super) fn take_in(model: &SharedModel, data_dir: &Path, uid: &str) -> Vec<Joining> {
    let mut joining = Vec::new();
    let Some(current) = path_for(data_dir, uid) else {
        return joining;
    };
    if zalo_client::at_rest::key(data_dir, uid).is_none()
        || super::signed_out_note(data_dir, uid).exists()
    {
        return joining;
    }
    for folder in waiting_folders(&current) {
        let Ok(read) = store::read_folder(&folder) else {
            continue;
        };
        if read.snapshot.account.user_id.as_str() != uid {
            continue;
        }
        let partial = !read.damaged.is_empty()
            || fs::read_dir(folder.join(store::ASIDE)).is_ok_and(|mut d| d.next().is_some());
        let mut older = read.snapshot;
        let mut core = model.lock();
        let state = core.state_mut();
        if state.account().is_some_and(|a| a.user_id.as_str() != uid)
            || state.signed_out_by_user().is_some()
        {
            return joining;
        }
        // A group the model already shows messages of fetches its own: older ones from the
        // cache could leave a hole nothing fills.
        let direct: HashSet<_> = older
            .conversations
            .iter()
            .filter(|c| matches!(c.kind, ConversationKind::Direct { .. }))
            .map(|c| c.id.clone())
            .collect();
        older.messages.retain(|chat| {
            direct.contains(&chat.conv)
                || state
                    .messages(&chat.conv)
                    .is_none_or(|w| w.iter().next().is_none())
        });
        state.apply(ClientEvent::Restored(Box::new(older.clone())));
        drop(core);
        joining.push(Joining {
            folder,
            older,
            partial,
        });
    }
    joining
}

/// Called once the model that holds `joining` was written to `current`: each folder whose
/// content reads back from there is removed, any other is kept aside. Those that could not be
/// checked are returned, for another try.
pub(super) fn settle(data_dir: &Path, uid: &str, current: &Path, joining: Vec<Joining>) {
    let Ok(written) = store::read_folder(current) else {
        return;
    };
    let now = super::now_ms();
    let stamp = crate::aside::stamp();
    for (n, one) in joining.into_iter().enumerate() {
        if !one.partial && holds(&written.snapshot, &one.older, now) {
            // Renamed first: a kill half-way through the removal leaves nothing to join.
            let gone = beside(&one.folder, ".joined");
            store::remove_path(&gone);
            match fs::rename(&one.folder, &gone) {
                Ok(()) => store::remove_path(&gone),
                Err(e) => log::warn!("cannot remove the joined chat cache: {}", e.kind()),
            }
        } else if let Err(e) =
            crate::aside::keep(data_dir, uid, &format!("{stamp}-{n}"), &one.folder)
        {
            log::warn!("cannot keep the old chat cache aside: {}", e.kind());
        }
    }
}

/// Whether `written` has what `older` holds and the server does not.
fn holds(written: &Snapshot, older: &Snapshot, now: i64) -> bool {
    let ttls: std::collections::HashMap<&MsgId, i64> = [older, written]
        .into_iter()
        .flat_map(|s| s.vanish.messages.iter().map(|(id, ttl)| (id, *ttl)))
        .collect();
    let recalled: HashSet<&MsgId> = written
        .messages
        .iter()
        .flat_map(|c| &c.messages)
        .filter(|m| m.body == MessageBody::Recalled)
        .map(|m| &m.server_id)
        .collect();
    let stars = older.starred.iter().all(|s| {
        ttls.contains_key(&s.server_id)
            || recalled.contains(&s.server_id)
            || written
                .starred
                .iter()
                .any(|w| w.conv == s.conv && w.server_id == s.server_id)
    });
    let (mine, old) = (&written.organizer, &older.organizer);
    let organizer = old
        .notes
        .iter()
        .all(|(k, note)| mine.notes.get(k) == Some(note))
        && old.collections.all().iter().all(|c| {
            mine.collections.all().iter().any(|w| {
                w.name == c.name
                    && c.items.iter().all(|i| {
                        recalled.contains(&i.server_id) || w.contains(&i.conv, &i.server_id)
                    })
            })
        })
        && old.planner.own.iter().all(|o| {
            mine.planner
                .own
                .iter()
                .any(|w| w.title == o.title && w.at == o.at)
        });
    let (mine, old) = (&written.arrangement, &older.arrangement);
    let arrangement = old.folders.iter().all(|f| {
        mine.folders
            .iter()
            .any(|w| w.name == f.name && w.rules == f.rules)
    }) && old.archived.keys().all(|k| mine.archived.contains_key(k))
        && old.snoozed.keys().all(|k| mine.snoozed.contains_key(k))
        && old
            .messages
            .iter()
            .all(|m| mine.messages.iter().any(|w| w.msg == m.msg));
    let messages = older.messages.iter().all(|chat| {
        let direct = older
            .conversations
            .iter()
            .any(|c| c.id == chat.conv && matches!(c.kind, ConversationKind::Direct { .. }));
        if !direct {
            return true;
        }
        // A full window has made room for newer ones: what is older than all of it is the
        // message history's to keep.
        let written_chat: Vec<_> = written
            .messages
            .iter()
            .filter(|c| c.conv == chat.conv)
            .flat_map(|c| &c.messages)
            .collect();
        let floor = (written_chat.len() >= CACHED_MESSAGES)
            .then(|| written_chat.iter().map(|m| m.ts).min())
            .flatten();
        let have: HashSet<&MsgId> = written
            .messages
            .iter()
            .filter(|c| c.conv == chat.conv)
            .flat_map(|c| &c.messages)
            .map(|m| &m.server_id)
            .collect();
        chat.messages.iter().all(|m| {
            have.contains(&m.server_id)
                || floor.is_some_and(|floor| m.ts < floor)
                || vanish::expired(ttls.get(&m.server_id).copied().unwrap_or(0), m.ts, now)
        })
    });
    stars && organizer && arrangement && messages
}
