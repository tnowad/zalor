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
use zalo_client::sync2::HistoryStore;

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
    search::Query,
};
use zalor_ui::i18n::t;

use std::path::Path;
use std::sync::atomic::Ordering;

use zalor_model::list_actions::SearchScope;
use zalor_model::search_filter::Filter;

use super::synced_search;
use super::{Live, map, row_sync};
use crate::cache::history::{History, Searched, Wanted};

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
    // Numbered here, in the order asked: the tasks may start in another.
    let search = matches!(c, ListCommand::SearchStored { .. })
        .then(|| live.global_searches.fetch_add(1, Ordering::Relaxed) + 1)
        .unwrap_or_default();
    tokio::spawn(run(live.clone(), c, search))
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

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, c: ListCommand, search: u64) {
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
        ListCommand::SearchStored { query, filter } => {
            search_stored(&live, query, filter, search).await;
        }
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

/// How long a search of everything waits for the user to type on before it reads the disk.
const SEARCH_PAUSE: std::time::Duration = std::time::Duration::from_millis(80);
/// How long after sign-in the missing search signatures are made.
const INDEX_DELAY: std::time::Duration = std::time::Duration::from_secs(45);

/// Makes, in the background and a little at a time, the search signatures that are missing, so
/// that the first search does not have to.
pub(in crate::real) fn index_later<T: Transport + 'static>(live: &Arc<Live<T>>) {
    let Some(root) = live.sync_root.clone() else {
        return;
    };
    let weak = Arc::downgrade(live);
    tokio::spawn(async move {
        tokio::time::sleep(INDEX_DELAY).await;
        // Signed out meanwhile: nothing to do.
        let Some(uid) = weak.upgrade().map(|live| live.uid.clone()) else {
            return;
        };
        let sealed = tokio::task::spawn_blocking(move || build_index(&root, &uid)).await;
        if sealed.unwrap_or(false)
            && let Some(live) = weak.upgrade()
        {
            live.emit(ClientEvent::AtRest(zalor_model::AtRest::Encrypted));
        }
    });
}

/// Also seals what is still plain: whether all of the histories are sealed now.
fn build_index(root: &Path, uid: &str) -> bool {
    crate::real::scrub::at_start(root, uid);
    let (Some(history), Some(folder)) = (
        History::open(root, uid),
        crate::cache::history::path_for(root, uid),
    ) else {
        return false;
    };
    let files = crate::cache::files(root);
    if files.signed_out(&folder) {
        return false;
    }
    drop(files);
    // The synced copy, a conversation at a time and not between a sync's read and its write.
    let sealed = HistoryStore::open(HistoryStore::dir_in(root, uid)).encrypt_all(|| {
        let held = crate::real::scrub::synced();
        if crate::cache::path_for(root, uid)
            .is_none_or(|folder| crate::cache::files(root).signed_out(&folder))
        {
            return Err(std::io::Error::other("signed out"));
        }
        Ok(held)
    });
    if let Err(e) = &sealed {
        log::warn!("cannot encrypt the synced history yet: {e}");
    }
    let files = crate::cache::files(root);
    let (made, _) = files.with_pauses(|pause| {
        history.encrypt_all(pause)?;
        let all = sealed.is_ok() && zalo_client::at_rest::key(root, uid).is_some();
        let made = history.build_index(pause)?;
        Ok::<_, std::io::Error>((all, made + synced_search::build(root, uid, pause)?))
    });
    match made {
        Ok((all, made)) => {
            log::debug!("search: {made} files indexed");
            all
        }
        Err(e) => {
            log::warn!("cannot index the message history: {}", e.kind());
            false
        }
    }
}

/// What a search of this device found, with the ids of the hits marked "Not encrypted".
struct OnDisk {
    hits: Vec<StoredHit>,
    unencrypted: Vec<MsgId>,
    scope: SearchScope,
}

/// Messages on this device that match `query` and `filter`, newest first: the history and the
/// copy a phone sync stored, read only where their signatures allow a match
/// ([`crate::cache::history`], [`super::synced_search`]).
async fn search_stored<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    query: String,
    filter: Filter,
    asked: u64,
) {
    let Some(q) = Query::new(&query).or_else(|| filter.is_active().then(Query::everything)) else {
        return;
    };
    tokio::time::sleep(SEARCH_PAUSE).await;
    if live.global_searches.load(Ordering::Relaxed) != asked {
        return;
    }
    let (at, uid, root) = (live.clone(), live.uid.clone(), live.sync_root.clone());
    let found = super::blocking(move || {
        let superseded = || at.global_searches.load(Ordering::Relaxed) != asked;
        Ok(root.and_then(|root| search_disk(&root, &uid, &q, &filter, &superseded)))
    })
    .await;
    // A newer search, or a sign-out: that one answers, or nobody does.
    let Ok(Some(found)) = found else {
        return;
    };
    if !found.unencrypted.is_empty() {
        live.emit(ClientEvent::Unencrypted {
            msgs: found.unencrypted,
        });
    }
    live.emit(ClientEvent::List(ListEvent::StoredHits {
        query,
        hits: found.hits,
        scope: found.scope,
    }));
}

