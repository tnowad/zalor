//! Chat-list actions on the real client (`docs/re/chat-list-actions.md`).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Pin` | `pinconvers/updatev2` (`actionType` 1 pin, 2 unpin) |
//! | `MarkUnread` | `conv/addUnreadMark` / `conv/removeUnreadMark` |
//! | `Archive` | `archivedchat/list` (for its version), then `archivedchat/update` |
//! | `Hide` | `hiddenconvers/get-all` (is a PIN set?), then `hiddenconvers/add-remove` |
//! | `Delete` | `message/deleteconver` / `group/deleteconver` (`onlyMe` 1) |
//! | `LoadLabels` / `SaveLabels` | `convlabel/get` / `convlabel/update` (the whole list) |
//! | `SearchStored` | no call: the synced history on disk |
//!
//! Every write is unverified (request shapes from the PC bundle; none was sent live). The model
//! has already applied the change; an error here reaches it as `ListEvent::Settled` and rolls it
//! back.
//!
//! Realtime controls from the account's other devices: `pinned_convers`, `archived_chat`,
//! `mark_unread`, `label_convers` and `hidden_chat`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use tokio::task::JoinHandle;
use zalo_client::Transport;
use zalo_client::api::chat_actions::{
    AddUnreadMark, ArchiveRef, DeleteGroupConversation, DeleteMarker, DeleteUserConversation,
    GetLabels, LabelItem, RemoveUnreadMark, RemovedMark, UnreadMarkRef, UpdateArchived,
    UpdateHidden, UpdateLabels, UpdatePinned, hidden_change, pin_change, prefixed,
};
use zalo_client::api::{GetLastMsgs, ListArchived, ListHidden};
use zalo_client::compose::{fetch_group_history, fetch_hidden, is_self};
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::{
    ClientEvent, ConvId, Label, LastRef, ListCommand, ListEvent, MsgId, StoredHit, Timestamp,
    search::{Query, searchable_text},
};
use zalor_ui::i18n::t;

use std::path::Path;

use zalo_client::sync2::StoredConversation;

use super::local_history;
use super::search_index::{self, Doc, SearchIndex};
use super::{Live, map, row_sync};
use crate::cache::history::History;

/// The control `act_type`s of changes made on another device.
const CONTROLS: [&str; 5] = [
    "pinned_convers",
    "archived_chat",
    "mark_unread",
    "label_convers",
    "hidden_chat",
];

/// Stored messages one search may return.
const STORED_LIMIT: usize = 100;

/// Whether `c` is one of this module's controls.
pub(in crate::real) fn handles(c: &ControlEvent) -> bool {
    CONTROLS.contains(&c.act_type.as_str()) || row_sync::CONTROLS.contains(&c.act_type.as_str())
}

pub(in crate::real) fn command<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    c: ListCommand,
) -> JoinHandle<()> {
    tokio::spawn(run(live.clone(), c))
}

/// Tells the model how a ticket ended.
fn settle<T: Transport + 'static>(live: &Live<T>, ticket: u64, result: Result<(), String>) {
    if let Err(e) = &result {
        log::warn!("chat list action failed: {e}");
    }
    live.emit(ClientEvent::List(ListEvent::Settled {
        ticket,
        error: result.err(),
    }));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, c: ListCommand) {
    match c {
        ListCommand::LoadLabels => load_labels(&live).await,
        ListCommand::Pin {
            ticket,
            conv,
            pinned,
        } => {
            let r = pin(&live, &conv, pinned).await;
            settle(&live, ticket, r);
        }
        ListCommand::MarkUnread {
            ticket,
            conv,
            unread,
            last,
        } => {
            let r = mark_unread(&live, &conv, unread, last).await;
            settle(&live, ticket, r);
        }
        ListCommand::Archive {
            ticket,
            conv,
            archive,
        } => {
            let r = archive_conv(&live, &conv, archive).await;
            settle(&live, ticket, r);
        }
        ListCommand::Hide { ticket, conv, hide } => {
            let r = hide_conv(&live, &conv, hide).await;
            settle(&live, ticket, r);
        }
        ListCommand::Delete { ticket, conv, last } => {
            // "Delete all" of a folder or a selection asks for many at once. The permit
            // cannot fail: the semaphore is never closed.
            let _permit = DELETES.acquire().await;
            let r = delete_conv(&live, &conv, last).await;
            settle(&live, ticket, r);
        }
        ListCommand::SaveLabels {
            ticket,
            labels,
            version,
        } => match save_labels(&live, labels, version).await {
            Ok(version) => live.emit(ClientEvent::List(ListEvent::LabelsSaved {
                ticket,
                version,
            })),
            Err(e) => {
                settle(&live, ticket, Err(e));
                // The server's list is the truth after a refused save.
                load_labels(&live).await;
            }
        },
        ListCommand::SearchStored { query } => search_stored(&live, query).await,
        ListCommand::SetMute {
            conv,
            until_ms,
            now_ms,
        } => row_sync::set_mute(&live, &conv, until_ms, now_ms).await,
        ListCommand::SetNickname {
            ticket,
            user,
            nickname,
        } => {
            let r = row_sync::set_nickname(&live, &user, &nickname).await;
            settle(&live, ticket, r);
        }
        ListCommand::SetHiddenPin { ticket, hash } => {
            let r = row_sync::set_hidden_pin(&live, hash).await;
            settle(&live, ticket, r);
        }
        ListCommand::ReportMessage {
            ticket,
            conv,
            msg,
            quoted,
            reason,
            text,
        } => match row_sync::report_message(&live, &conv, msg, quoted, reason, text).await {
            Ok(()) => live.emit(ClientEvent::List(ListEvent::Reported { ticket })),
            Err(e) => settle(&live, ticket, Err(e)),
        },
        ListCommand::Report {
            ticket,
            conv,
            reason,
            text,
        } => match row_sync::report(&live, &conv, reason, text).await {
            Ok(()) => live.emit(ClientEvent::List(ListEvent::Reported { ticket })),
            Err(e) => settle(&live, ticket, Err(e)),
        },
    }
}

