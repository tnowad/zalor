//! `RealBackend`: the [`Backend`] on zalo-client (HTTP) and zalo-realtime (websocket).
//!
//! Lifecycle:
//! - start-up: a stored session signs in right away (`me-v2` for the account, then the
//!   realtime connection); without one the QR login runs, and its session is saved before the
//!   account is signed in.
//! - signed in: commands turn into the verified calls of `docs/re/web-api-catalog.md`, realtime
//!   events into model events. The mapping is listed in [`map`] and in the table below.
//! - `Logout` forgets the session locally; the server session is not revoked.
//!
//! | Command | Zalo call |
//! |---|---|
//! | `StartQrLogin` | `getServerInfo` → `reqqr` → scan/confirm polls → `getLoginInfo` (ignored while signed in) |
//! | `LoadConversations` | `getlg/v4` + `getmg-v2` + `get-last-msgs` + `getfriends` + `pinconvers/list` + `hiddenconvers/get-all` + `archivedchat/list` + `conv/getUnreadMark` (+ `getminiprofiles` for non-friends), with the synced store (as `zalor chats`) |
//! | `LoadHistory` (group) | `getrecentv2`; an empty newest page falls back to the synced copy, else `HistoryUnavailable` with the reason |
//! | `LoadHistory` (1-1) | the copy synced from the phone (local store), else `HistoryUnavailable` |
//! | `SyncFromPhone` | Sync V2 (`zalo_client::sync2`): ws 590/591/592 + 601 controls, batch downloads, `gid/decrypt`; saved to the local store, then `ConversationsDiscovered` + `HistoryLoaded` |
//! | `CancelSync` | ends the running sync (cmd 591 reason 0) |
//! | `SendText` (group) | `group/sendmsg` with `clientId` = `local_id`; ack → `SendAcked`, cmd 521 echo reconciles |
//! | `SendText` (1-1) | `message/sms` (`SendText`, request matched against PC; docs/re/api-verification.md); to an end-to-end encrypted peer `/api/e2ee/pc/message/sms` ([`e2ee`], docs/re/e2ee.md) |
//! | `MarkRead` (group) | `group/deliveredv2` with `seen` 1 for the message (when known) + `subtab/seen` |
//! | `MarkRead` (1-1) | `message/seenv2` (`SeenV2`, unverified); arriving 1-1 messages are acked with `message/deliveredv2` (`UserDelivered`, `seen` 0) |
//! | `React` / `LoadPins` / `Pin` / `Unpin` | the unverified reaction and pin-board calls ([`social`]) |
//! | `Link` (`Load` / `Send`) | `message/parselink`, `message/link` / `group/sendlink` (unverified), see [`link`] |
//! | `SendRich` / `SendSticker` / `LoadGroupMembers` / sticker and quick-message loads | see [`composer`] (unverified calls) |
//! | `Logout` | local only: session, queue cursors, sync identity key and synced history removed |
//! | `Attach` | photos, files, contact and bank cards: see [`attach`] |
//! | `StartCall` / `AnswerCall` / `DeclineCall` / `HangUpCall` / `SetCallMuted` / `SetCallCamera` | the call task ([`call`]): `/api/voicecall/*` on the `voice_call` domain, relay UDP, audio and video |
//! | `GroupTools` | polls, reminders and notes ([`group_tools`]) |
//! | `GroupAdmin` | roles, settings, join link and requests, leave and disband ([`group_admin`]) |
//!
//! Realtime controls with `act_type` `"voip"` go to the call task as well.
//! Every group message that arrives over the websocket (own echoes included) is acknowledged
//! with `group/deliveredv2` (`seen` 0) about 250 ms later, batched per group, as Zalo Web does.

mod account_security;
mod actions;
mod attach;
mod auto_reply;
mod autodl;
mod avatar_renew;
mod call;
mod catalog;
mod chat_list;
mod cloud_segments;
mod composer;
mod connection;
mod contacts;
mod conv_notices;
pub mod download_index;
mod draft_store;
mod e2ee;
mod emoji;
pub mod file_prefs;
mod files;
mod gif;
mod group_admin;
mod group_avatars;
mod group_cache;
mod group_cards;
mod group_create;
mod group_invite;
mod group_tools;
mod known;
mod link;
mod list_store;
mod maintenance;
mod map;
mod media_cache;
mod my_profile;
mod password_login;
mod photo;
mod phrases;
mod platform;
mod presence;
mod privacy;
mod quick_manage;
mod recent_store;
mod remote_delete;
mod resp_cache;
mod row_sync;
mod search_index;
mod social;
mod sticker_store;
#[cfg(test)]
mod tests;
mod todo;
mod todo_store;
mod translate;
mod vanish;
mod versions_live;
mod versions_store;
mod voice_text;

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use zalor_ui::i18n::{t, tf};

use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender, WeakUnboundedSender};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use zalo_client::api::pins::pin_event;
use zalo_client::api::unverified::SendText;
use zalo_client::api::{GetMe, GroupDelivered, GroupMsg, SendGroupText, SubtabSeen};
use zalo_client::compose::{
    ListContext, Names, fetch_chat_list_cached, fetch_group_history, fetch_names, is_self,
};
use zalo_client::imei::DeviceId;
use zalo_client::login::qr::{LoginResult, QrEvent, QrLogin, QrOutcome};
use zalo_client::realtime::config_from_session;
use zalo_client::sync2::{
    self, HistoryStore, IDENTITY_FILE, LiveSyncIo, StoredConversation, SyncEvent, SyncIdentity,
    SyncOptions, SyncResult, SyncRun, merge_synced_rows, to_group_msg,
};
use zalo_client::{
    ApiClient, CookieJar, HostMap, LoginCodecs, ParamCodec, Session, SessionCodec,
    SignedPlainCodec, Transport,
};
use zalo_realtime::{RealtimeEvent, RealtimeHandle, Sync2Control, ThreadKind};
use zalor_model::{
    ClientEvent, Command, ConnectionState, ConvId, Conversation, ConversationKind, LocalId, MsgId,
    Preview, Profile, SyncPhase, SyncStatus, Timestamp, UserId,
};
use zalor_ui::EventSink;

use crate::backend::Backend;

#[cfg(target_os = "android")]
pub use platform::set_file_opener;
pub use platform::{Platform, SystemPlatform};

/// Most messages `getrecentv2` is asked for (the web uses 50).
const MAX_HISTORY: u32 = 50;
/// Group messages kept for read receipts (`deliveredv2` needs the whole item).
const RECENT_MESSAGES: usize = 500;
/// How long receipts for arriving group messages are collected before they are sent.
const RECEIPT_DELAY: Duration = Duration::from_millis(250);
/// Days of history "Sync messages from phone" asks for.
const SYNC_DAYS: u32 = 30;

const LOGGED_OUT: &str = "Signed out on this computer. The session was not revoked on Zalo's \
     servers (server logout is not implemented).";

pub struct RealBackend<P> {
    platform: Arc<P>,
    video: zalor_model::VideoFeed,
}

impl<P: Platform> RealBackend<P> {
    pub fn new(platform: P) -> Self {
        Self {
            platform: Arc::new(platform),
            video: zalor_model::VideoFeed::new(),
        }
    }

    /// Where the pictures of video calls go (the UI's feed).
    #[must_use]
    pub fn with_video(mut self, feed: zalor_model::VideoFeed) -> Self {
        self.video = feed;
        self
    }
}

impl<P: Platform> Backend for RealBackend<P> {
    async fn run(self, commands: UnboundedReceiver<Command>, events: EventSink) {
        let mut runner = Runner::new(self.platform, events);
        runner.video = self.video;
        runner.run(commands).await;
    }
}

fn emit_to(events: &EventSink, event: ClientEvent) {
    // The ttl of arriving messages goes first, so the model knows it when the message lands.
    if let Some(ttls) = vanish::announce(&event) {
        events.send(ttls);
    }
    if !events.send(event) {
        log::debug!("the model is gone; dropping a client event");
    }
}

/// Runs blocking storage work off the runtime.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> zalo_client::Result<T> + Send + 'static,
) -> Result<T, String> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(e.to_string()),
        Err(e) => Err(format!("storage task failed: {e}")),
    }
}

/// The signed-in account, shared with the tasks that run its calls.
struct Live<T> {
    uid: String,
    /// The device id the session was made on (to check `transfer_msg` controls).
    imei: String,
    /// What the phone shows for this computer during a sync (Zalo PC sends the host name).
    device_name: String,
    /// See [`Platform::sync_root`]; `None` when there is no data directory.
    sync_root: Option<PathBuf>,
    /// The session's "My Documents" account, if the session knows it.
    send2me_id: Option<String>,
    /// `settings.features.task_setting` of this sign-in ([`Session::task_setting`]).
    task_setting: Mutex<Option<serde_json::Value>>,
    api: ApiClient<T>,
    codec: SessionCodec,
    events: EventSink,
    names: Mutex<Names>,
    /// What the chat-list load may skip ([`zalo_client::list_cache`]), kept in [`list_store`].
    list_cache: Mutex<zalo_client::list_cache::ListCache>,
    /// Versioned labels, quick messages, mutes, nicknames and profile stamps ([`versions_store`]).
    versions: Mutex<zalo_client::versions::VersionCache>,
    /// Orders the settings cache's background writes and stops them at sign-out.
    versions_writer: list_store::Writer,
    /// The composer drafts ([`draft_store`]).
    drafts: draft_store::Store,
    /// The server list versions of this sign-in (`extra_ver`), unknown when stale.
    server_versions: zalo_client::versions::ServerVersions,
    /// Orders the cache's background writes and stops them at sign-out.
    list_writer: list_store::Writer,
    /// The daily group version check ([`group_cache`]).
    group_timer: group_cache::Timer,
    recent: Mutex<VecDeque<GroupMsg>>,
    voice_text: voice_text::Requests,
    receipts: UnboundedSender<(ThreadKind, GroupMsg)>,
    /// Per 1-1 peer: the newest message id a read receipt already covered.
    seen_sent: Mutex<std::collections::HashMap<String, u64>>,
    /// Messages handed to the model, for reactions and pins ([`known`]).
    known: Mutex<known::KnownMessages>,
    /// Pin boards and seen reactions ([`social`]).
    social: Mutex<social::Social>,
    /// One group `board/pin/list` at a time ([`social::group_pinned_topics`]).
    pin_fetch: tokio::sync::Mutex<()>,
    /// Downloads in progress, so that one URL is not fetched twice ([`files`], [`autodl`]).
    in_flight: files::InFlight,
    /// Closed when this sign-in ends, so its tasks write nothing of the account afterwards.
    fence: files::Fence,
    /// Photo and file uploads in flight ([`attach`]).
    attachments: attach::Attachments,
    /// Reminders watched for the local "due" notice.
    tools: group_tools::Tools,
    /// End-to-end encrypted chats ([`e2ee`]).
    e2ee: e2ee::E2ee,
    /// The call task, for the group call lines ([`group_cards`]).
    call_task: group_cards::CallTask,
    /// People found by phone number ([`group_invite`]): invitations say so.
    phone_found: Mutex<std::collections::HashSet<String>>,
    /// The disappearing-message time of each conversation ([`vanish`]).
    vanish: vanish::Ttls,
}

