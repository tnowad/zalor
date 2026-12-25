//! What this device already holds of a chat, read without a session: for the chat export, in
//! the app and in `zalor export`. Blocking; nothing here connects.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zalo_client::api::GroupMsg;
use zalo_client::sync2::{HistoryStore, to_group_msg};
use zalor_model::{ConvId, IncomingMessage, MsgId};
use zalor_ui::export_ui::LocalData;

use super::{download_index, files, map};
use crate::cache::history::History;

/// The messages of `conv` this device keeps, oldest first: the message history, and of the
/// history synced from the phone what the message history does not have. What was removed here
/// is left out, and so are disappearing messages: a copy would outlive them.
///
/// An error when the history of the chat is encrypted and cannot be opened now.
pub fn device_messages(
    data_dir: &Path,
    uid: &str,
    conv: &ConvId,
) -> std::io::Result<Vec<IncomingMessage>> {
    let synced = synced_messages(data_dir, uid, conv)?;
    let Some(history) = History::open(data_dir, uid) else {
        return Ok(synced);
    };
    let now = i64::try_from(now_ms()).unwrap_or(i64::MAX);
    let read = {
        let _files = crate::cache::files(data_dir);
        if history.conv_unreadable(conv)? {
            return Err(crate::cache::history::locked());
        }
        history
            .page(conv, None, usize::MAX / 2, now)
            .and_then(|page| Ok((page, history.removal(conv)?)))
    };
    let (page, removal) = match read {
        Ok(read) => read,
        Err(e) => {
            // What was removed is not known, so the synced copy cannot be shown either.
            log::warn!("cannot read the message history: {}", e.kind());
            return Ok(Vec::new());
        }
    };
    let timed: HashSet<&MsgId> = page.ttls.iter().map(|(id, _)| id).collect();
    let mut all: HashMap<MsgId, IncomingMessage> = synced
        .into_iter()
        .filter(|m| !removal.ids.contains(&m.server_id) && m.ts.millis() > removal.deleted_before)
        .map(|m| (m.server_id.clone(), m))
        .collect();
    for id in &timed {
        all.remove(*id);
    }
    for m in &page.messages {
        if !timed.contains(&m.server_id) {
            all.insert(m.server_id.clone(), m.clone());
        }
    }
    let mut all: Vec<_> = all.into_values().collect();
    all.sort_by_cached_key(|m| (m.ts, m.server_id.as_str().len(), m.server_id.clone()));
    Ok(all)
}

/// The chats the message history keeps something of, and how many more it holds that are
/// encrypted and cannot be opened now.
pub fn kept_chats(data_dir: &Path, uid: &str) -> (Vec<ConvId>, usize) {
    let Some(history) = History::open(data_dir, uid) else {
        return (Vec::new(), 0);
    };
    let _files = crate::cache::files(data_dir);
    match history.convs() {
        Ok((chats, unread)) => (chats, unread.0),
        Err(e) => {
            log::warn!("cannot read the message history: {}", e.kind());
            (Vec::new(), 0)
        }
    }
}

fn synced_messages(
    data_dir: &Path,
    uid: &str,
    conv: &ConvId,
) -> std::io::Result<Vec<IncomingMessage>> {
    let Some((thread, id)) = map::parse_conv(conv) else {
        return Ok(Vec::new());
    };
    if !zalo_client::session::is_account_id(uid) {
        return Ok(Vec::new());
    }
    let store = HistoryStore::open(HistoryStore::dir_in(data_dir, uid));
    let stored = match store.load(thread == zalo_realtime::ThreadKind::Group, id) {
        Ok(Some(stored)) => stored,
        Ok(None) => return Ok(Vec::new()),
        Err(e) => {
            // Sealed and out of reach: an export without it would pass for all of the chat.
            if let zalo_client::Error::Io(e) = &e
                && e.kind() == std::io::ErrorKind::PermissionDenied
            {
                return Err(std::io::Error::from(e.kind()));
            }
            log::warn!("cannot read the synced history of a conversation");
            return Ok(Vec::new());
        }
    };
    let synced = stored.to_synced();
    let mut messages: Vec<IncomingMessage> = stored
        .messages
        .iter()
        .filter(|m| m.ttl_ms() == 0)
        .map(|m| map::incoming(&to_group_msg(&synced, m, uid), uid))
        .collect();
    messages.sort_by_key(|m| m.ts);
    zalor_model::fold_live_updates(&mut messages);
    Ok(messages)
}

/// A message of a group's cloud history as the app shows it.
pub fn from_group_msg(message: &GroupMsg, self_uid: &str) -> IncomingMessage {
    map::incoming(message, self_uid)
}