/// How many conversations are deleted on the server at a time.
static DELETES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

fn thread(conv: &ConvId) -> Result<(ThreadKind, &str), String> {
    map::parse_conv(conv).ok_or_else(|| format!("{conv:?} is not a Zalo conversation"))
}

async fn pin<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    pinned: bool,
) -> Result<(), String> {
    let (kind, id) = thread(conv)?;
    let ids = vec![prefixed(kind == ThreadKind::Group, id)];
    let call = if pinned {
        UpdatePinned::pin(ids)
    } else {
        UpdatePinned::unpin(ids)
    };
    live.api
        .call_api_raw(&call, &live.codec)
        .await
        .map(drop)
        .map_err(|e| e.to_string())
}

async fn mark_unread<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    unread: bool,
    last: Option<LastRef>,
) -> Result<(), String> {
    let (kind, id) = thread(conv)?;
    let group = kind == ThreadKind::Group;
    if unread {
        let mark = mark_ref(live, conv, id, last);
        let call = if group {
            AddUnreadMark {
                groups: vec![mark],
                users: vec![],
            }
        } else {
            AddUnreadMark {
                groups: vec![],
                users: vec![mark],
            }
        };
        return live
            .api
            .call_api_raw(&call, &live.codec)
            .await
            .map(drop)
            .map_err(|e| e.to_string());
    }
    let removed = vec![RemovedMark {
        id: id.to_owned(),
        ts: map::now().millis(),
    }];
    let call = if group {
        RemoveUnreadMark {
            groups: removed,
            users: vec![],
        }
    } else {
        RemoveUnreadMark {
            groups: vec![],
            users: removed,
        }
    };
    live.api
        .call_api_raw(&call, &live.codec)
        .await
        .map(drop)
        .map_err(|e| e.to_string())
}

/// `{id, cliMsgId, fromUid, ts}` of the conversation's last message. The real `cliMsgId` comes
/// from the messages the backend remembers; without a message the mark names the conversation
/// alone (`cliMsgId` 0; inferred to be accepted).
fn mark_ref<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    id: &str,
    last: Option<LastRef>,
) -> UnreadMarkRef {
    let Some(last) = last else {
        return UnreadMarkRef {
            id: id.to_owned(),
            cli_msg_id: "0".to_owned(),
            from_uid: id.to_owned(),
            ts: map::now().millis().to_string(),
        };
    };
    let known = live.known().get(conv, &last.global_msg_id).cloned();
    let from_uid = known
        .as_ref()
        .map(|m| m.uid_from.to_string())
        .filter(|u| !u.is_empty() && u != "0")
        .unwrap_or_else(|| last.sender.as_str().to_owned());
    UnreadMarkRef {
        id: id.to_owned(),
        cli_msg_id: known.map_or(last.cli_msg_id, |m| m.cli_msg_id.to_string()),
        from_uid,
        ts: last.ts.millis().to_string(),
    }
}

async fn archive_conv<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    archive: bool,
) -> Result<(), String> {
    let (kind, id) = thread(conv)?;
    // PC sends the version of the list it has; zalor keeps none, so it asks.
    let version = live
        .api
        .call_api(&ListArchived::default(), &live.codec)
        .await
        .map_err(|e| e.to_string())?
        .version;
    let call = UpdateArchived {
        ids: vec![ArchiveRef::new(kind == ThreadKind::Group, id)],
        version,
        action_type: if archive {
            zalo_client::api::chat_actions::ARCHIVE_ADD
        } else {
            zalo_client::api::chat_actions::ARCHIVE_REMOVE
        },
    };
    live.api
        .call_api(&call, &live.codec)
        .await
        .map(drop)
        .map_err(|e| e.to_string())
}