impl<T: Transport + 'static> Live<T> {
    fn emit(&self, event: ClientEvent) {
        self.fence.send(|| emit_to(&self.events, event));
    }

    fn list_cache(&self) -> MutexGuard<'_, zalo_client::list_cache::ListCache> {
        self.list_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes the list cache in the background.
    fn save_list_cache(&self) {
        let Some(root) = self.sync_root.clone() else {
            return;
        };
        let (ticket, cache) = {
            let cache = self.list_cache();
            (self.list_writer.ticket(), cache.clone())
        };
        let (uid, writer) = (self.uid.clone(), self.list_writer.clone());
        drop(tokio::task::spawn_blocking(move || {
            writer.save(&root, &uid, &cache, ticket);
        }));
    }

    fn history_store(&self) -> Option<HistoryStore> {
        self.sync_root
            .as_ref()
            .map(|root| HistoryStore::open(HistoryStore::dir_in(root, &self.uid)))
    }

    /// Every synced conversation (none when there is no store or it cannot be read).
    async fn stored_conversations(&self) -> Vec<StoredConversation> {
        let Some(store) = self.history_store() else {
            return Vec::new();
        };
        blocking(move || store.list()).await.unwrap_or_else(|e| {
            log::warn!("cannot read the synced history: {e}");
            Vec::new()
        })
    }

    /// The synced copy of one conversation, as history messages, oldest first.
    async fn stored_history(&self, group: bool, id: &str) -> Vec<zalor_model::IncomingMessage> {
        let Some(store) = self.history_store() else {
            return Vec::new();
        };
        let id_owned = id.to_owned();
        match blocking(move || store.load(group, &id_owned)).await {
            Ok(Some(stored)) => {
                let conv = stored.to_synced();
                let thread = if group {
                    ThreadKind::Group
                } else {
                    ThreadKind::User
                };
                let conv_id = map::conv_id(thread, id);
                let msgs: Vec<GroupMsg> = stored
                    .messages
                    .iter()
                    .map(|m| to_group_msg(&conv, m, &self.uid))
                    .collect();
                self.know(&conv_id, &msgs);
                msgs.iter().map(|g| map::incoming(g, &self.uid)).collect()
            }
            Ok(None) => Vec::new(),
            Err(e) => {
                log::warn!("cannot read the synced history of a conversation: {e}");
                Vec::new()
            }
        }
    }

    fn sync_progress(&self, phase: SyncPhase, text: impl Into<String>) {
        self.emit(ClientEvent::SyncProgress(SyncStatus {
            phase,
            text: text.into(),
        }));
    }

    fn names(&self) -> MutexGuard<'_, Names> {
        self.names.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn known(&self) -> MutexGuard<'_, known::KnownMessages> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn social(&self) -> MutexGuard<'_, social::Social> {
        self.social.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remembers messages of `conv` for reactions and pins.
    fn know<'a>(&self, conv: &ConvId, msgs: impl IntoIterator<Item = &'a GroupMsg>) {
        let mut known = self.known();
        for m in msgs {
            known.insert(conv, m);
        }
    }

    fn remember<'a>(&self, msgs: impl IntoIterator<Item = &'a GroupMsg>) {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        for m in msgs {
            recent.push_back(m.clone());
            if recent.len() > RECENT_MESSAGES {
                recent.pop_front();
            }
        }
    }

    fn find_recent(&self, group: &str, msg: &str) -> Option<GroupMsg> {
        self.recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .rev()
            .find(|m| m.id_to.as_str() == group && m.msg_id.as_str() == msg)
            .cloned()
    }

    /// The remembered 1-1 messages from `peer` up to `up_to` that no read receipt covered yet,
    /// oldest first. Marks them as covered.
    fn unacked_from(&self, peer: &str, up_to: &str) -> Vec<GroupMsg> {
        let limit = up_to.parse::<u64>().unwrap_or(u64::MAX);
        let mut sent = self
            .seen_sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let done = sent.get(peer).copied().unwrap_or(0);
        let mut msgs: Vec<GroupMsg> = self
            .recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|m| m.uid_from.as_str() == peer)
            .filter(|m| {
                m.msg_id
                    .as_str()
                    .parse::<u64>()
                    .is_ok_and(|id| id > done && id <= limit)
            })
            .cloned()
            .collect();
        msgs.sort_by_key(|m| m.msg_id.as_str().parse::<u64>().unwrap_or(0));
        if let Some(newest) = msgs.last().and_then(|m| m.msg_id.as_str().parse().ok()) {
            sent.insert(peer.to_owned(), newest);
        }
        msgs
    }

    /// Records the senders' `dName`s and emits the new ones as profiles.
    fn learn_senders<'a>(&self, msgs: impl IntoIterator<Item = &'a GroupMsg>) {
        let mut new = Vec::new();
        {
            let mut names = self.names();
            for m in msgs {
                let uid = m.uid_from.as_str();
                if !is_self(uid, &self.uid) && names.insert_user(uid, &m.d_name) {
                    new.push(Profile {
                        user_id: UserId::new(uid),
                        display_name: m.d_name.clone(),
                        avatar_url: None,
                    });
                }
            }
        }
        if !new.is_empty() {
            self.emit(ClientEvent::ProfilesLoaded(new));
        }
    }

    /// A group control event (member joined, group renamed, ...) as a system line in the
    /// group's log. Its id is local (`ev:...`); the model never sends it to the server.
    fn group_event(self: &Arc<Self>, c: &zalo_realtime::ControlEvent) {
        let Some(group) = zalo_client::content::group_event_group(&c.data) else {
            return;
        };
        self.learn_event_names(&c.data);
        let Some(text) = text_now_for(self, c) else {
            log::debug!("group event {} not shown", c.act);
            return;
        };
        let unknown = {
            let names = self.names();
            zalo_client::content::group_event_unknown_users(&c.data, &self.uid, |uid| {
                names.user(uid).map(str::to_owned)
            })
        };
        let ts = c.ts.map_or_else(map::now, Timestamp);
        let id = c
            .action_id
            .clone()
            .unwrap_or_else(|| format!("{}-{}", ts.millis(), c.act));
        let sender = zalo_client::content::group_event_actor(&c.data);
        let conv = map::conv_id(ThreadKind::Group, &group);
        let server_id = MsgId::new(format!("ev:{id}"));
        self.emit(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: zalor_model::IncomingMessage {
                server_id: server_id.clone(),
                local_id: None,
                sender: UserId::new(if sender.is_empty() { &group } else { &sender }),
                ts,
                body: zalor_model::MessageBody::Notice(text.clone()),
                reactions: zalor_model::Reactions::default(),
            },
        });
        if unknown.is_empty() {
            return;
        }
        // Names nobody has yet: ask for them, then rewrite the line.
        let (live, c) = (self.clone(), c.clone());
        tokio::spawn(async move {
            let (users, _) = live
                .names()
                .take_missing(unknown.iter().map(String::as_str), []);
            look_up_users(&live, &users).await;
            if let Some(now) = text_now_for(&live, &c)
                && now != text
            {
                live.emit(ClientEvent::NoticeUpdated {
                    conv,
                    msg: server_id,
                    text: now,
                });
            }
        });
    }

    /// Records the names a group event carries (`updateMembers[].dName`) and emits the new
    /// ones as profiles.
    fn learn_event_names(&self, data: &serde_json::Value) {
        let mut new = Vec::new();
        {
            let mut names = self.names();
            for m in data
                .get("updateMembers")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
            {
                let id = m
                    .get("id")
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned));
                let name = m
                    .get("dName")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                if let Some(id) = id
                    && !is_self(&id, &self.uid)
                    && names.insert_user(&id, name)
                {
                    new.push(Profile {
                        user_id: UserId::new(id),
                        display_name: name.to_owned(),
                        avatar_url: None,
                    });
                }
            }
        }
        if !new.is_empty() {
            self.emit(ClientEvent::ProfilesLoaded(new));
        }
    }

    /// [`map::incoming`] with the names this client knows for system lines.
    fn to_incoming(&self, g: &GroupMsg) -> zalor_model::IncomingMessage {
        let names = self.names();
        map::incoming_named(g, &self.uid, &|uid| names.user(uid).map(str::to_owned))
    }

    /// Looks up the users the system lines among `msgs` mention without a name, then rewrites
    /// the lines (a `NoticeUpdated` each) that now read differently.
    fn resolve_notices(self: &Arc<Self>, conv: &ConvId, msgs: &[GroupMsg]) {
        let pending: Vec<(GroupMsg, zalor_model::IncomingMessage, Vec<String>)> = msgs
            .iter()
            .filter_map(|g| {
                let unnamed = zalo_client::content::notice_unnamed_users(g);
                let names = self.names();
                let unknown: Vec<String> = unnamed
                    .into_iter()
                    .filter(|u| names.user(u).is_none())
                    .collect();
                drop(names);
                (!unknown.is_empty()).then(|| (g.clone(), self.to_incoming(g), unknown))
            })
            .collect();
        if pending.is_empty() {
            return;
        }
        let (live, conv) = (self.clone(), conv.clone());
        tokio::spawn(async move {
            let all: Vec<&str> = pending
                .iter()
                .flat_map(|(_, _, u)| u.iter().map(String::as_str))
                .collect();
            let (users, _) = live.names().take_missing(all, []);
            look_up_users(&live, &users).await;
            for (g, before, _) in pending {
                let now = live.to_incoming(&g);
                if now.body != before.body
                    && let zalor_model::MessageBody::Notice(text) = now.body
                {
                    live.emit(ClientEvent::NoticeUpdated {
                        conv: conv.clone(),
                        msg: before.server_id,
                        text,
                    });
                }
            }
        });
    }

    /// Tells the call task about the group calls the lines of group `group_id` announce.
    fn group_call_cards(&self, group_id: &str, msgs: &[GroupMsg]) {
        let Some(tx) = self.call_task.get().and_then(WeakUnboundedSender::upgrade) else {
            return;
        };
        for input in group_cards::inputs(&self.uid, group_id, msgs, map::now().millis()) {
            let _ = tx.send(call::CallInput::Group(input));
        }
    }

    /// A realtime message: model event, sender name, delivery receipt.
    fn message(self: &Arc<Self>, thread: ThreadKind, thread_id: &str, g: GroupMsg) {
        let conv = map::conv_id(thread, thread_id);
        log::debug!(
            "realtime message {} ({}, from self: {}) -> conversation {conv}",
            g.msg_id,
            g.msg_type,
            is_self(g.uid_from.as_str(), &self.uid)
        );
        self.learn_senders([&g]);
        self.know(&conv, [&g]);
        if thread == ThreadKind::Group {
            self.group_call_cards(thread_id, std::slice::from_ref(&g));
        }
        let uid = g.uid_from.to_string();
        if !is_self(&uid, &self.uid) && self.names().user(&uid).is_none() {
            tokio::spawn(resolve_users(self.clone(), vec![uid]));
        }
        let message = self.to_incoming(&g);
        if !is_self(g.uid_from.as_str(), &self.uid) {
            autodl::consider(self, thread, thread_id, &message.body);
        }
        self.emit(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message,
        });
        self.resolve_notices(&conv, std::slice::from_ref(&g));
        if thread == ThreadKind::Group || !is_self(g.uid_from.as_str(), &self.uid) {
            self.remember([&g]);
            let _ = self.receipts.send((thread, g));
        }
    }
}