/// `None` when the search was given up or the account's files are going.
fn search_disk(
    root: &Path,
    uid: &str,
    query: &Query,
    filter: &Filter,
    superseded: &dyn Fn() -> bool,
) -> Option<OnDisk> {
    crate::real::scrub::at_start(root, uid);
    let history = History::open(root, uid)?;
    let folder = crate::cache::history::path_for(root, uid)?;
    let wanted = Wanted {
        query,
        filter,
        limit: STORED_LIMIT * filter.pages(),
        now: map::now().millis(),
        phrase: None,
        all: false,
    };
    let files = crate::cache::files(root);
    if files.signed_out(&folder) {
        return None;
    }
    let (found, removed) = files.with_pauses(|pause| {
        let mut pause = || {
            if superseded() {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            pause()
        };
        let synced = synced_search::search(root, uid, &wanted, &mut pause)?;
        let local = history.search(&wanted, &mut pause)?;
        merge(&history, &wanted, synced, local)
    });
    if removed {
        return None;
    }
    found
        .inspect_err(|e| {
            if e.kind() != std::io::ErrorKind::Interrupted {
                log::warn!("cannot search the message history: {}", e.kind());
            }
        })
        .ok()
}

/// Joins what the synced copy and the history found: a synced hit that was removed here since
/// is dropped, and of one that both hold the history's copy is shown (it has the changes).
fn merge(
    history: &History,
    wanted: &Wanted,
    mut synced: Searched,
    local: Searched,
) -> std::io::Result<OnDisk> {
    let mut removed: HashMap<ConvId, (HashSet<MsgId>, i64)> = HashMap::new();
    let here: HashSet<(&ConvId, &MsgId)> = local
        .hits
        .iter()
        .map(|m| (&m.conv, &m.message.server_id))
        .collect();
    let mut kept = Vec::new();
    for hit in synced.hits.drain(..) {
        if !removed.contains_key(&hit.conv) {
            // In doubt the hit is not shown.
            let gone = history.removed(&hit.conv)?;
            removed.insert(hit.conv.clone(), gone);
        }
        let (gone, before) = &removed[&hit.conv];
        if hit.message.ts.millis() > *before
            && !gone.contains(&hit.message.server_id)
            && !here.contains(&(&hit.conv, &hit.message.server_id))
        {
            kept.push(hit);
        }
    }
    let mut hits = local.hits;
    hits.extend(kept);
    let cut = crate::cache::history::index::keep_best(&mut hits, wanted.limit);
    let unencrypted = hits
        .iter()
        .filter(|m| m.plain)
        .map(|m| m.message.server_id.clone())
        .collect();
    Ok(OnDisk {
        hits: hits
            .into_iter()
            .map(|m| StoredHit {
                conv: m.conv,
                expires: m.expires,
                message: m.message,
            })
            .collect(),
        unencrypted,
        scope: SearchScope {
            oldest: [local.oldest, synced.oldest]
                .into_iter()
                .flatten()
                .min()
                .map(Timestamp),
            chats: local.chats.max(synced.chats),
            more: cut || local.more || synced.more,
        },
    })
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
        let found = |conv: &ConvId, id: &str, ts: i64| crate::cache::history::Match {
            conv: conv.clone(),
            message: message(id, ts),
            plain: false,
            expires: 0,
            score: 40,
        };
        let synced = Searched {
            hits: [(&recalled, "1", 10), (&chat, "2", 40), (&chat, "3", 60)]
                .map(|(conv, id, ts)| found(conv, id, ts))
                .into(),
            ..Searched::default()
        };
        let query = Query::new("planted").unwrap();
        let wanted = Wanted {
            query: &query,
            filter: &Filter::default(),
            limit: 10,
            now: 0,
            phrase: None,
            all: false,
        };
        let merged = merge(&history, &wanted, synced, Searched::default()).unwrap();
        let ids: Vec<&str> = merged
            .hits
            .iter()
            .map(|h| h.message.server_id.as_str())
            .collect();
        assert_eq!(ids, ["3"]);
    }
}