async fn hide_conv<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    hide: bool,
) -> Result<(), String> {
    let (kind, id) = thread(conv)?;
    let key = (kind == ThreadKind::Group, id.to_owned());
    if hide {
        let state = live
            .api
            .call_api(&ListHidden, &live.codec)
            .await
            .map_err(|e| e.to_string())?;
        let has_pin = state
            .pin
            .as_ref()
            .is_some_and(|p| !p.is_null() && p.as_str() != Some(""));
        if !has_pin {
            return Err(t("hidden.need_pin").to_owned());
        }
    }
    let call = if hide {
        UpdateHidden {
            add: vec![key],
            del: vec![],
        }
    } else {
        UpdateHidden {
            add: vec![],
            del: vec![key],
        }
    };
    live.api
        .call_api_raw(&call, &live.codec)
        .await
        .map(drop)
        .map_err(|e| e.to_string())
}

/// The newest message the backend remembers for a conversation (a group, or a person).
fn remembered_last<T: Transport + 'static>(
    live: &Live<T>,
    kind: ThreadKind,
    id: &str,
) -> Option<DeleteMarker> {
    let recent = live
        .recent
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let m = recent.iter().rev().find(|m| match kind {
        ThreadKind::Group => m.id_to.as_str() == id,
        ThreadKind::User => {
            (m.uid_from.as_str() == id && m.id_to.as_str() == live.uid)
                || (m.id_to.as_str() == id && m.uid_from.as_str() == live.uid)
        }
    })?;
    Some(marker(live, &m.uid_from, &m.cli_msg_id, &m.msg_id))
}

/// The newest message of a conversation nobody opened in zalor, asked of the server: the newest
/// group page of one message, or (a person has no history call) the `get-last-msgs` preload the
/// chat list is made of.
async fn fetched_last<T: Transport + 'static>(
    live: &Live<T>,
    kind: ThreadKind,
    id: &str,
) -> Result<DeleteMarker, String> {
    let none = || t("list.delete_no_message").to_owned();
    match kind {
        ThreadKind::Group => {
            let page = fetch_group_history(&live.api, &live.codec, id, None, 1)
                .await
                .map_err(|e| e.to_string())?;
            let m = page.group_msgs.last().ok_or_else(none)?;
            Ok(marker(live, &m.uid_from, &m.cli_msg_id, &m.msg_id))
        }
        ThreadKind::User => {
            let last = live
                .api
                .call_api(&GetLastMsgs::default(), &live.codec)
                .await
                .map_err(|e| e.to_string())?;
            let me = live.uid.as_str();
            let m = last
                .msgs
                .iter()
                .filter(|m| {
                    (m.uid_from.as_str() == id && m.id_to.as_str() == me)
                        || (m.id_to.as_str() == id && is_self(m.uid_from.as_str(), me))
                })
                .max_by_key(|m| m.msg_id.as_u64())
                .ok_or_else(none)?;
            Ok(marker(live, &m.uid_from, &m.cli_msg_id, &m.msg_id))
        }
    }
}

fn marker<T: Transport + 'static>(
    live: &Live<T>,
    owner: &impl ToString,
    cli_msg_id: &impl ToString,
    msg_id: &impl ToString,
) -> DeleteMarker {
    let owner = owner.to_string();
    DeleteMarker {
        owner_id: if owner == "0" || owner.is_empty() {
            live.uid.clone()
        } else {
            owner
        },
        cli_msg_id: cli_msg_id.to_string(),
        global_msg_id: msg_id.to_string(),
    }
}

async fn delete_conv<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    last: Option<LastRef>,
) -> Result<(), String> {
    let (kind, id) = thread(conv)?;
    // The delete names the newest message; its real `cliMsgId` is the remembered one.
    let conver = match last {
        Some(l) => {
            let known = live.known().get(conv, &l.global_msg_id).cloned();
            match known {
                Some(m) => marker(live, &m.uid_from, &m.cli_msg_id, &m.msg_id),
                None => DeleteMarker {
                    owner_id: l.sender.as_str().to_owned(),
                    cli_msg_id: l.cli_msg_id,
                    global_msg_id: l.global_msg_id,
                },
            }
        }
        None => match remembered_last(live, kind, id) {
            Some(m) => m,
            None => fetched_last(live, kind, id).await?,
        },
    };
    let cli_msg_id = map::now().millis().to_string();
    match kind {
        ThreadKind::Group => {
            let call = DeleteGroupConversation {
                grid: id.to_owned(),
                cli_msg_id,
                conver,
            };
            super::actions::send_action(live, conv, &call).await
        }
        ThreadKind::User => {
            let call = DeleteUserConversation {
                to_id: id.to_owned(),
                cli_msg_id,
                conver,
            };
            super::actions::send_action(live, conv, &call).await
        }
    }
    .map_err(|e| e.to_string())
}

// ---- labels -------------------------------------------------------------------------------------