fn text_now_for<T: Transport + 'static>(
    live: &Live<T>,
    c: &zalo_realtime::ControlEvent,
) -> Option<String> {
    let names = live.names();
    zalo_client::content::group_event_text_with(
        &c.act,
        &c.data,
        &live.uid,
        |uid| names.user(uid).map(str::to_owned),
        &tf,
    )
}

/// Looks up user names the cache does not have and emits them as profiles.
async fn resolve_users<T: Transport + 'static>(live: Arc<Live<T>>, uids: Vec<String>) {
    let (users, _) = live
        .names()
        .take_missing(uids.iter().map(String::as_str), []);
    look_up_users(&live, &users).await;
}

/// Fetches the mini profiles of `users` (already marked as asked), records their names and
/// account types, and emits the names as profiles.
async fn look_up_users<T: Transport + 'static>(live: &Arc<Live<T>>, users: &[String]) {
    if users.is_empty() {
        return;
    }
    match fetch_names(&live.api, &live.codec, users, &[]).await {
        Ok(found) => {
            live.names().insert_fetched(&found);
            {
                let now = u64::try_from(map::now().millis()).unwrap_or(0);
                let mut cache = live.list_cache();
                cache.prune(now);
                for (uid, name) in &found.users {
                    cache.store_mini(
                        uid,
                        zalo_client::list_cache::MiniEntry {
                            name: name.clone(),
                            official: found.official.contains(uid),
                            verified: found.verified.contains(uid),
                            fetched_ms: now,
                        },
                    );
                }
            }
            live.save_list_cache();
            let profiles: Vec<Profile> = found
                .users
                .into_iter()
                .map(|(uid, name)| Profile {
                    user_id: UserId::new(uid),
                    display_name: name,
                    avatar_url: None,
                })
                .collect();
            if !profiles.is_empty() {
                live.emit(ClientEvent::ProfilesLoaded(profiles));
            }
        }
        Err(e) => log::warn!("cannot look up names: {e}"),
    }
}

/// Sends `deliveredv2` for arriving group messages, batched per group after [`RECEIPT_DELAY`].
async fn receipts_loop<T: Transport + 'static>(
    live: Arc<Live<T>>,
    mut rx: UnboundedReceiver<(ThreadKind, GroupMsg)>,
) {
    while let Some(first) = rx.recv().await {
        let mut batch = vec![first];
        let deadline = tokio::time::sleep(RECEIPT_DELAY);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = &mut deadline => break,
                m = rx.recv() => match m {
                    Some(m) => batch.push(m),
                    None => break,
                },
            }
        }
        let mut by_group: BTreeMap<String, Vec<GroupMsg>> = BTreeMap::new();
        let mut direct = Vec::new();
        for (thread, m) in batch {
            if thread == ThreadKind::Group {
                by_group.entry(m.id_to.to_string()).or_default().push(m);
            } else {
                direct.push(m);
            }
        }
        let (encrypted, direct): (Vec<GroupMsg>, Vec<GroupMsg>) =
            direct.into_iter().partition(e2ee::is_e2ee_msg);
        presence::send_user_delivered(&live, &direct).await;
        e2ee::send_delivered(&live, &encrypted).await;
        for (grid, msgs) in by_group {
            let call = GroupDelivered::delivered(&grid, &msgs);
            if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
                log::warn!("delivery receipt for group {grid} failed: {e}");
            }
        }
    }
}

/// The chat list as the PC client builds it (`compose::ChatList::finish`): conversations with
/// activity (`get-last-msgs` and the synced store), "My Documents", pins, hidden chats, the
/// "Other" tab and strangers.
async fn load_conversations<T: Transport + 'static>(live: Arc<Live<T>>) {
    let now = u64::try_from(map::now().millis()).unwrap_or(0);
    let prior = live.list_cache().clone();
    let list = match fetch_chat_list_cached(&live.api, &live.codec, &prior, now).await {
        Ok((list, cache)) => {
            *live.list_cache() = cache;
            live.save_list_cache();
            list
        }
        Err(e) => {
            live.emit(ClientEvent::Error {
                message: format!("Could not load the chat list: {e}"),
            });
            return;
        }
    };
    {
        let mut names = live.names();
        names.learn_profiles(&list.friends);
        names.learn_groups(&list.groups);
    }
    live.emit(ClientEvent::ProfilesLoaded(
        list.friends.iter().map(map::profile).collect(),
    ));
    live.emit(ClientEvent::Contacts(
        zalor_model::ContactsEvent::BirthdaysLoaded(contacts::birthdays(&list.friends)),
    ));
    live.emit(ClientEvent::Contacts(
        zalor_model::ContactsEvent::BusinessFriends(contacts::business(&list.friends)),
    ));
    live.emit(ClientEvent::Contacts(
        zalor_model::ContactsEvent::OwnedGroups(contacts::owned_groups(&list.groups, &live.uid)),
    ));
    live.emit(ClientEvent::LastOnline {
        users: presence::friend_activity(&list.friends),
    });
    live.learn_senders(list.last.group_msgs.iter().chain(&list.last.msgs));
    live.remember(&list.last.group_msgs);
    let mut rows = list.rows(&live.uid);
    let stored = live.stored_conversations().await;
    merge_synced_rows(&mut rows, &stored, &live.uid, &live.names());
    // Non-friends: their names and whether they are official accounts (strangers are the
    // others). Group senders without a name: their names.
    let send2me = live.send2me_id.as_deref();
    let peers = list.non_friend_peers(&rows, send2me);
    let users = {
        let mut names = live.names();
        // Mini profiles read within the last day are not asked for again.
        {
            let cache = live.list_cache();
            for uid in &peers {
                if let Some(m) = cache.mini(uid, now) {
                    names.seed_profiled(uid, &m.name, m.official, m.verified);
                }
            }
        }
        let mut users = names.take_unprofiled(peers.iter().map(String::as_str));
        let senders = rows
            .iter()
            .filter(|r| r.group && !is_self(&r.from_uid, &live.uid))
            .map(|r| r.from_uid.as_str());
        users.extend(names.take_missing(senders, []).0);
        users
    };
    look_up_users(&live, &users).await;
    let rows = list.finish(
        rows,
        &ListContext {
            self_uid: &live.uid,
            send2me_id: send2me,
            names: &live.names(),
        },
    );
    log::info!(
        "chat list: {} conversation(s), {} pinned, {} in Other, {} stranger(s)",
        rows.len(),
        rows.iter().filter(|r| r.pin_ts.is_some()).count(),
        rows.iter().filter(|r| r.other_tab).count(),
        rows.iter().filter(|r| r.stranger).count()
    );
    live.emit(ClientEvent::ConversationsLoaded(
        rows.iter().map(map::conversation).collect(),
    ));
    chat_list::after_load(&live, &list.state.hidden, &list.hidden);
    group_avatars::spawn(&live, &list.groups);
    avatar_renew::spawn(&live);
    group_cache::start_timer(&live);
}

/// 1-1 history: the copy synced from the phone, or a notice that points at the sync.
async fn load_synced_history<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    uid: String,
    before: Option<MsgId>,
) {
    if before.is_some() {
        // The whole synced copy was loaded with the first page.
        live.emit(ClientEvent::HistoryLoaded {
            conv,
            messages: Vec::new(),
            has_older: false,
        });
        return;
    }
    let messages = live.stored_history(false, &uid).await;
    log::debug!("synced history for {conv}: {} message(s)", messages.len());
    if messages.is_empty() {
        live.emit(ClientEvent::HistoryUnavailable {
            conv,
            reason: map::ONE_TO_ONE_HISTORY.into(),
        });
    } else {
        live.emit(ClientEvent::HistoryLoaded {
            conv,
            messages,
            has_older: false,
        });
    }
}

async fn load_group_history<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    group: String,
    before: Option<MsgId>,
    limit: u32,
) {
    log::debug!("history request for {conv}: before {before:?}, limit {limit}");
    let page = fetch_group_history(
        &live.api,
        &live.codec,
        &group,
        before.as_ref().map(MsgId::as_str),
        limit.clamp(1, MAX_HISTORY),
    )
    .await;
    match page {
        Ok(page) => {
            log::debug!(
                "history for {conv}: {} message(s), hasMore {}, isFiltered {}",
                page.group_msgs.len(),
                page.has_more,
                page.is_filtered
            );
            if page.group_msgs.is_empty() && before.is_none() {
                // The server hides it; the copy synced from the phone may have it.
                let synced = live.stored_history(true, &group).await;
                if !synced.is_empty() {
                    log::debug!("history for {conv}: {} synced message(s)", synced.len());
                    live.emit(ClientEvent::HistoryLoaded {
                        conv,
                        messages: synced,
                        has_older: false,
                    });
                    return;
                }
                // Nothing to show and no cursor to page back from: say why instead of an empty
                // log that looks like a bug.
                let reason = if page.is_filtered != 0 {
                    map::GROUP_HISTORY_HIDDEN
                } else {
                    map::GROUP_HISTORY_EMPTY
                };
                live.emit(ClientEvent::HistoryUnavailable {
                    conv,
                    reason: reason.into(),
                });
                return;
            }
            live.learn_senders(&page.group_msgs);
            live.remember(&page.group_msgs);
            live.know(&conv, &page.group_msgs);
            if before.is_none() {
                live.group_call_cards(&group, &page.group_msgs);
            }
            live.emit(cloud_segments::page_event(
                &conv,
                before.as_ref(),
                &page.group_msgs,
                page.has_more != 0,
                map::now(),
            ));
            live.emit(ClientEvent::HistoryLoaded {
                conv: conv.clone(),
                messages: page
                    .group_msgs
                    .iter()
                    .map(|m| live.to_incoming(m))
                    .collect(),
                // An empty page has no oldest message to page back from.
                has_older: page.has_more != 0 && !page.group_msgs.is_empty(),
            });
            live.resolve_notices(&conv, &page.group_msgs);
        }
        Err(e) => {
            log::warn!("history for {conv} failed: {e}");
            live.emit(ClientEvent::HistoryUnavailable {
                conv,
                reason: format!("Could not load history: {e}"),
            });
        }
    }
}

async fn send_group_text<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    group: String,
    local_id: LocalId,
    text: String,
) {
    let call = SendGroupText {
        // The model's local ids are millisecond timestamps, the shape of Zalo's clientId.
        client_id: i64::try_from(local_id.0).unwrap_or(i64::MAX),
        ttl: live.ttl_of(ThreadKind::Group, &group),
        ..SendGroupText::new(group, text)
    };
    match live.api.call_api(&call, &live.codec).await {
        Ok(sent) if !sent.msg_id.is_empty() => live.emit(ClientEvent::SendAcked {
            conv,
            local_id,
            server_id: MsgId::new(sent.msg_id.as_str()),
            ts: map::now(),
        }),
        Ok(_) => live.emit(ClientEvent::SendFailed {
            conv,
            local_id,
            reason: "the server returned no message id".into(),
        }),
        Err(e) => live.emit(ClientEvent::SendFailed {
            conv,
            local_id,
            reason: e.to_string(),
        }),
    }
}