/// The file on this device that holds what is at `url`: a download, else a cached picture.
pub fn local_file(data_dir: &Path, uid: &str, url: &str) -> Option<PathBuf> {
    let now = now_ms();
    download_index::load(data_dir, uid)
        .lookup(url, now)
        .or_else(|| cached_plain(url, files::media::cached_picture_path))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The picture cache's file for `url`, unless it is of an encrypted chat: the cache holds
/// bodies as served, so only its download, which is decrypted, counts.
fn cached_plain(url: &str, cached: impl FnOnce(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let plain = matches!(super::e2ee::media_target(url), Ok((_, None)));
    plain.then(|| cached(url)).flatten()
}

/// Whether the picture cache holds `url` of an encrypted chat: there, but only encrypted.
fn cached_locked(url: &str, cached: impl FnOnce(&str) -> Option<PathBuf>) -> bool {
    !matches!(super::e2ee::media_target(url), Ok((_, None))) && cached(url).is_some()
}

/// The above, for the app's export dialog.
pub fn local_data() -> LocalData {
    LocalData {
        history: |uid, conv| match zalo_client::session::data_dir() {
            Ok(dir) => device_messages(&dir, uid, conv),
            Err(_) => Ok(Vec::new()),
        },
        file: |uid, url| {
            let dir = zalo_client::session::data_dir().ok()?;
            local_file(&dir, uid, url)
        },
        locked: |_, url| cached_locked(url, files::media::cached_picture_path),
        temp: || {
            zalo_client::session::data_dir()
                .ok()
                .map(|dir| dir.join("export-tmp"))
        },
        session: |uid| {
            zalo_client::session::data_dir().map_or(0, |dir| crate::cache::sign_outs(&dir, uid))
        },
        watch: |uid, session, stop| {
            if let Ok(dir) = zalo_client::session::data_dir() {
                crate::cache::stop_at_sign_out(&dir, uid, session, stop);
            }
        },
        commit: |uid, session, write| {
            zalo_client::session::data_dir().is_ok_and(|dir| {
                crate::cache::unless_signed_out(&dir, uid, session, write).is_some()
            })
        },
    }
}

#[cfg(test)]
mod cached_tests {
    use super::*;

    #[test]
    fn a_still_encrypted_cached_picture_is_not_taken_for_the_file() {
        let cached = |_: &str| Some(PathBuf::from("cached"));
        assert!(cached_plain("https://f.zadn.vn/a.jpg", cached).is_some());
        let key = "A".repeat(43);
        let url = format!("https://f.zadn.vn/a.jpg?e2esession={key}");
        assert!(cached_plain(&url, cached).is_none());
        assert!(cached_locked(&url, cached));
        assert!(!cached_locked(&url, |_| None));
        assert!(!cached_locked("https://f.zadn.vn/a.jpg", cached));
    }
}

#[cfg(test)]
mod device_tests {
    use std::path::Path;

    use zalo_client::sync2::{SyncResult, SyncedConversation, SyncedMessage};
    use zalor_model::{HistoryOp, MessageBody, Reactions, Timestamp, UserId};

    use super::*;

    fn synced(data: &Path, ids: &[&str]) {
        let messages = ids
            .iter()
            .map(|id| SyncedMessage {
                msg_id: (*id).into(),
                cli_msg_id: (*id).into(),
                uid_from: Some("7".into()),
                sender_gid: String::new(),
                ts: 1_700_000_000_000,
                msg_type: 1,
                status: 4,
                content: format!("synced {id}"),
                meta: None,
            })
            .collect();
        let result = SyncResult {
            conversations: vec![SyncedConversation {
                partition: "oneone/7".into(),
                global_id: "7".into(),
                group: false,
                thread_id: Some("7".into()),
                last_ts: 1_700_000_000_000,
                last_msg_id: "1".into(),
                responded_by_me: false,
                messages,
            }],
            ..SyncResult::default()
        };
        HistoryStore::open(HistoryStore::dir_in(data, "100"))
            .save(&result, 1)
            .unwrap();
    }

    fn put(id: &str, ttl: i64) -> HistoryOp {
        HistoryOp::Put {
            conv: ConvId::new("u:7"),
            message: Box::new(IncomingMessage {
                server_id: MsgId::new(id),
                local_id: None,
                sender: UserId::new("7"),
                ts: Timestamp(i64::try_from(now_ms()).unwrap()),
                body: MessageBody::Text(format!("kept {id}")),
                reactions: Reactions::default(),
            }),
            ttl,
            plain: false,
        }
    }

    #[test]
    fn an_export_reads_the_history_without_what_was_removed_or_disappears() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        // Of the synced copy: 1 is removed here, 2 is only there, 3 disappears by the history.
        synced(data, &["1", "2", "3"]);
        let conv = ConvId::new("u:7");
        History::open(data, "100")
            .unwrap()
            .apply(&[
                put("4", 0),
                put("5", 600_000),
                put("3", 600_000),
                HistoryOp::Delete {
                    conv: conv.clone(),
                    msg: MsgId::new("1"),
                },
            ])
            .unwrap();
        let ids: Vec<_> = device_messages(data, "100", &conv)
            .unwrap()
            .into_iter()
            .map(|m| m.server_id.as_str().to_owned())
            .collect();
        assert_eq!(ids, ["2", "4"]);
        assert_eq!(kept_chats(data, "100"), (vec![conv], 0));
    }
}