/// `g<id>` / bare uid (as the label list has them) to the model's id.
fn label_conv(raw: &str) -> ConvId {
    match raw.strip_prefix('g') {
        Some(g) if !g.is_empty() => map::conv_id(ThreadKind::Group, g),
        _ => map::conv_id(ThreadKind::User, raw),
    }
}

fn conv_label(conv: &ConvId) -> Option<String> {
    let (kind, id) = map::parse_conv(conv)?;
    Some(match kind {
        ThreadKind::Group => prefixed(true, id),
        ThreadKind::User => id.to_owned(),
    })
}

pub(in crate::real) fn label_from_wire(item: &LabelItem) -> Label {
    Label {
        id: item.id,
        text: item.text.clone(),
        text_key: item.text_key.clone(),
        color: item.color.clone(),
        emoji: item.emoji.clone(),
        offset: item.offset,
        create_time: item.create_time.as_i64().unwrap_or_default(),
        conversations: item.conversations.iter().map(|c| label_conv(c)).collect(),
    }
}

pub(in crate::real) fn label_to_wire(label: &Label) -> LabelItem {
    LabelItem {
        id: label.id,
        text: label.text.clone(),
        text_key: label.text_key.clone(),
        conversations: label.conversations.iter().filter_map(conv_label).collect(),
        color: label.color.clone(),
        offset: label.offset,
        emoji: label.emoji.clone(),
        create_time: label.create_time.into(),
        extra: serde_json::Map::new(),
    }
}

pub(in crate::real) async fn load_labels<T: Transport + 'static>(live: &Live<T>) {
    // The server's `conv_label` version (login `extra_ver`) is not ahead of the stored labels:
    // no call (PC label manager `getAll`: "use cache").
    if let Some(l) = live.labels_to_reuse() {
        log::info!(
            "labels: {} from the store (version {})",
            l.label_data.len(),
            l.version
        );
        announce_labels(live, &l);
        return;
    }
    match live.api.call_api(&GetLabels, &live.codec).await {
        Ok(l) => {
            log::info!("labels: {} (version {})", l.label_data.len(), l.version);
            live.keep_labels(&l);
            announce_labels(live, &l);
        }
        Err(e) => {
            log::warn!("cannot load the labels: {e}");
            if let Some(l) = live.stored_labels() {
                announce_labels(live, &l);
            }
        }
    }
}

fn announce_labels<T: Transport + 'static>(
    live: &Live<T>,
    l: &zalo_client::api::chat_actions::Labels,
) {
    live.emit(ClientEvent::List(ListEvent::LabelsLoaded {
        labels: l.label_data.iter().map(label_from_wire).collect(),
        version: l.version,
    }));
}

async fn save_labels<T: Transport + 'static>(
    live: &Live<T>,
    labels: Vec<Label>,
    version: i64,
) -> Result<i64, String> {
    let call = UpdateLabels {
        labels: labels.iter().map(label_to_wire).collect(),
        version,
    };
    let answer = live
        .api
        .call_api(&call, &live.codec)
        .await
        .map_err(|e| e.to_string())?;
    Ok(answer.version.max(version))
}

// ---- search -------------------------------------------------------------------------------------

/// Messages of the synced history that match `query`, newest first. They come from the
/// persistent search index ([`super::search_index`]), brought up to date with the synced
/// conversations that changed since it was written.
async fn search_stored<T: Transport + 'static>(live: &Arc<Live<T>>, query: String) {
    let Some(q) = Query::new(&query) else {
        return;
    };
    let (uid, root) = (live.uid.clone(), live.sync_root.clone());
    // Before the copies are listed: a deletion from here on makes the list stale.
    let since = root
        .as_deref()
        .map_or(0, |r| crate::real::scrub::history_generation(r, &uid));
    let stored = live.stored_conversations().await;
    // The search saves its index (and keeps it in memory): neither after sign-out.
    let fence = live.fence.clone();
    let search = move || {
        if let Some(root) = root.as_deref() {
            crate::real::scrub::at_start(root, &uid);
        }
        // Only the index is written; reading the history holds up no sign-out.
        let hits = fence.write(|| stored_hits(root.as_deref(), &uid, &stored, &q, since))?;
        let mut marked = Vec::new();
        let hits = with_local_hits(root.as_deref(), &uid, hits, &q, &mut marked);
        Some((hits, marked))
    };
    let (hits, marked) = super::blocking(move || Ok(search().unwrap_or_default()))
        .await
        .unwrap_or_default();
    if !marked.is_empty() {
        live.emit(ClientEvent::Unencrypted { msgs: marked });
    }
    live.emit(ClientEvent::List(ListEvent::StoredHits { query, hits }));
}