/// A 1-1 text: `message/sms` (`SendText`, docs/re/api-verification.md), answered like
/// [`send_group_text`]. A retry (`State::retry_send`) sends the same local id, so the server sees
/// the same `clientId`.
async fn send_user_text<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    peer: String,
    local_id: LocalId,
    text: String,
) {
    let call = SendText {
        client_id: i64::try_from(local_id.0).unwrap_or(i64::MAX),
        ttl: live.ttl_of(ThreadKind::User, &peer),
        ..SendText::new(peer.as_str(), text)
    };
    let event = match live.api.call_api(&call, &live.codec).await {
        Ok(sent) if !sent.msg_id.is_empty() => ClientEvent::SendAcked {
            conv,
            local_id,
            server_id: MsgId::new(sent.msg_id.as_str()),
            ts: map::now(),
        },
        Ok(_) => ClientEvent::SendFailed {
            conv,
            local_id,
            reason: "the server returned no message id".into(),
        },
        Err(e) => ClientEvent::SendFailed {
            reason: e2ee::on_plain_send_error(&live, &peer, &e),
            conv,
            local_id,
        },
    };
    live.emit(event);
}

/// Read receipt for a group, as the web sent it when a chat was read (catalogue §0, §4.5):
/// `deliveredv2` with `seen` 1 for the message, then `subtab/seen`. `seen` 1 and the meaning of
/// `subtab/seen` are not verified.
async fn mark_group_read<T: Transport + 'static>(live: Arc<Live<T>>, group: String, up_to: MsgId) {
    if let Some(m) = live.find_recent(&group, up_to.as_str()) {
        let mut call = GroupDelivered::delivered(&group, &[m]);
        call.msg_infos.seen = 1;
        if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
            log::warn!("read receipt for group {group} failed: {e}");
        }
    }
    if let Err(e) = live
        .api
        .call_api(&SubtabSeen::new(up_to.as_str()), &live.codec)
        .await
    {
        log::warn!("subtab/seen failed: {e}");
    }
}

/// The largest picture [`fetch_media`] passes on; avatars and thumbnails are far smaller.
const MAX_MEDIA_BYTES: usize = 16 * 1024 * 1024;

/// The on-disk file of the already downloaded picture at `url`, if it is in the picture cache
/// (avatars for desktop notifications). Never downloads.
pub fn cached_picture_path(url: &str) -> Option<std::path::PathBuf> {
    media_cache::MediaCache::global()?.existing_path(url)
}

/// The cached body for `key`, read off the async threads.
async fn read_cached(cache: &'static media_cache::MediaCache, key: &str) -> Option<Vec<u8>> {
    let key = key.to_owned();
    tokio::task::spawn_blocking(move || cache.get(&key))
        .await
        .ok()
        .flatten()
}

/// The body of `target`: from the disk cache, else downloaded (once for concurrent requests of
/// the same picture) and cached.
async fn fetch_body<T: Transport + 'static>(
    live: &Live<T>,
    cache: Option<&'static media_cache::MediaCache>,
    url: &str,
    target: &str,
) -> Result<Vec<u8>, String> {
    let Some(cache) = cache else {
        return download_guarded(live, url, target).await;
    };
    let key = url.to_owned();
    // A sticker file whose checksum does not match is downloaded again.
    let valid = |body: Vec<u8>| sticker_store::checks().verify(url, &body).then_some(body);
    if let Some(body) = read_cached(cache, &key).await.and_then(valid) {
        return Ok(body);
    }
    // Requests for the same picture wait for the first download and then read it from disk.
    let lock = cache.download_lock(&key);
    let _guard = lock.lock().await;
    if let Some(body) = read_cached(cache, &key).await.and_then(valid) {
        return Ok(body);
    }
    let mut body = download_guarded(live, url, target).await?;
    if body.is_empty() {
        // The original retries once on an empty buffer.
        body = download_guarded(live, url, target).await?;
    }
    let (stored, k) = (body.clone(), key);
    let _ = tokio::task::spawn_blocking(move || cache.put(&k, &stored)).await;
    Ok(body)
}

/// [`download_media`] under the original's download rules: a URL that answered 404 a moment ago
/// is not asked again ([`resp_cache`]), and a sticker file must match its checksum
/// ([`sticker_store::download_verified`]).
async fn download_guarded<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    target: &str,
) -> Result<Vec<u8>, String> {
    let negative = resp_cache::RespCache::global();
    let now = resp_cache::now_secs();
    if negative.is_some_and(|n| n.has(url, now)) {
        return Err(format!(
            "{HTTP_NOT_FOUND} (asked a moment ago, not asked again)"
        ));
    }
    let now_ms = u64::try_from(map::now().millis()).unwrap_or(0);
    let result =
        sticker_store::download_verified(url, now_ms, || download_media(live, url, target)).await;
    if let (Some(n), Err(e)) = (negative, &result)
        && e == HTTP_NOT_FOUND
    {
        n.add(url, now);
    }
    result
}

/// The error of [`download_media`] for a 404.
const HTTP_NOT_FOUND: &str = "HTTP 404";

/// Bodies known to be smaller than this arrive before a progress ring would show.
const MEDIA_PROGRESS_MIN: u64 = 32 * 1024;

/// GETs `target` with the session's cookies, telling the model how far `url`'s body has come
/// ([`ClientEvent::MediaProgress`]) when it is big enough to take a moment.
async fn download_media<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    target: &str,
) -> Result<Vec<u8>, String> {
    match url::Url::parse(target) {
        Ok(parsed) if matches!(parsed.scheme(), "https" | "http") => {
            let progress = files::reporter(live, MEDIA_PROGRESS_MIN, |done, total| {
                ClientEvent::MediaProgress {
                    url: url.to_owned(),
                    done,
                    total,
                }
            });
            live.api
                .transport()
                .get_bytes_progress(
                    parsed,
                    Duration::from_secs(30),
                    MAX_MEDIA_BYTES as u64,
                    &progress,
                )
                .await
                .map_err(|e| e.to_string())
                .and_then(|(status, body)| match status {
                    200..=299 => Ok(body),
                    s => Err(format!("HTTP {s}")),
                })
        }
        Ok(parsed) => Err(format!("unsupported scheme {}", parsed.scheme())),
        Err(e) => Err(format!("bad URL: {e}")),
    }
}

async fn fetch_media<T: Transport + 'static>(live: Arc<Live<T>>, url: String) {
    // An E2EE file URL is fetched without its key and decrypted with it.
    let (target, key) = match e2ee::media_target(&url) {
        Ok(t) => t,
        Err(reason) => return live.emit(ClientEvent::MediaFailed { url, reason }),
    };
    // The disk cache holds the body as served (still encrypted for an E2EE file).
    let cache = media_cache::MediaCache::global();
    let result = fetch_body(&live, cache, &url, &target)
        .await
        .and_then(|body| e2ee::media_plain(key.as_ref(), body));
    live.emit(match result {
        Ok(bytes) => ClientEvent::MediaLoaded { url, bytes },
        Err(reason) => {
            log::debug!("media fetch failed: {reason}");
            ClientEvent::MediaFailed { url, reason }
        }
    });
}

/// The model's sync status for a progress event.
fn sync_status_for(event: &SyncEvent) -> (SyncPhase, String) {
    let phase = match event {
        SyncEvent::ApprovalNeeded | SyncEvent::WakeUpSent => SyncPhase::NeedsPhone,
        _ => SyncPhase::Running,
    };
    let text = match event {
        SyncEvent::Requested { .. } => t("sync.waiting").to_owned(),
        other => phrases::sync_event_text(other),
    };
    (phase, text)
}

/// "Sync messages from phone": runs Sync V2 on the live realtime connection, saves the result
/// and hands it to the model.
async fn phone_sync<T: Transport + 'static>(
    live: Arc<Live<T>>,
    realtime: RealtimeHandle,
    mut controls: UnboundedReceiver<Sync2Control>,
    cancel: watch::Receiver<bool>,
    temp_key: Option<String>,
) {
    let Some(root) = live.sync_root.clone() else {
        live.sync_progress(SyncPhase::Failed, t("sync.no_data_dir"));
        return;
    };
    let (path, uid) = (root.join(IDENTITY_FILE), live.uid.clone());
    let fence = live.fence.clone();
    let load = move || {
        fence
            .write(|| SyncIdentity::load_or_create(path, &uid))
            .unwrap_or_else(|| Err(zalo_client::Error::Storage("signed out".to_owned())))
    };
    let mut identity = match blocking(load).await {
        Ok(i) => i,
        Err(e) => {
            live.sync_progress(
                SyncPhase::Failed,
                tf("sync.key_failed", &[("error", &e.clone())]),
            );
            return;
        }
    };
    let options = SyncOptions {
        device_name: live.device_name.clone(),
        temp_key,
        ..SyncOptions::last_days(SYNC_DAYS, u64::try_from(map::now().millis()).unwrap_or(0))
    };
    let io = LiveSyncIo {
        realtime: &realtime,
        api: &live.api,
        codec: &live.codec,
    };
    let events = live.events.clone();
    let result = SyncRun {
        io: &io,
        controls: &mut controls,
        identity: &mut identity,
        options: &options,
        cancel: Some(cancel),
    }
    .run(move |event| {
        let (phase, text) = sync_status_for(&event);
        emit_to(
            &events,
            ClientEvent::SyncProgress(SyncStatus { phase, text }),
        );
    })
    .await;
    let result = match result {
        Ok(r) => r,
        Err(sync2::SyncError::Cancelled) => {
            live.sync_progress(SyncPhase::Failed, t("sync.cancelled"));
            return;
        }
        Err(e) => {
            log::warn!("sync from phone failed: {e}");
            live.sync_progress(
                SyncPhase::Failed,
                tf("sync.failed", &[("error", &e.to_string())]),
            );
            return;
        }
    };
    live.sync_progress(SyncPhase::Running, t("sync.saving"));
    let saved = save_synced(&live, &result).await;
    if let Err(e) = &saved {
        log::warn!("cannot save the synced history: {e}");
    }
    apply_synced(&live, &result).await;
    let mut text = tf(
        "sync.done",
        &[
            ("messages", &result.message_count().to_string()),
            (
                "conversations",
                &(result.conversations.len() - result.unresolved()).to_string(),
            ),
        ],
    );
    if !result.failures.is_empty() {
        let n = result.failures.len().to_string();
        let _ = write!(text, " {}", tf("sync.part_failed", &[("n", &n)]));
    }
    if let Some(why) = &result.incomplete {
        let _ = write!(
            text,
            " {}",
            tf("sync.stopped_early", &[("why", &why.clone())])
        );
    }
    if let Err(e) = saved {
        let _ = write!(text, " {}", tf("sync.not_saved", &[("error", &e)]));
    }
    live.sync_progress(SyncPhase::Done, text);
}

/// Writes a sync result to the synced history, unless signed out meanwhile.
async fn save_synced<T: Transport + 'static>(
    live: &Live<T>,
    result: &SyncResult,
) -> Result<(), String> {
    let store = live.history_store().ok_or("no data directory")?;
    let (result, fence) = (result.clone(), live.fence.clone());
    let now = u64::try_from(map::now().millis()).unwrap_or(0);
    blocking(move || {
        fence
            .write(|| store.save(&result, now))
            .unwrap_or_else(|| Err(zalo_client::Error::Storage("signed out".to_owned())))
    })
    .await
    .map(drop)
}