/// Adds what the history on this device matches to the synced copy's `hits`, and drops those
/// of them that were removed here since.
fn with_local_hits(
    root: Option<&Path>,
    uid: &str,
    hits: Vec<StoredHit>,
    q: &Query,
    unencrypted: &mut Vec<MsgId>,
) -> Vec<StoredHit> {
    let Some((root, history)) = root.and_then(|root| Some((root, History::open(root, uid)?)))
    else {
        return hits;
    };
    let files = crate::cache::files(root);
    let (hits, removed) =
        files.with_pauses(|pause| local_hits(&history, hits, q, unencrypted, pause));
    // The account's data is going: nothing of it is shown.
    if removed { Vec::new() } else { hits }
}

fn local_hits(
    history: &History,
    mut hits: Vec<StoredHit>,
    q: &Query,
    unencrypted: &mut Vec<MsgId>,
    pause: crate::cache::Pause,
) -> Vec<StoredHit> {
    let now = map::now().millis();
    let (found, marked) = local_history::matching(history, now, STORED_LIMIT, pause, |m| {
        searchable_text(&m.body).is_some_and(|text| q.score(&text).is_some())
    })
    .unwrap_or_else(|e| {
        log::warn!("cannot search the message history: {}", e.kind());
        (Vec::new(), Vec::new())
    });
    unencrypted.extend(marked);
    let mut removed: HashMap<ConvId, (HashSet<MsgId>, i64)> = HashMap::new();
    hits.retain(|hit| {
        let (gone, before) = removed
            .entry(hit.conv.clone())
            .or_insert_with(|| history.removed(&hit.conv).unwrap_or_default());
        hit.message.ts.millis() > *before && !gone.contains(&hit.message.server_id)
    });
    // The copy here is the newer one: it has the edits.
    let here: HashSet<(&ConvId, &MsgId)> = found.iter().map(|(c, m)| (c, &m.server_id)).collect();
    hits.retain(|hit| !here.contains(&(&hit.conv, &hit.message.server_id)));
    hits.extend(
        found
            .into_iter()
            .map(|(conv, message)| StoredHit { conv, message }),
    );
    hits.sort_by_key(|hit| std::cmp::Reverse(hit.message.ts));
    hits.truncate(STORED_LIMIT);
    hits
}

fn stored_hits(
    root: Option<&Path>,
    uid: &str,
    stored: &[StoredConversation],
    q: &Query,
    since: u64,
) -> Vec<StoredHit> {
    let now_ms = u64::try_from(map::now().millis()).unwrap_or(0);
    let run = |index: &mut SearchIndex| {
        for s in stored {
            let sig = (s.synced_at, s.last_ts, s.messages.len());
            if !index.is_stale(s.group, &s.thread_id, sig) {
                continue;
            }
            let conv = s.to_synced();
            let docs = s
                .messages
                .iter()
                .filter(|m| !m.vanished(&[], now_ms))
                .filter_map(|m| {
                    let message =
                        map::incoming(&zalo_client::sync2::to_group_msg(&conv, m, uid), uid);
                    if message.body.is_notice() {
                        return None;
                    }
                    Some(Doc {
                        key: m.key(),
                        ts: m.ts,
                        text: searchable_text(&message.body)?,
                    })
                })
                .collect();
            index.set_conv(s.group, &s.thread_id, sig, docs);
        }
        let keep = stored
            .iter()
            .map(|s| search_index::conv_key(s.group, &s.thread_id))
            .collect();
        index.retain(&keep);
        let changed = index.take_dirty();
        if changed {
            index.reindex();
        }
        let found: Vec<_> = index
            .search(q, STORED_LIMIT)
            .into_iter()
            .map(|(f, _)| f)
            .collect();
        (found, changed)
    };
    let found = match root {
        Some(root) => search_index::with(root, uid, |index| {
            // Deleted since the copies were listed: indexing them would write them back.
            if crate::real::scrub::history_generation(root, uid) != since {
                return Vec::new();
            }
            let (found, changed) = run(index);
            if changed {
                search_index::save(root, uid, index);
            }
            found
        }),
        None => run(&mut SearchIndex::new()).0,
    };
    hits_of(stored, &found, uid, now_ms)
}

/// The messages of `found` in the stored conversations, in the order found. Each conversation
/// with a hit is converted and walked once, however many hits it has.
fn hits_of(
    stored: &[StoredConversation],
    found: &[search_index::Found],
    uid: &str,
    now_ms: u64,
) -> Vec<StoredHit> {
    let mut wanted: HashMap<(bool, &str), HashSet<&str>> = HashMap::new();
    for f in found {
        wanted
            .entry((f.group, f.thread.as_str()))
            .or_default()
            .insert(f.key.as_str());
    }
    let mut at = HashMap::new();
    for s in stored {
        let conv = (s.group, s.thread_id.as_str());
        let Some(keys) = wanted.remove(&conv) else {
            continue;
        };
        #[cfg(test)]
        stored_search_tests::CONVERSIONS.set(stored_search_tests::CONVERSIONS.get() + 1);
        let synced = s.to_synced();
        for m in &s.messages {
            let Some(&key) = keys.get(m.key().as_str()) else {
                continue;
            };
            // The index is only rebuilt when a stored conversation changes, so a message whose
            // time ran out since is left out here (disappearing messages leave search too).
            if !m.vanished(&[], now_ms) {
                at.entry((conv, key))
                    .or_insert_with(|| zalo_client::sync2::to_group_msg(&synced, m, uid));
            }
        }
    }
    found
        .iter()
        .filter_map(|f| {
            let g = at.get(&((f.group, f.thread.as_str()), f.key.as_str()))?;
            let kind = if f.group {
                ThreadKind::Group
            } else {
                ThreadKind::User
            };
            Some(StoredHit {
                conv: map::conv_id(kind, &f.thread),
                message: map::incoming(g, uid),
            })
        })
        .collect()
}