/// Hands a sync result to the model: new conversations first (named where possible), then each
/// conversation's messages as history.
async fn apply_synced<T: Transport + 'static>(live: &Arc<Live<T>>, result: &SyncResult) {
    let resolved: Vec<_> = result
        .conversations
        .iter()
        .filter_map(|c| c.thread_id.as_deref().map(|id| (c, id)))
        .collect();
    let users: Vec<String> = resolved
        .iter()
        .filter(|(c, _)| !c.group)
        .map(|(_, id)| (*id).to_owned())
        .collect();
    resolve_users(live.clone(), users).await;
    let mut discovered = Vec::new();
    let mut histories = Vec::new();
    for (c, id) in resolved {
        // A 1-1 chat synced without messages is not a chat-list row (the official list only has
        // conversations with a last message).
        if !c.group && c.messages.is_empty() {
            continue;
        }
        let thread = if c.group {
            ThreadKind::Group
        } else {
            ThreadKind::User
        };
        let conv = map::conv_id(thread, id);
        let msgs: Vec<GroupMsg> = c
            .messages
            .iter()
            .map(|m| to_group_msg(c, m, &live.uid))
            .collect();
        live.know(&conv, &msgs);
        let messages: Vec<_> = msgs.iter().map(|g| map::incoming(g, &live.uid)).collect();
        let (kind, name) = {
            let names = live.names();
            if c.group {
                (
                    ConversationKind::Group { member_count: 0 },
                    names.group(id).unwrap_or(id).to_owned(),
                )
            } else {
                (
                    ConversationKind::Direct {
                        peer: UserId::new(id),
                    },
                    names.user(id).unwrap_or(id).to_owned(),
                )
            }
        };
        let mut conversation = Conversation::new(conv.clone(), kind, name);
        conversation.last_activity = Timestamp(i64::try_from(c.last_ts).unwrap_or(0));
        if let Some(last) = messages.last() {
            conversation.last_activity = conversation.last_activity.max(last.ts);
            conversation.last_message = Some(Preview {
                sender: last.sender.clone(),
                text: last.body.preview_text(),
                ts: last.ts,
            });
        }
        discovered.push(conversation);
        if !messages.is_empty() {
            histories.push((conv, messages));
        }
    }
    log::debug!(
        "synced: {} conversation(s), {} with messages",
        discovered.len(),
        histories.len()
    );
    live.emit(ClientEvent::ConversationsDiscovered(discovered));
    for (conv, messages) in histories {
        live.emit(ClientEvent::HistoryLoaded {
            conv,
            messages,
            has_older: false,
        });
    }
}

fn on_qr_event(event: &QrEvent, events: &EventSink) {
    let e = match event {
        // The second-layer QR replaces the first on the same page (Zalo PC shows no extra text).
        QrEvent::QrReady(code) | QrEvent::SecondQr(code) => match map::qr_image(code) {
            Ok(image) => ClientEvent::QrReady {
                image,
                expires_at: Some(zalor_model::Timestamp(
                    map::now().millis()
                        + i64::try_from(code.expires_in.as_millis()).unwrap_or(i64::MAX / 2),
                )),
            },
            Err(reason) => ClientEvent::LoginFailed { reason },
        },
        QrEvent::Scanned { name, avatar } => ClientEvent::QrScanned {
            display_name: if name.is_empty() {
                "your phone".into()
            } else {
                name.clone()
            },
            avatar_url: (!avatar.is_empty()).then(|| avatar.clone()),
        },
        QrEvent::Confirmed => return,
        QrEvent::Expired => ClientEvent::QrExpired,
        QrEvent::Declined => ClientEvent::LoginFailed {
            reason: "The login was declined on the phone.".into(),
        },
    };
    emit_to(events, e);
}

/// A finished QR login, handed from its task to the runner.
struct LoggedIn {
    session: Box<Session>,
    device: DeviceId,
}

async fn qr_flow<P: Platform>(
    platform: Arc<P>,
    events: EventSink,
    done: UnboundedSender<LoggedIn>,
) {
    let fail = |reason: String| emit_to(&events, ClientEvent::LoginFailed { reason });
    let p = platform.clone();
    let device = match blocking(move || p.login_device()).await {
        Ok(d) => d,
        Err(e) => return fail(format!("Cannot prepare the device id: {e}")),
    };
    let transport = match platform.transport(&device.user_agent, CookieJar::new()) {
        Ok(t) => t,
        Err(e) => return fail(format!("Cannot build the HTTP client: {e}")),
    };
    let client = ApiClient::new(transport, device.client_info(), HostMap::new());
    let pre_login = ParamCodec::new(client.info());
    let codecs = LoginCodecs {
        pre_login: &pre_login,
        signed_plain: &SignedPlainCodec,
    };
    let outcome = QrLogin::new(&client, codecs, platform.qr_options(&device))
        .run(|e| on_qr_event(e, &events))
        .await;
    let result = match outcome {
        Ok(QrOutcome::LoggedIn(result)) => result,
        // The flow already reported these through `on_qr_event`.
        Ok(QrOutcome::Expired | QrOutcome::Declined) => return,
        Err(e) => return fail(format!("QR login failed: {e}")),
    };
    signed_in(platform, &events, device, *result, &done).await;
}

/// The end of every login: stores what the server said about this device and the session, and
/// hands the session to the runner.
async fn signed_in<P: Platform>(
    platform: Arc<P>,
    events: &EventSink,
    mut device: DeviceId,
    result: LoginResult,
    done: &UnboundedSender<LoggedIn>,
) {
    if let Some(hints) = result.server_hints.filter(|h| *h != device.server_hints) {
        device.server_hints = hints;
        let (p, d) = (platform.clone(), device.clone());
        if let Err(e) = blocking(move || p.save_device(&d)).await {
            log::warn!("cannot store sp_mtn/bkt in the device file: {e}");
        }
    }
    let session = result.session;
    let (p, s) = (platform.clone(), session.clone());
    if let Err(e) = blocking(move || p.save_session(&s)).await {
        emit_to(
            events,
            ClientEvent::Error {
                message: format!(
                    "Signed in, but the session could not be saved ({e}); the next start will \
                     ask for a QR scan again."
                ),
            },
        );
    }
    let _ = done.send(LoggedIn {
        session: Box::new(session),
        device,
    });
}

/// The backend's main loop and the state it owns.
struct Runner<P: Platform> {
    platform: Arc<P>,
    events: EventSink,
    logged_in_tx: UnboundedSender<LoggedIn>,
    logged_in_rx: UnboundedReceiver<LoggedIn>,
    /// Calls that failed with an expired session, tagged with the sign-in that made them
    /// ([`Self::session_gen`]), so a late one from an older sign-in is ignored.
    expired_tx: UnboundedSender<u64>,
    expired_rx: UnboundedReceiver<u64>,
    session_gen: u64,
    live: Option<Arc<Live<P::Transport>>>,
    receipts_task: Option<JoinHandle<()>>,
    login_task: Option<JoinHandle<()>>,
    /// Feeds the password login task (held in `login_task`), while its form is open.
    password_login: Option<UnboundedSender<zalor_model::PasswordCommand>>,
    realtime: Option<RealtimeHandle>,
    realtime_events: Option<UnboundedReceiver<RealtimeEvent>>,
    connection: ConnectionState,
    /// The realtime config (for restarts) and the resume check ([`connection`]).
    link: Option<connection::Link>,
    /// The running sync's control feed, cancel switch and task.
    sync_controls: Option<UnboundedSender<Sync2Control>>,
    sync_cancel: Option<watch::Sender<bool>>,
    sync_task: Option<JoinHandle<()>>,
    /// The latest one-time `temp_key` from a `transfer_msg` control, for the next sync.
    temp_key: Option<String>,
    /// The signed-in account's call task ([`call::CallDriver`]).
    calls: Option<UnboundedSender<call::CallInput>>,
    /// Where the pictures of video calls go.
    video: zalor_model::VideoFeed,
}

async fn next_realtime(rx: &mut Option<UnboundedReceiver<RealtimeEvent>>) -> Option<RealtimeEvent> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

impl<P: Platform> Runner<P> {
    fn new(platform: Arc<P>, events: EventSink) -> Self {
        let (logged_in_tx, logged_in_rx) = mpsc::unbounded_channel();
        let (expired_tx, expired_rx) = mpsc::unbounded_channel();
        Self {
            platform,
            events,
            logged_in_tx,
            logged_in_rx,
            expired_tx,
            expired_rx,
            session_gen: 0,
            live: None,
            receipts_task: None,
            login_task: None,
            password_login: None,
            realtime: None,
            realtime_events: None,
            connection: ConnectionState::Offline,
            link: None,
            sync_controls: None,
            sync_cancel: None,
            sync_task: None,
            temp_key: None,
            calls: None,
            video: zalor_model::VideoFeed::new(),
        }
    }

    fn emit(&self, event: ClientEvent) {
        // `systemctl status` shows the connection (`crate::service`).
        match &event {
            ClientEvent::Connection(state) => {
                crate::service::status(crate::service::connection_text(*state));
            }
            ClientEvent::SessionExpired => {
                crate::service::status("Signed out: the session expired");
            }
            ClientEvent::LoggedOut { .. } => crate::service::status("Signed out"),
            _ => {}
        }
        emit_to(&self.events, event);
    }

    async fn run(mut self, mut commands: UnboundedReceiver<Command>) {
        self.startup().await;
        let mut resume = connection::resume_timer();
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    None | Some(Command::Shutdown) => break,
                    Some(command) => self.command(command).await,
                },
                Some(done) = self.logged_in_rx.recv() => {
                    self.login_task = None;
                    self.sign_in(*done.session, done.device, false).await;
                }
                Some(generation) = self.expired_rx.recv() => {
                    if generation == self.session_gen && self.live.is_some() {
                        self.session_expired();
                    }
                }
                event = next_realtime(&mut self.realtime_events) => match event {
                    Some(event) => self.realtime_event(event),
                    None => self.realtime_events = None,
                },
                _ = resume.tick() => {
                    // Also the systemd watchdog's proof that this loop runs (`crate::service`).
                    crate::service::beat();
                    self.check_resume();
                }
            }
        }
        self.end_session();
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
    }

    async fn startup(&mut self) {
        emoji::spawn_load(&*self.platform, &self.events);
        let p = self.platform.clone();
        match blocking(move || p.load_session()).await {
            Ok(Some(session)) => {
                let (p, s) = (self.platform.clone(), session.clone());
                let device = tokio::task::spawn_blocking(move || p.session_device(&s))
                    .await
                    .unwrap_or_else(|_| DeviceId::for_session(None, &session));
                self.sign_in(session, device, true).await;
            }
            Ok(None) => {
                self.forget_restored();
                self.start_qr();
            }
            Err(e) => {
                self.forget_restored();
                self.emit(ClientEvent::Error {
                    message: format!("Cannot read the stored session: {e}"),
                });
                self.start_qr();
            }
        }
    }

    /// The chat list restored from the local cache belongs to a session that is not there (any
    /// more): drop it before the QR login.
    fn forget_restored(&self) {
        self.emit(ClientEvent::LoggedOut { reason: None });
    }

    fn password(&mut self, command: zalor_model::PasswordCommand) {
        if self
            .password_login
            .as_ref()
            .is_none_or(UnboundedSender::is_closed)
        {
            if let Some(task) = self.login_task.take() {
                task.abort();
            }
            let (tx, rx) = mpsc::unbounded_channel();
            self.password_login = Some(tx);
            self.login_task = Some(tokio::spawn(password_login::flow(
                self.platform.clone(),
                self.events.clone(),
                rx,
                self.logged_in_tx.clone(),
            )));
        }
        if let Some(tx) = &self.password_login {
            let _ = tx.send(command);
        }
    }

    fn start_qr(&mut self) {
        self.password_login = None;
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        self.login_task = Some(tokio::spawn(qr_flow(
            self.platform.clone(),
            self.events.clone(),
            self.logged_in_tx.clone(),
        )));
    }

    /// A stored session (`restored`) could not be used: say so and fall back to the QR login.
    /// A fresh login that cannot be used fails the QR screen.
    fn sign_in_failed(&mut self, restored: bool, reason: String) {
        if restored {
            self.forget_restored();
            self.emit(ClientEvent::Error {
                message: format!("{reason}. Sign in again."),
            });
            self.start_qr();
        } else {
            self.emit(ClientEvent::LoginFailed { reason });
        }
    }

    #[allow(clippy::too_many_lines)] // one flow, step by step
    async fn sign_in(&mut self, session: Session, device: DeviceId, restored: bool) {
        self.end_session();
        let jar = CookieJar::from_cookies(session.cookies.iter().cloned());
        let transport = match self.platform.transport(&device.user_agent, jar) {
            Ok(t) => t,
            Err(e) => {
                return self.sign_in_failed(restored, format!("Cannot build the HTTP client: {e}"));
            }
        };
        let codec = match SessionCodec::from_session(&session) {
            Ok(c) => c,
            Err(e) => {
                return self.sign_in_failed(restored, format!("The session key is unusable: {e}"));
            }
        };
        self.session_gen += 1;
        let (expired_tx, generation) = (self.expired_tx.clone(), self.session_gen);
        let api = ApiClient::new(transport, device.client_info(), session.hosts.clone())
            .with_session_expired_hook(move || {
                let _ = expired_tx.send(generation);
            });
        let me = match api.call_api(&GetMe::default(), &codec).await {
            Ok(me) => Some(me),
            // The server refused the stored session. A fresh login's session cannot be
            // expired; if it is, the login fails like any other.
            Err(e) if restored && e.is_session_expired() => {
                log::warn!("the stored session has expired: {e}");
                return self.session_expired();
            }
            Err(e) if restored && e.api_code().is_some() => {
                return self
                    .sign_in_failed(restored, format!("The stored session was rejected ({e})"));
            }
            Err(e) => {
                log::warn!("me-v2 failed, signing in with the uid only: {e}");
                None
            }
        };
        let account = map::account(&session.uid, me.as_ref());
        let (receipts, receipts_rx) = mpsc::unbounded_channel();
        let p = self.platform.clone();
        let sync_root = match blocking(move || p.sync_root()).await {
            Ok(root) => Some(root),
            Err(e) => {
                log::warn!("no data directory for synced history: {e}");
                None
            }
        };
        let keyring = self.platform.e2ee_keyring();
        let uid = session.uid.clone();
        let root = sync_root.clone();
        // The keyring and the store file block.
        let e2ee = tokio::task::spawn_blocking(move || {
            e2ee::E2ee::open(root.as_deref(), &uid, keyring.as_deref())
        })
        .await
        .unwrap_or_else(|_| e2ee::E2ee::open(None, &session.uid, None));
        let list_cache = match sync_root.clone() {
            Some(root) => {
                let uid = session.uid.clone();
                tokio::task::spawn_blocking(move || list_store::load(&root, &uid))
                    .await
                    .unwrap_or_else(|_| zalo_client::list_cache::ListCache::new())
            }
            None => zalo_client::list_cache::ListCache::new(),
        };
        let (versions, server_versions) = versions_live::open(sync_root.clone(), &session).await;
        let drafts = match sync_root.clone() {
            Some(root) => {
                let uid = session.uid.clone();
                tokio::task::spawn_blocking(move || draft_store::load(&root, &uid))
                    .await
                    .unwrap_or_default()
            }
            None => std::collections::BTreeMap::default(),
        };
        let live = Arc::new(Live {
            uid: session.uid.clone(),
            imei: device.imei.clone(),
            device_name: if device.computer_name.is_empty() {
                "zalor".to_owned()
            } else {
                device.computer_name.clone()
            },
            sync_root,
            send2me_id: session.send2me_id.clone(),
            task_setting: Mutex::new(session.task_setting.clone()),
            api,
            codec,
            events: self.events.clone(),
            names: Mutex::new(Names::new()),
            phone_found: Mutex::default(),
            list_cache: Mutex::new(list_cache),
            versions: Mutex::new(versions),
            versions_writer: list_store::Writer::default(),
            drafts: draft_store::Store::with(drafts),
            server_versions,
            list_writer: list_store::Writer::default(),
            group_timer: group_cache::Timer::default(),
            recent: Mutex::new(VecDeque::new()),
            voice_text: voice_text::Requests::default(),
            receipts,
            seen_sent: Mutex::default(),
            known: Mutex::default(),
            social: Mutex::default(),
            pin_fetch: tokio::sync::Mutex::default(),
            in_flight: files::InFlight::default(),
            fence: files::Fence::default(),
            attachments: attach::Attachments::default(),
            tools: group_tools::Tools::default(),
            e2ee,
            vanish: vanish::Ttls::default(),
            call_task: group_cards::CallTask::default(),
        });
        group_tools::spawn_timer(&live);
        live.names()
            .insert_user(&session.uid, &account.display_name);
        self.receipts_task = Some(tokio::spawn(receipts_loop(live.clone(), receipts_rx)));
        self.start_calls(&live);
        self.live = Some(live);
        self.emit(ClientEvent::LoggedIn(account));
        self.emit(ClientEvent::UrgencyConfig(composer::urgency_config(
            session.important_msg_config.as_ref(),
        )));
        if let Some(live) = &self.live {
            self.emit(ClientEvent::DraftsLoaded(live.drafts.list()));
            if let Some(root) = live.sync_root.clone() {
                let uid = live.uid.clone();
                let stored = tokio::task::spawn_blocking(move || recent_store::load(&root, &uid))
                    .await
                    .unwrap_or_default();
                self.emit(ClientEvent::RecentSearchesLoaded(stored));
                let root = live.sync_root.clone().unwrap_or_default();
                let uid = live.uid.clone();
                let words =
                    tokio::task::spawn_blocking(move || recent_store::load_words(&root, &uid))
                        .await
                        .unwrap_or_default();
                self.emit(ClientEvent::SearchWordsLoaded(words));
            }
        }
        if let Some(me) = &me {
            self.emit(ClientEvent::MyProfile(zalor_model::MyProfileEvent::Loaded(
                my_profile::loaded(me),
            )));
        }
        if let Some(live) = &self.live {
            todo::start(live, self.platform.clone(), &session, device.server_hints);
            if let Some(l) = session.pin_limits {
                live.emit(ClientEvent::List(zalor_model::ListEvent::PinLimits(
                    zalor_model::list_actions::PinLimits {
                        focused: l.focused,
                        other: l.other,
                    },
                )));
            }
        }
        if let Some(root) = self.live.as_ref().and_then(|l| l.sync_root.clone()) {
            drop(tokio::task::spawn_blocking(move || {
                files::sweep_partial(&root);
            }));
        }
        if let Some(live) = &self.live {
            maintenance::start(live, device.server_hints);
        }
        self.connect_realtime(&session, &device);
    }

    fn connect_realtime(&mut self, session: &Session, device: &DeviceId) {
        let mut cfg = match config_from_session(session, device, None) {
            Ok(cfg) => cfg,
            Err(e) => {
                self.emit(ClientEvent::Error {
                    message: format!("Realtime updates are unavailable: {e}"),
                });
                return;
            }
        };
        cfg.queue_store = self.platform.queue_store(&session.uid);
        if let Some(live) = &self.live {
            // The client stops in its own time: it must not save a cursor after sign-out.
            cfg.queue_store = Arc::new(connection::FencedQueueStore {
                store: cfg.queue_store,
                fence: live.fence.clone(),
            });
            cfg.session_check = Some(Arc::new(connection::LiveCheck {
                live: Arc::downgrade(live),
            }));
        }
        self.platform.tune_realtime(&mut cfg);
        self.start_realtime(cfg);
    }

    /// Starts the account's call task. It ends (hanging up a running call) when its input
    /// channel closes in [`Self::end_session`].
    fn start_calls(&mut self, live: &Arc<Live<P::Transport>>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let driver = call::CallDriver::new(
            live.imei.clone(),
            self.events.clone(),
            |id| map::conv_id(ThreadKind::User, id),
            call::CpalIo,
        )
        .with_video(self.video.clone(), crate::video::SystemCamera);
        let signals = Arc::new(call::LiveSignals { live: live.clone() });
        tokio::spawn(driver.run(signals, rx));
        let _ = live.call_task.set(tx.downgrade());
        self.calls = Some(tx);
    }

    /// Hands `input` to the call task. Returns `false` when there is none.
    fn call_input(&self, input: call::CallInput) -> bool {
        self.calls.as_ref().is_some_and(|tx| tx.send(input).is_ok())
    }

    /// Stops the realtime client and the account's background tasks.
    fn end_session(&mut self) {
        self.calls = None;
        if let Some(handle) = self.realtime.take() {
            handle.shutdown();
        }
        self.realtime_events = None;
        self.link = None;
        if let Some(task) = self.receipts_task.take() {
            task.abort();
        }
        self.stop_sync();
        self.temp_key = None;
        if let Some(live) = self.live.take() {
            live.fence.close();
        }
    }

    /// Ends a running sync (its task is aborted; the phone side times out).
    fn stop_sync(&mut self) {
        self.sync_controls = None;
        self.sync_cancel = None;
        if let Some(task) = self.sync_task.take()
            && !task.is_finished()
        {
            task.abort();
            self.emit(ClientEvent::SyncProgress(SyncStatus {
                phase: SyncPhase::Failed,
                text: t("sync.stopped").into(),
            }));
        }
    }

    fn start_sync(&mut self) {
        if self.sync_task.as_ref().is_some_and(|t| !t.is_finished()) {
            log::info!("a sync is already running");
            return;
        }
        let (Some(live), Some(realtime)) = (self.live.clone(), self.realtime.clone()) else {
            self.emit(ClientEvent::SyncProgress(SyncStatus {
                phase: SyncPhase::Failed,
                text: t("sync.offline").into(),
            }));
            return;
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.sync_controls = Some(tx);
        self.sync_cancel = Some(cancel_tx);
        log::info!(
            "sync from phone: starting (one-time key from login: {})",
            self.temp_key.is_some()
        );
        self.sync_task = Some(tokio::spawn(phone_sync(
            live,
            realtime,
            rx,
            cancel_rx,
            self.temp_key.take(),
        )));
    }

    fn set_connection(&mut self, state: ConnectionState) {
        if self.connection != state {
            self.connection = state;
            self.emit(ClientEvent::Connection(state));
        }
    }

    /// The server ended the session: stop the realtime client and the account's background
    /// tasks, and tell the UI to ask for a new login. The stored session stays until the user
    /// agrees ([`Self::log_in_again`]); the chats stay on screen.
    fn session_expired(&mut self) {
        log::warn!("the session expired; asking the user to log in again");
        self.end_session();
        self.connection = ConnectionState::Offline;
        self.emit(ClientEvent::SessionExpired);
    }

    /// [`Command::LogInAgain`]: forget the stored session (not the chat cache, queue cursors or
    /// synced history, which belong to the account and are kept until another one signs in) and
    /// start the QR login.
    async fn log_in_again(&mut self) {
        let fence = self.live.as_ref().map(|l| l.fence.clone());
        self.end_session();
        let p = self.platform.clone();
        let cleared = blocking(move || {
            // A session being saved must not come back after this.
            if let Some(fence) = fence {
                fence.wait();
            }
            p.clear_session()
        });
        if let Err(e) = cleared.await {
            self.emit(ClientEvent::Error {
                message: format!("Could not remove the stored session: {e}"),
            });
        }
        self.start_qr();
    }

    async fn logout(&mut self) {
        let uid = self.live.as_ref().map(|l| l.uid.clone());
        let writers = self.live.as_ref().map(|l| {
            [
                l.list_writer.clone(),
                l.versions_writer.clone(),
                l.drafts.writer(),
            ]
        });
        let fence = self.live.as_ref().map(|l| l.fence.clone());
        if let Some(fence) = &fence {
            fence.mute();
        }
        self.end_session();
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        let p = self.platform.clone();
        let cleared = blocking(move || {
            // What is being written finishes first, then goes with the rest.
            if let Some(fence) = fence {
                fence.wait();
            }
            p.clear_queue_store();
            if let (Some(uid), Ok(root)) = (uid, p.sync_root()) {
                if let Err(e) = HistoryStore::open(HistoryStore::dir_in(&root, &uid)).clear() {
                    log::warn!("cannot remove the synced history: {e}");
                }
                // A background save still running must not bring the file back.
                for writer in writers.iter().flatten() {
                    writer.close();
                }
                list_store::remove(&root, &uid);
                search_index::remove(&root, &uid);
                sticker_store::remove(&root, &uid);
                download_index::remove(&root, &uid);
                versions_store::remove(&root, &uid);
                draft_store::remove(&root, &uid);
                recent_store::remove(&root, &uid);
                todo_store::remove(&root, &uid);
                if let Err(e) = SyncIdentity::remove(&root.join(IDENTITY_FILE)) {
                    log::warn!("cannot remove the sync key: {e}");
                }
            }
            p.clear_session()
        })
        .await;
        if let Err(e) = cleared {
            self.emit(ClientEvent::Error {
                message: format!("Could not remove the stored session: {e}"),
            });
        }
        self.connection = ConnectionState::Offline;
        self.emit(ClientEvent::LoggedOut {
            reason: Some(LOGGED_OUT.into()),
        });
    }

    #[allow(clippy::too_many_lines)] // one arm per command
    async fn command(&mut self, command: Command) {
        log::debug!("command: {command:?}");
        let live = self.live.clone();
        match command {
            Command::StartQrLogin if live.is_some() => {
                log::info!("already signed in; not starting a QR login");
            }
            Command::StartQrLogin => self.start_qr(),
            Command::Password(c) => {
                if live.is_none() {
                    self.password(c);
                }
            }
            Command::CancelQrLogin => {
                self.password_login = None;
                if let Some(task) = self.login_task.take() {
                    task.abort();
                }
            }
            Command::Logout => self.logout().await,
            Command::LogInAgain => self.log_in_again().await,
            Command::LoadConversations => {
                if let Some(live) = live {
                    tokio::spawn(files::announce_known(live.clone()));
                    tokio::spawn(load_conversations(live));
                }
            }
            Command::LoadHistory {
                conv,
                before,
                limit,
            } => match (live, map::parse_conv(&conv)) {
                (Some(live), Some((ThreadKind::Group, group))) => {
                    let group = group.to_owned();
                    if before.is_none() {
                        group_cache::opened(&live, &group);
                    }
                    tokio::spawn(load_group_history(live, conv, group, before, limit));
                }
                (Some(live), Some((ThreadKind::User, uid))) => {
                    let uid = uid.to_owned();
                    tokio::spawn(load_synced_history(live, conv, uid, before));
                }
                (None, _) => self.emit(ClientEvent::HistoryUnavailable {
                    conv,
                    reason: "Not signed in.".into(),
                }),
                (_, None) => self.emit(ClientEvent::HistoryUnavailable {
                    conv,
                    reason: "Unknown conversation.".into(),
                }),
            },
            Command::SendText {
                conv,
                local_id,
                text,
            } => match (live, map::parse_conv(&conv)) {
                (Some(live), Some((ThreadKind::Group, group))) => {
                    let group = group.to_owned();
                    tokio::spawn(e2ee::group::send_text(live, conv, group, local_id, text));
                }
                (Some(live), Some((ThreadKind::User, peer))) => {
                    let peer = peer.to_owned();
                    tokio::spawn(e2ee::send_user_text(live, conv, peer, local_id, text));
                }
                (Some(_), None) => self.emit(ClientEvent::SendFailed {
                    conv,
                    local_id,
                    reason: "unknown conversation".into(),
                }),
                (None, _) => self.emit(ClientEvent::SendFailed {
                    conv,
                    local_id,
                    reason: "not signed in".into(),
                }),
            },
            Command::MarkRead { conv, up_to } => match (live, map::parse_conv(&conv)) {
                (Some(live), Some((ThreadKind::Group, group))) => {
                    let group = group.to_owned();
                    tokio::spawn(mark_group_read(live, group, up_to));
                }
                (Some(live), Some((ThreadKind::User, peer))) => {
                    tokio::spawn(presence::mark_user_read(live, peer.to_owned(), up_to));
                }
                _ => log::debug!("no read receipt for {conv}"),
            },
            Command::SendTyping { conv } => {
                if let Some(live) = live {
                    tokio::spawn(presence::send_typing(live, conv));
                }
            }
            Command::LoadLastOnline { user } => {
                if let Some(live) = live {
                    tokio::spawn(presence::load_last_online(live, user));
                }
            }
            Command::FetchMedia { url } => match live {
                Some(live) => {
                    tokio::spawn(fetch_media(live, url));
                }
                None => self.emit(ClientEvent::MediaFailed {
                    url,
                    reason: "not signed in".into(),
                }),
            },
            Command::FetchVideo { url } => match live {
                Some(live) => {
                    let task = files::fetch_video(live.clone(), self.platform.clone(), url.clone());
                    files::spawn_tracked(&url, files::fenced(live, url.clone(), task));
                }
                None => self.emit(ClientEvent::VideoFailed {
                    url,
                    reason: "not signed in".into(),
                }),
            },
            Command::CancelDownload { url } => {
                if let Some(live) = live {
                    files::cancel(&live, url);
                }
            }
            Command::OpenFile { url, name } => self.download(live, url, name, true),
            Command::SaveFile { url, name } => self.download(live, url, name, false),
            c @ (Command::React { .. }
            | Command::LoadPins { .. }
            | Command::Pin { .. }
            | Command::Unpin { .. }
            | Command::PinToTop { .. }) => match live {
                Some(live) => social::command(live, c),
                None => self.emit(social::signed_out(c)),
            },
            Command::SyncFromPhone => self.start_sync(),
            Command::Reconnect => self.reconnect_now(),
            Command::NetworkChanged => self.network_changed(),
            Command::CancelSync => {
                if let Some(cancel) = &self.sync_cancel {
                    let _ = cancel.send(true);
                }
            }
            c @ (Command::StartCall { .. }
            | Command::AnswerCall
            | Command::DeclineCall
            | Command::HangUpCall
            | Command::SetCallMuted { .. }
            | Command::SetCallCamera { .. }
            | Command::Call(_)) => self.call_command(c),
            Command::Attach(c) => match live {
                Some(live) => attach::command(&live, c),
                None => attach::refuse(&self.events, c, "not signed in"),
            },
            Command::CreateGroup(group) => match live {
                Some(live) => group_create::command(live, group),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::Invite(c) => match live {
                Some(live) => group_invite::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::Link(c) => link::command(live, |e| emit_to(&self.events, e), c),
            Command::Gif(c) => gif::command(live, |e| emit_to(&self.events, e), c),
            Command::Catalog(c) => match live {
                Some(live) => catalog::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::MyProfile(c) => match live {
                Some(live) => my_profile::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::Contacts(c) => match live {
                Some(live) => contacts::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::Todo(c) => match live {
                Some(live) => todo::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::AutoReply(c) => match live {
                Some(live) => auto_reply::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::VoiceToText { url } => match live {
                Some(live) => voice_text::request(live, url),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::DisableE2ee(conv) => {
                if let Some(live) = live {
                    e2ee::off::command(live, conv);
                }
            }
            Command::Vanish(c) => match live {
                Some(live) => vanish::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::Translate(c) => match live {
                Some(live) => translate::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::Security(c) => match live {
                Some(live) => account_security::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::Privacy(c) => match live {
                Some(live) => privacy::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::GroupTools(c) => match live {
                Some(live) => group_tools::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::GroupAdmin(c) => match live {
                Some(live) => group_admin::command(live, c),
                None => self.emit(group_admin::signed_out(&c)),
            },
            Command::List(c) => match live {
                Some(live) => chat_list::command(&live, c),
                None => self.emit(ClientEvent::Error {
                    message: "Not signed in.".into(),
                }),
            },
            Command::SaveDraft { conv, draft } => {
                if let Some(live) = live {
                    live.drafts
                        .set(live.sync_root.clone(), &live.uid, &conv, draft);
                }
            }
            Command::SaveRecentSearches(list) => {
                if let Some(live) = live
                    && let Some(root) = live.sync_root.clone()
                {
                    // One small write, awaited so that they land in order.
                    let uid = live.uid.clone();
                    let written = tokio::task::spawn_blocking(move || {
                        recent_store::save(&root, &uid, &list);
                    })
                    .await;
                    if let Err(e) = written {
                        log::warn!("the recent searches were not written: {e}");
                    }
                }
            }
            Command::SaveSearchWords(words) => {
                if let Some(live) = live
                    && let Some(root) = live.sync_root.clone()
                {
                    let uid = live.uid.clone();
                    let written = tokio::task::spawn_blocking(move || {
                        recent_store::save_words(&root, &uid, &words);
                    })
                    .await;
                    if let Err(e) = written {
                        log::warn!("the search keywords were not written: {e}");
                    }
                }
            }
            Command::Shutdown => {}
            c @ (Command::Forward { .. }
            | Command::ForwardMany { .. }
            | Command::Recall { .. }
            | Command::DeleteMessage { .. }
            | Command::AddMembers { .. }) => match live {
                Some(live) => actions::command(live, c),
                None => self.emit(actions::signed_out(c)),
            },
            c @ (Command::SendRich { .. }
            | Command::SendUrgent { .. }
            | Command::SendSticker { .. }
            | Command::LoadGroupMembers { .. }
            | Command::LoadStickerPacks
            | Command::SetFavoriteStickers(_)
            | Command::LoadStickerStore
            | Command::EditStickerPacks(_)
            | Command::LoadStickers { .. }
            | Command::SearchStickers { .. }
            | Command::LoadSticker { .. }
            | Command::LoadStickerPackInfo { .. }
            | Command::LoadSuggestKeywords
            | Command::SuggestStickers { .. }
            | Command::LoadQuickMessages
            | Command::SaveQuickMessage { .. }
            | Command::DeleteQuickMessage { .. }) => {
                composer::command(live, |e| emit_to(&self.events, e), c);
            }
        }
    }

    /// [`Command::OpenFile`] (`open`) and [`Command::SaveFile`].
    fn download(
        &self,
        live: Option<Arc<Live<P::Transport>>>,
        url: String,
        name: String,
        open: bool,
    ) {
        match live {
            Some(live) => {
                let task =
                    files::download(live.clone(), self.platform.clone(), url.clone(), name, open);
                files::spawn_tracked(&url, files::fenced(live, url.clone(), task));
            }
            None => self.emit(ClientEvent::FileFailed {
                url,
                reason: "not signed in".into(),
            }),
        }
    }

    /// The call commands of [`Self::command`].
    fn call_command(&mut self, command: Command) {
        match command {
            Command::StartCall { conv, peer, video } => {
                let input = call::CallInput::Dial {
                    conv: conv.clone(),
                    peer: peer.clone(),
                    video,
                };
                if !self.call_input(input) {
                    self.emit(ClientEvent::CallEnded {
                        call_id: None,
                        conv,
                        peer,
                        outgoing: true,
                        video,
                        outcome: zalor_model::CallOutcome::Failed("not signed in".into()),
                        duration_s: 0,
                        ts: map::now(),
                    });
                }
            }
            Command::AnswerCall => {
                self.call_input(call::CallInput::Answer);
            }
            Command::DeclineCall => {
                self.call_input(call::CallInput::Decline);
            }
            Command::HangUpCall => {
                self.call_input(call::CallInput::HangUp);
            }
            Command::SetCallMuted { muted } => {
                self.call_input(call::CallInput::Mute(muted));
            }
            Command::SetCallCamera { on } => {
                self.call_input(call::CallInput::Camera(on));
            }
            Command::Call(c) => self.group_call_command(c),
            _ => {}
        }
    }

    /// Group calls and screen sharing ([`zalor_model::CallCommand`], `real/call_group.rs`).
    fn group_call_command(&mut self, command: zalor_model::CallCommand) {
        use zalor_model::CallCommand;
        match command {
            CallCommand::StartGroupCall {
                conv,
                video,
                invitees,
            } => {
                let group = map::parse_conv(&conv)
                    .filter(|(k, _)| *k == ThreadKind::Group)
                    .map(|(_, g)| g.to_owned());
                match (self.live.clone(), self.calls.clone(), group) {
                    (Some(live), Some(calls), Some(group)) => {
                        tokio::spawn(call::prepare_group_dial(
                            live, conv, group, video, invitees, calls,
                        ));
                    }
                    _ => self.emit(ClientEvent::CallEnded {
                        call_id: None,
                        conv,
                        peer: UserId::new(""),
                        outgoing: true,
                        video,
                        outcome: zalor_model::CallOutcome::Failed("not signed in".into()),
                        duration_s: 0,
                        ts: map::now(),
                    }),
                }
            }
            CallCommand::JoinGroupCall { call_id, video } => {
                self.call_input(call::CallInput::Group(call::GroupInput::Join {
                    call_id,
                    video,
                }));
            }
            CallCommand::SilenceMember { uid, on } => {
                self.call_input(call::CallInput::Group(call::GroupInput::Silence {
                    uid,
                    on,
                }));
            }
            CallCommand::Hold { on } => {
                self.call_input(call::CallInput::Hold(on));
            }
            CallCommand::ShareScreen { source } => {
                self.call_input(call::CallInput::ShareScreen(source));
            }
            CallCommand::InviteToGroupCall { invitees } => {
                self.call_input(call::CallInput::Group(call::GroupInput::Invite {
                    invitees,
                }));
            }
        }
    }

    /// Routes the sync controls to the running sync and keeps a login `temp_key`. Returns
    /// whether `event` was one of those.
    fn sync_event(&mut self, event: &RealtimeEvent, imei: &str) -> bool {
        if let Some(control) = sync2::sync_control(event) {
            let what = match &control {
                Sync2Control::Status(s) => format!("transfer_status {:?}", s.status),
                Sync2Control::UploadBatch(b) => {
                    format!("upload_batch idx {:?} err {}", b.idx, b.err)
                }
                Sync2Control::Error(b) => format!("transfer_error idx {:?} err {}", b.idx, b.err),
                _ => "other".to_owned(),
            };
            match &self.sync_controls {
                Some(tx) if tx.send(control).is_ok() => log::debug!("sync control: {what}"),
                _ => log::debug!("sync control with no sync running: {what}"),
            }
            return true;
        }
        if let Some(key) = sync2::temp_key(event, imei, map::now().millis()) {
            log::info!("a one-time sync key arrived (the phone offered to sync messages)");
            self.temp_key = Some(key);
            return true;
        }
        false
    }

    #[allow(clippy::too_many_lines)] // one flow, step by step
    fn realtime_event(&mut self, event: RealtimeEvent) {
        let Some(live) = self.live.clone() else {
            return;
        };
        if matches!(event, RealtimeEvent::Connected { .. }) {
            e2ee::connected(&live, self.realtime.clone());
        }
        if self.connection_event(&event) || self.sync_event(&event, &live.imei) {
            return;
        }
        match event {
            RealtimeEvent::Message(m) if remote_delete::is_delete(&m) => {
                for event in remote_delete::events_for(&live, &m) {
                    self.emit(event);
                }
            }
            RealtimeEvent::Message(mut m) => {
                if !e2ee::incoming(&live, &mut m) {
                    return;
                }
                group_tools::on_message(&live, &m);
                let g = map::group_msg(&m);
                live.message(m.thread, &m.thread_id, g);
            }
            e @ (RealtimeEvent::Delivered(_)
            | RealtimeEvent::Seen(_)
            | RealtimeEvent::Typing(_)
            | RealtimeEvent::OnlineStatus(_)) => {
                for event in presence::realtime_events(&e, &live.uid, map::now()) {
                    self.emit(event);
                }
            }
            RealtimeEvent::ClearUnread(c) => {
                if let Some(thread) = &c.thread_id {
                    self.emit(ClientEvent::UnreadCleared {
                        conv: map::conv_id(c.thread, thread),
                    });
                }
            }
            RealtimeEvent::Reaction(r) => {
                for event in social::reaction_events(&live, &r) {
                    self.emit(event);
                }
            }
            RealtimeEvent::Undo(u) => match &u.target_msg_id {
                Some(target) if !target.is_empty() && target != "0" => {
                    self.emit(ClientEvent::MessageRecalled {
                        conv: map::conv_id(u.thread, &u.thread_id),
                        msg: MsgId::new(target),
                    });
                }
                _ => log::debug!("a recall without a target message id"),
            },
            RealtimeEvent::Control(c) | RealtimeEvent::Action(c)
                if let Some(change) = pin_event(&c.act_type, &c.act, &c.data) =>
            {
                // A group pin change is also a system line in the log, when it has one.
                if c.act_type == "group" {
                    live.group_event(&c);
                }
                let (events, reload) = social::pin_change(&live, change);
                for event in events {
                    self.emit(event);
                }
                for conv in reload {
                    tokio::spawn(social::load_pins(live.clone(), conv));
                }
            }
            RealtimeEvent::Control(c) if cloud_segments::handles(&c) => {
                self.emit(ClientEvent::CloudSegmentsReset(
                    cloud_segments::reset_conversations(&c.data),
                ));
            }
            RealtimeEvent::Control(c) if chat_list::handles(&c) => chat_list::control(&live, &c),
            RealtimeEvent::Control(c) if c.act_type == "voice2text" => {
                voice_text::control(&live, &c);
            }
            RealtimeEvent::Control(c) if c.act_type == "conv_settings" => {
                vanish::control(&live, &c);
            }
            RealtimeEvent::Control(c) if attach::is_upload_control(&c) => {
                if !live.attachments.control(&c) {
                    log::debug!("an upload control without a file id or url: {}", c.act_type);
                }
            }
            RealtimeEvent::Control(c) if c.act_type == "group" => group_control(&live, &c),
            RealtimeEvent::Control(c) | RealtimeEvent::Action(c) if c.act_type == "voip" => {
                let c = *c;
                if !self.call_input(call::CallInput::Control {
                    act: c.act,
                    data: c.data,
                    ts: c.ts,
                }) {
                    log::info!("a voip control arrived with no call task running");
                }
            }
            RealtimeEvent::Control(c) if contacts::handles(&c) => {
                if c.act_type == "fr" {
                    live.list_cache().invalidate_friends();
                    live.save_list_cache();
                }
                contacts::control(&live, &c);
            }
            RealtimeEvent::Control(c) if group_tools::handles(&c) => {
                group_tools::control(&live, &c);
            }
            RealtimeEvent::E2eeSession(s) => e2ee::session_event(&live, &s),
            RealtimeEvent::Unknown { cmd: 550, json, .. } => e2ee::unsupported(&live, &json),
            RealtimeEvent::FrameError { cmd, error, .. } => {
                log::warn!("realtime frame error (cmd {cmd:?}): {error}");
            }
            other => log::debug!("realtime event not mapped: {}", short_name(&other)),
        }
    }
}

/// A group changed (members, name, settings): its cached info is stale
/// ([`zalo_client::list_cache::ListCache::invalidate_group`]).
fn stale_group<T: Transport + 'static>(live: &Arc<Live<T>>, c: &zalo_realtime::ControlEvent) {
    if let Some(group) = zalo_client::content::group_event_group(&c.data) {
        live.list_cache().invalidate_group(&group);
        live.save_list_cache();
    }
}

/// A `group` control (cmd 601): a new group is listed before its lines (added to it, or created
/// elsewhere); group administration follows it (which also re-keys an E2EE group's sender key
/// when members leave or are removed); then the log's system line.
fn group_control<T: Transport + 'static>(live: &Arc<Live<T>>, c: &zalo_realtime::ControlEvent) {
    stale_group(live, c);
    // The account's own join lists the group itself (`group_create`); any other event
    // refetches the group at once, as the PC client does.
    let joined = if c.act == "join" {
        group_create::joined(live, &c.data)
    } else {
        None
    };
    group_admin::control(live, c);
    live.group_event(c);
    // The reads come last: the server's answer already holds the members this event changed,
    // so it must reach the model after the event's own member changes (applying a join after
    // the refreshed count counted the new members twice).
    if let Some(group) = joined {
        group_create::refresh_later(live, group);
    } else if let Some(group) = zalo_client::content::group_event_group(&c.data) {
        group_cache::refetch(live, group);
    }
}

fn short_name(event: &RealtimeEvent) -> String {
    let debug = format!("{event:?}");
    debug
        .split(['(', ' ', '{'])
        .next()
        .unwrap_or_default()
        .to_owned()
}