// ---- other devices ------------------------------------------------------------------------------

pub(in crate::real) fn control<T: Transport + 'static>(live: &Arc<Live<T>>, c: &ControlEvent) {
    match c.act_type.as_str() {
        "pinned_convers" if c.act == "update" => match pin_change(&c.data) {
            Some(change) => live.emit(ClientEvent::List(ListEvent::PinsChanged {
                convs: change
                    .convs
                    .iter()
                    .map(|(g, id)| {
                        map::conv_id(
                            if *g {
                                ThreadKind::Group
                            } else {
                                ThreadKind::User
                            },
                            id,
                        )
                    })
                    .collect(),
                pinned: change.pinned,
                at: c.ts.map_or_else(map::now, Timestamp),
            })),
            None => log::debug!("a pinned_convers control without ids"),
        },
        "archived_chat" if c.act == "update" => {
            tokio::spawn(reload_archived(live.clone()));
        }
        "mark_unread" => {
            tokio::spawn(reload_unread_marks(live.clone()));
        }
        "label_convers" if c.act == "update" => {
            let live = live.clone();
            tokio::spawn(async move { load_labels(&live).await });
        }
        "hidden_chat" => hidden_control(live, c),
        "mute" | "alias" => row_sync::control(live, c),
        other => log::debug!("chat list control not handled: {other}/{}", c.act),
    }
}

fn hidden_control<T: Transport + 'static>(live: &Live<T>, c: &ControlEvent) {
    let conv = |(g, id): &(bool, String)| {
        map::conv_id(
            if *g {
                ThreadKind::Group
            } else {
                ThreadKind::User
            },
            id,
        )
    };
    match c.act.as_str() {
        "add_remove" => {
            let change = hidden_change(&c.data);
            live.emit(ClientEvent::List(ListEvent::HiddenChanged {
                hide: change.hide.iter().map(conv).collect(),
                unhide: change.unhide.iter().map(conv).collect(),
            }));
        }
        "reset" => live.emit(ClientEvent::List(ListEvent::HiddenSet(Vec::new()))),
        _ => log::debug!("hidden_chat control not handled: {}", c.act),
    }
}

/// The "Other" tab as the server has it now.
async fn reload_archived<T: Transport + 'static>(live: Arc<Live<T>>) {
    match live
        .api
        .call_api(&ListArchived::default(), &live.codec)
        .await
    {
        Ok(list) => live.emit(ClientEvent::List(ListEvent::ArchivedSet(
            list.items
                .iter()
                .map(|i| {
                    let (g, id) = i.key();
                    map::conv_id(
                        if g {
                            ThreadKind::Group
                        } else {
                            ThreadKind::User
                        },
                        &id,
                    )
                })
                .collect(),
        ))),
        Err(e) => log::warn!("cannot reload the archived chats: {e}"),
    }
}

/// The hand-set unread marks as the server has them now.
async fn reload_unread_marks<T: Transport + 'static>(live: Arc<Live<T>>) {
    use zalo_client::api::GetUnreadMarks;
    match live.api.call_api(&GetUnreadMarks, &live.codec).await {
        Ok(r) => live.emit(ClientEvent::List(ListEvent::UnreadMarksSet(
            r.data
                .keys()
                .map(|(g, id)| {
                    map::conv_id(
                        if g {
                            ThreadKind::Group
                        } else {
                            ThreadKind::User
                        },
                        &id,
                    )
                })
                .collect(),
        ))),
        Err(e) => log::warn!("cannot reload the unread marks: {e}"),
    }
}

/// The pause before the first try to read the hidden chats again (it doubles), and the longest.
const HIDDEN_PAUSE: Duration = Duration::from_secs(3);
const HIDDEN_PAUSE_MAX: Duration = Duration::from_mins(5);

/// Reads the hidden chats again, after growing pauses, until it works: while nothing is stored
/// no chat is shown, and that must end without the user. One such task at a time.
pub(in crate::real) fn retry_hidden<T: Transport + 'static>(live: &Arc<Live<T>>) {
    let mut running = live
        .hidden_retry
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if running.as_ref().is_some_and(|task| !task.is_finished()) {
        return;
    }
    let mut pause = HIDDEN_PAUSE;
    let weak = Arc::downgrade(live);
    let task = tokio::spawn(async move {
        loop {
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(HIDDEN_PAUSE_MAX);
            let Some(live) = weak.upgrade() else {
                return;
            };
            match fetch_hidden(&live.api, &live.codec).await {
                Ok((Some(keys), raw)) => return report_hidden(&live, Some(&keys), &raw),
                Ok((None, _)) => {}
                // The sign-in is over: the next one reads the list itself.
                Err(e) if e.is_session_expired() => return,
                Err(e) => log::warn!("cannot read the hidden chats: {e}"),
            }
        }
    });
    *running = Some(task.abort_handle());
}

/// Tells the model which chats are hidden and their PIN, as soon as the server said so. `None`: the call
/// failed, so the model keeps not knowing (or what it knew).
pub(in crate::real) fn report_hidden<T: Transport + 'static>(
    live: &Live<T>,
    hidden: Option<&std::collections::HashSet<(bool, String)>>,
    raw: &serde_json::Value,
) {
    let event = match hidden {
        Some(keys) => ListEvent::HiddenSet(
            keys.iter()
                .map(|(g, id)| {
                    map::conv_id(
                        if *g {
                            ThreadKind::Group
                        } else {
                            ThreadKind::User
                        },
                        id,
                    )
                })
                .collect(),
        ),
        None => ListEvent::HiddenUnavailable,
    };
    if hidden.is_some()
        && let Some(task) = live
            .hidden_retry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    {
        task.abort();
    }
    live.emit(ClientEvent::List(event));
    row_sync::announce_pin(live, raw);
}

/// What the chat-list load tells the model beyond the rows.
pub(in crate::real) fn after_load<T: Transport + 'static>(live: &Arc<Live<T>>) {
    row_sync::after_load(live);
    let live = live.clone();
    tokio::spawn(async move { load_labels(&live).await });
}

#[cfg(test)]
mod stored_search_tests {
    use super::*;
    use std::cell::Cell;
    use zalo_client::sync2::SyncedMessage;

    thread_local! {
        /// Stored conversations copied for their hits.
        pub(super) static CONVERSIONS: Cell<usize> = const { Cell::new(0) };
    }

    fn stored(thread: &str, texts: &[(u64, &str)]) -> StoredConversation {
        StoredConversation {
            version: 1,
            group: false,
            thread_id: thread.into(),
            partition: String::new(),
            global_id: String::new(),
            last_ts: 100,
            synced_at: 1,
            responded_by_me: true,
            messages: texts
                .iter()
                .map(|&(ts, text)| SyncedMessage {
                    msg_id: ts.to_string(),
                    cli_msg_id: ts.to_string(),
                    uid_from: Some(thread.into()),
                    sender_gid: String::new(),
                    ts,
                    msg_type: 1,
                    status: 3,
                    content: text.into(),
                    meta: None,
                })
                .collect(),
        }
    }

    /// Several hits in one conversation, between hits of another: newest first, each in its
    /// own conversation.
    #[test]
    fn a_search_that_listed_the_copies_before_a_deletion_indexes_nothing() {
        let dir = zalo_client::testing::TempDir::new("zalor-search-deleted");
        let root = dir.path();
        let stored = [stored("1", &[(10, "báo cáo a")])];
        let q = Query::new("bao cao").unwrap();
        let index = root.join("search-index").join("me.json");
        let since = crate::real::scrub::history_generation(root, "me");
        crate::real::scrub::history_deleting(root, "me");
        assert!(stored_hits(Some(root), "me", &stored, &q, since).is_empty());
        assert!(!index.exists());
        let since = crate::real::scrub::history_generation(root, "me");
        assert_eq!(stored_hits(Some(root), "me", &stored, &q, since).len(), 1);
        assert!(index.exists());
        crate::real::scrub::forget_search_index(root, "me").unwrap();
    }

    #[test]
    fn hits_of_several_conversations_keep_their_order() {
        let stored = [
            stored("1", &[(10, "báo cáo a"), (30, "báo cáo c"), (40, "khác")]),
            stored("2", &[(20, "báo cáo b")]),
        ];
        let q = Query::new("bao cao").unwrap();
        let hits: Vec<(String, u64)> = stored_hits(None, "me", &stored, &q, 0)
            .into_iter()
            .map(|h| (h.conv.to_string(), h.message.ts.0.unsigned_abs()))
            .collect();
        let expected = [("u:1", 30), ("u:2", 20), ("u:1", 10)].map(|(c, t)| (c.to_owned(), t));
        assert_eq!(hits, expected);
    }

    /// A hundred hits in one long conversation copy it once, not once per hit, and a
    /// conversation without a hit not at all.
    #[test]
    fn each_conversation_with_hits_is_converted_once() {
        let texts: Vec<(u64, &str)> = (1..=2_000)
            .map(|n| (n, if n % 20 == 0 { "báo cáo" } else { "khác" }))
            .collect();
        let stored = [stored("1", &texts), stored("2", &[(1, "khác")])];
        let q = Query::new("bao cao").unwrap();
        CONVERSIONS.set(0);
        assert_eq!(stored_hits(None, "me", &stored, &q, 0).len(), 100);
        assert_eq!(CONVERSIONS.get(), 1);
    }

    /// The loop `hits_of` replaced (47c569d), which searched the conversations once per hit.
    fn old_hits_of(
        stored: &[StoredConversation],
        found: &[search_index::Found],
        uid: &str,
        now_ms: u64,
    ) -> Vec<StoredHit> {
        let mut hits = Vec::new();
        for f in found {
            let Some(s) = stored
                .iter()
                .find(|s| s.group == f.group && s.thread_id == f.thread)
            else {
                continue;
            };
            let Some(m) = s
                .messages
                .iter()
                .find(|m| m.key() == f.key && !m.vanished(&[], now_ms))
            else {
                continue;
            };
            let kind = if s.group {
                ThreadKind::Group
            } else {
                ThreadKind::User
            };
            let g = zalo_client::sync2::to_group_msg(&s.to_synced(), m, uid);
            hits.push(StoredHit {
                conv: map::conv_id(kind, &s.thread_id),
                message: map::incoming(&g, uid),
            });
        }
        hits
    }

    /// Random conversations and hits (fixed seed): repeated keys and conversations, messages
    /// without an id, expired ones, hits for what is not there, NFD text.
    #[test]
    fn hits_are_the_ones_the_old_loop_gave() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = move |n: u64| {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            (state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) % n
        };
        let mut total = 0;
        for _ in 0..3_000 {
            let stored: Vec<StoredConversation> = (0..below(6))
                .map(|_| {
                    let mut c = stored(&below(5).to_string(), &[]);
                    c.group = below(2) == 0;
                    c.messages = (0..below(12))
                        .map(|_| {
                            let ts = 1 + below(20);
                            SyncedMessage {
                                msg_id: below(10).to_string(),
                                cli_msg_id: below(10).to_string(),
                                uid_from: (below(3) != 0).then(|| below(4).to_string()),
                                sender_gid: String::new(),
                                ts,
                                msg_type: 1,
                                status: 3,
                                content: ["báo cáo", "ba\u{301}o ca\u{301}o", "Đà"]
                                    [usize::try_from(below(3)).unwrap()]
                                .into(),
                                meta: (below(4) == 0).then(|| serde_json::json!({"ttl": 5})),
                            }
                        })
                        .collect();
                    c
                })
                .collect();
            let found: Vec<search_index::Found> = (0..below(15))
                .map(|_| search_index::Found {
                    group: below(2) == 0,
                    thread: below(6).to_string(),
                    key: if below(3) == 0 {
                        format!("c{}", below(10))
                    } else {
                        below(10).to_string()
                    },
                    ts: below(20),
                })
                .collect();
            let now = below(30);
            let new = hits_of(&stored, &found, "me", now);
            assert_eq!(new, old_hits_of(&stored, &found, "me", now));
            total += new.len();
        }
        assert!(total > 500, "{total} hits");
    }
}

#[cfg(test)]
mod removed_hit_tests {
    use super::*;
    use zalor_model::{HistoryOp, IncomingMessage, MessageBody, Reactions, Timestamp, UserId};

    #[test]
    fn a_hit_of_the_synced_copy_that_was_recalled_or_deleted_here_is_not_shown() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(dir.path(), "me").unwrap();
        let message = |id: &str, ts: i64| IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: UserId::new("7"),
            ts: Timestamp(ts),
            body: MessageBody::Text("planted words".into()),
            reactions: Reactions::default(),
        };
        let [recalled, chat] = [ConvId::new("u:7"), ConvId::new("u:8")];
        let put = |conv: &ConvId, m: IncomingMessage| HistoryOp::Put {
            conv: conv.clone(),
            message: Box::new(m),
            ttl: 0,
            plain: false,
        };
        history
            .apply(&[
                put(&recalled, message("1", 10)),
                HistoryOp::Recall {
                    conv: recalled.clone(),
                    msg: MsgId::new("1"),
                },
                HistoryOp::DropChat {
                    conv: chat.clone(),
                    up_to: Timestamp(50),
                },
            ])
            .unwrap();
        let synced =
            [(&recalled, "1", 10), (&chat, "2", 40), (&chat, "3", 60)].map(|(conv, id, ts)| {
                StoredHit {
                    conv: conv.clone(),
                    message: message(id, ts),
                }
            });
        let hits = with_local_hits(
            Some(dir.path()),
            "me",
            synced.to_vec(),
            &Query::new("planted").unwrap(),
            &mut Vec::new(),
        );
        let ids: Vec<&str> = hits.iter().map(|h| h.message.server_id.as_str()).collect();
        assert_eq!(ids, ["3"]);
    }
}
