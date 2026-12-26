//! Reactions and pinned messages for [`super::RealBackend`].
//!
//! Both are unverified calls (`docs/re/reactions-and-pins.md`): request shapes from the official
//! PC bundle, not seen on the wire. Everything here needs the wire details of the target message
//! (`cliMsgId`, `msgType`, sender, content), which come from [`KnownMessages`].
//!
//! | Command | Zalo call |
//! |---|---|
//! | `React` (group / 1-1) | `{reaction}/api/group/reaction` / `/api/message/reaction`; `None` sends `rType -1` |
//! | `LoadPins` (group / 1-1) | `{group_board}/api/board/pin/list` / `{friend_board}/api/friendboard/list` |
//! | `Pin` (group / 1-1) | `{group_board}/api/board/topic/createv2` / `{friend_board}/api/friendboard/create` |
//! | `Unpin` (group / 1-1) | `{group_board}/api/board/unpinv2` / `{friend_board}/api/friendboard/multi_unpin` |
//!
//! A group's `board/pin/list` also says which notes and polls are pinned. Opening a group asks
//! for its pinned messages (`LoadPins`) and its group tools (`ToolCommand::Load`) together; both
//! read one fetch ([`group_pinned_topics`]).
//!
//! [`KnownMessages`] is the messages the backend has handed to the model, kept by server id:
//! reacting to a message and pinning it need more than the model keeps.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use zalo_client::api::GroupMsg;

use zalo_client::Transport;
use zalo_client::api::pins::{
    GetFriendPins, GetGroupPins, INVALID_BOARD_VERSION, PIN_BOARD_FULL, PinEvent, PinFriendMessage,
    PinGroupMessage, ReorderGroupPins, Topic, TopicRef, UnpinFriendTopics, UnpinGroupTopic,
};
use zalo_client::api::unverified::{GroupReact, React, ReactTarget, Reaction};
use zalo_realtime::{ReactionEvent, ThreadKind};
use zalor_model::{ClientEvent, Command, ConvId, MsgId, PinnedMessage};

use super::{Live, map};

/// Reaction ids remembered to drop repeats (the 610/611 pulls re-deliver what 612 pushed).
const SEEN_REACTIONS: usize = 4_000;
/// How long a fetched group board answers a second reader on conversation open.
const BOARD_FRESH: Duration = Duration::from_secs(10);
/// `board/pin/list` answer "your data is up to date": nothing newer than the version sent.
const BOARD_UP_TO_DATE: i64 = 265;

/// One conversation's board as the server last described it.
#[derive(Clone, Debug, Default)]
pub struct Board {
    /// `boardVersion` (groups) or `version` (1-1).
    pub version: i64,
    /// Pinned message id → topic id.
    pub topics: HashMap<String, String>,
    /// Every pinned topic id (messages, notes, polls), for the group tools' pin flags.
    pub all_topics: Vec<String>,
    /// When the board was last fetched whole.
    pub fetched: Option<Instant>,
}

/// Pin boards and reaction de-duplication, per signed-in account.
#[derive(Default)]
pub struct Social {
    pub boards: HashMap<ConvId, Board>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
}

impl Social {
    /// Whether the reaction with this id was already applied; remembers it.
    pub fn seen_reaction(&mut self, id: &str) -> bool {
        if self.seen.contains(id) {
            return true;
        }
        self.seen.insert(id.to_owned());
        self.seen_order.push_back(id.to_owned());
        while self.seen_order.len() > SEEN_REACTIONS {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen.remove(&old);
            }
        }
        false
    }
}

/// Starts the task for a reaction or pin command.
pub fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: Command) {
    match command {
        Command::React { conv, msg, emoji } => {
            tokio::spawn(react(live, conv, msg, emoji));
        }
        Command::LoadPins { conv } => {
            tokio::spawn(open_pins(live, conv));
        }
        Command::Pin { conv, msg } => {
            tokio::spawn(pin(live, conv, msg));
        }
        Command::Unpin { conv, msg } => {
            tokio::spawn(unpin(live, conv, msg));
        }
        Command::PinToTop { conv, msg } => {
            tokio::spawn(pin_to_top(live, conv, msg));
        }
        _ => {}
    }
}

/// The answer to a reaction or pin command while signed out.
pub fn signed_out(command: Command) -> ClientEvent {
    let reason = zalor_ui::i18n::t("err.signed_out").to_owned();
    match command {
        Command::React { conv, msg, emoji } => ClientEvent::ReactionFailed {
            conv,
            msg,
            emoji,
            reason,
        },
        Command::Pin { conv, msg }
        | Command::Unpin { conv, msg }
        | Command::PinToTop { conv, msg } => ClientEvent::PinFailed { conv, msg, reason },
        Command::LoadPins { conv } => ClientEvent::PinsLoaded {
            conv,
            pins: Vec::new(),
        },
        _ => ClientEvent::Error { message: reason },
    }
}

// --- reactions ---------------------------------------------------------------------------------

/// Sends a reaction (`Some`) or takes the own reactions back (`None`). A failure rolls the
/// model's optimistic change back with `ReactionFailed`.
pub async fn react<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    msg: MsgId,
    emoji: Option<String>,
) {
    if let Err(reason) = send_reaction(&live, &conv, &msg, emoji.as_deref()).await {
        log::warn!("reaction in {conv} failed: {reason}");
        live.emit(ClientEvent::ReactionFailed {
            conv,
            msg,
            emoji,
            reason,
        });
    }
}

async fn send_reaction<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    msg: &MsgId,
    emoji: Option<&str>,
) -> Result<(), String> {
    let (thread, id) = map::parse_conv(conv).ok_or("unknown conversation")?;
    let m = live
        .known()
        .get(conv, msg.as_str())
        .cloned()
        .ok_or("the message's details are not loaded; reload the conversation and try again")?;
    let target = ReactTarget::for_message(&m).ok_or_else(|| {
        format!(
            "reactions to this kind of message ({}) are not supported yet",
            m.msg_type
        )
    })?;
    let reaction = match emoji {
        Some(e) => map::reaction_for(e).ok_or_else(|| format!("{e} is not a Zalo reaction"))?,
        None => Reaction::remove(),
    };
    let result = match thread {
        ThreadKind::Group => {
            let call = GroupReact {
                target,
                reaction,
                client_id: map::now().millis(),
                grid: id.to_owned(),
            };
            live.api.call_api_raw(&call, &live.codec).await
        }
        ThreadKind::User => {
            let call = React {
                target,
                reaction,
                client_id: map::now().millis(),
                toid: id.to_owned(),
            };
            live.api.call_api_raw(&call, &live.codec).await
        }
    };
    result.map(drop).map_err(|e| e.to_string())
}

/// A realtime reaction as model events (one per target message). Repeats are dropped.
pub fn reaction_events<T: Transport + 'static>(
    live: &Live<T>,
    r: &ReactionEvent,
) -> Vec<ClientEvent> {
    let action = r.msg_id.as_ref().map(|id| format!("{}:{id}", r.uid_from));
    if let Some(action) = &action
        && live.social().seen_reaction(action)
    {
        return Vec::new();
    }
    let conv = map::conv_id(r.thread, &r.thread_id);
    let user = map::sender(&r.uid_from, &live.uid);
    let emoji = map::reaction_emoji(&r.icon, r.r_type);
    let mut targets: Vec<String> = r
        .targets
        .iter()
        .filter_map(|t| t.global_msg_id.clone())
        .filter(|id| !id.is_empty() && id != "0")
        .collect();
    if targets.is_empty() && r.targets.is_empty() {
        targets.extend(r.msg_id.clone());
    }
    targets
        .into_iter()
        .map(|msg| ClientEvent::ReactionChanged {
            conv: conv.clone(),
            msg: MsgId::new(msg),
            user: user.clone(),
            emoji: emoji.clone(),
            action: action.clone(),
        })
        .collect()
}

// --- pins --------------------------------------------------------------------------------------

/// Records `topics` as `conv`'s board and returns them as pinned messages, newest pin first.
fn record_board<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    version: i64,
    topics: &[Topic],
) -> Vec<PinnedMessage> {
    let pins: Vec<(String, PinnedMessage)> = topics
        .iter()
        .filter_map(|t| Some((t.id.to_string(), map::pinned(t, &live.uid)?)))
        .collect();
    live.social().boards.insert(
        conv.clone(),
        Board {
            version,
            topics: pins
                .iter()
                .map(|(topic, p)| (p.msg.as_str().to_owned(), topic.clone()))
                .collect(),
            all_topics: topics.iter().map(|t| t.id.to_string()).collect(),
            fetched: Some(Instant::now()),
        },
    );
    pins.into_iter().map(|(_, p)| p).collect()
}

/// Fetches `conv`'s board. Returns the pins, or why not.
async fn fetch_board<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
) -> Result<Vec<PinnedMessage>, zalo_client::Error> {
    let Some((thread, id)) = map::parse_conv(conv) else {
        return Ok(Vec::new());
    };
    match thread {
        ThreadKind::Group => {
            match live.api.call_api(&GetGroupPins::new(id), &live.codec).await {
                Ok(r) => Ok(record_board(live, conv, r.board_version, &r.items)),
                // Version 0 is sent: the group's board has never held anything.
                Err(e)
                    if e.api_code().map(zalo_client::ApiCode::code) == Some(BOARD_UP_TO_DATE) =>
                {
                    Ok(record_board(live, conv, 0, &[]))
                }
                Err(e) => Err(e),
            }
        }
        ThreadKind::User => {
            let r = live
                .api
                .call_api(&GetFriendPins::new(id), &live.codec)
                .await?;
            Ok(record_board(live, conv, r.version, &r.data))
        }
    }
}

/// The pinned topic ids of group `conv` (messages, notes, polls). Fetches `board/pin/list` (and
/// answers `PinsLoaded` with it) unless a fetch finished within [`BOARD_FRESH`]; one fetch runs
/// at a time, so the group tools and the pinned messages asking together share it.
pub async fn group_pinned_topics<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
) -> Result<Vec<String>, zalo_client::Error> {
    let _one_at_a_time = live.pin_fetch.lock().await;
    let fresh = |live: &Live<T>| {
        live.social()
            .boards
            .get(conv)
            .filter(|b| b.fetched.is_some_and(|t| t.elapsed() < BOARD_FRESH))
            .map(|b| b.all_topics.clone())
    };
    if let Some(ids) = fresh(live) {
        return Ok(ids);
    }
    let pins = fetch_board(live, conv).await?;
    live.emit(ClientEvent::PinsLoaded {
        conv: conv.clone(),
        pins,
    });
    Ok(fresh(live).unwrap_or_default())
}

/// `LoadPins` (on conversation open): for a group, [`group_pinned_topics`], shared with the
/// group tools' load; for a 1-1 chat, the friend board.
async fn open_pins<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId) {
    if matches!(map::parse_conv(&conv), Some((ThreadKind::Group, _))) {
        if let Err(e) = group_pinned_topics(&live, &conv).await {
            log::warn!("cannot load the pinned messages of {conv}: {e}");
        }
    } else {
        load_pins(live, conv).await;
    }
}

/// The board, fetched now, as `PinsLoaded` (also after a pin change that needs a reload). A
/// failure is logged only: 1-1 boards are behind a server feature flag and may be refused for
/// an account.
pub async fn load_pins<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId) {
    match fetch_board(&live, &conv).await {
        Ok(pins) => {
            log::debug!("pins of {conv}: {}", pins.len());
            live.emit(ClientEvent::PinsLoaded { conv, pins });
        }
        Err(e) => log::warn!("cannot load the pinned messages of {conv}: {e}"),
    }
}

/// A user-facing reason for a failed pin call.
fn pin_error(e: &zalo_client::Error, pin: bool) -> String {
    let code = e.api_code().map(zalo_client::ApiCode::code);
    match code {
        Some(c) if PIN_BOARD_FULL.contains(&c) => zalor_ui::i18n::t("err.pins_full").to_owned(),
        _ if pin => zalor_ui::i18n::tf("err.pin", &[("e", &e.to_string())]),
        _ => zalor_ui::i18n::tf("err.unpin", &[("e", &e.to_string())]),
    }
}

/// `Pin`: creates the message topic and answers `PinAdded`, or `PinFailed`.
pub async fn pin<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId, msg: MsgId) {
    let fail = |reason: String| ClientEvent::PinFailed {
        conv: conv.clone(),
        msg: msg.clone(),
        reason,
    };
    let Some((thread, id)) = map::parse_conv(&conv) else {
        return live.emit(fail(zalor_ui::i18n::t("err.unknown_conv").to_owned()));
    };
    let Some(m) = live.known().get(&conv, msg.as_str()).cloned() else {
        return live.emit(fail(zalor_ui::i18n::t("err.pin_no_detail").to_owned()));
    };
    let created = match thread {
        ThreadKind::Group => live
            .api
            .call_api(&PinGroupMessage::new(id, &m, &live.uid), &live.codec)
            .await
            .map(|t| (t, None)),
        ThreadKind::User => {
            let version = live.social().boards.get(&conv).map_or(0, |b| b.version);
            live.api
                .call_api(
                    &PinFriendMessage::new(id, &m, &live.uid, version),
                    &live.codec,
                )
                .await
                .map(|r| (r.data, Some(r.version)))
        }
    };
    match created {
        Ok((topic, version)) => {
            let pin = map::pinned(&topic, &live.uid)
                .filter(|p| p.msg == msg)
                .unwrap_or_else(|| map::pinned_from_message(&m, &live.uid));
            {
                let mut social = live.social();
                let board = social.boards.entry(conv.clone()).or_default();
                if let Some(v) = version {
                    board.version = v;
                }
                if !topic.id.is_empty() {
                    board
                        .topics
                        .insert(msg.as_str().to_owned(), topic.id.to_string());
                }
            }
            live.emit(ClientEvent::PinAdded { conv, pin });
        }
        Err(e) => {
            log::warn!("pin in {conv} failed: {e}");
            live.emit(fail(pin_error(&e, true)));
        }
    }
}

/// The topic id and board version for unpinning `msg`, reloading the board when unknown.
async fn topic_for<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    msg: &MsgId,
    reload: bool,
) -> Option<(String, i64)> {
    let known = |live: &Live<T>| {
        live.social()
            .boards
            .get(conv)
            .and_then(|b| b.topics.get(msg.as_str()).map(|t| (t.clone(), b.version)))
    };
    if !reload && let Some(found) = known(live) {
        return Some(found);
    }
    match fetch_board(live, conv).await {
        Ok(pins) => live.emit(ClientEvent::PinsLoaded {
            conv: conv.clone(),
            pins,
        }),
        Err(e) => log::warn!("cannot reload the pinned messages of {conv}: {e}"),
    }
    known(live)
}

async fn unpin_call<T: Transport + 'static>(
    live: &Live<T>,
    thread: ThreadKind,
    id: &str,
    topic: &str,
    msg: &MsgId,
    version: i64,
) -> Result<(), zalo_client::Error> {
    let mut topic_ref = TopicRef::message(topic);
    // A poll or a note keeps its own topic type.
    if let Some((kind, _)) = zalor_model::topic_pin(msg) {
        topic_ref.topic_type = kind;
    }
    match thread {
        ThreadKind::Group => {
            let call = UnpinGroupTopic {
                grid: id.to_owned(),
                topic: topic_ref,
                board_version: version,
            };
            live.api.call_api_raw(&call, &live.codec).await.map(drop)
        }
        ThreadKind::User => {
            let call = UnpinFriendTopics {
                conversation_id: id.to_owned(),
                topics: vec![topic_ref],
                version,
                lang: "vi".to_owned(),
            };
            live.api.call_api_raw(&call, &live.codec).await.map(drop)
        }
    }
}

/// The board's topics with `first` moved to the front, the rest (messages, notes, polls) in
/// their order, as PC's "Pin to top" sends them.
fn top_first(topics: &[Topic], first: &str) -> Vec<TopicRef> {
    let mut refs: Vec<TopicRef> = topics
        .iter()
        .map(|t| TopicRef {
            topic_id: t.id.to_string(),
            topic_type: t.kind,
        })
        .collect();
    refs.sort_by_key(|r| r.topic_id != first);
    refs
}

/// `PinToTop`: reads the board, then saves it with `msg` first. A stale board version (267)
/// is retried once with a fresh board.
async fn pin_to_top<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId, msg: MsgId) {
    let fail = |reason: String| ClientEvent::PinFailed {
        conv: conv.clone(),
        msg: msg.clone(),
        reason,
    };
    let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) else {
        return live.emit(fail(zalor_ui::i18n::t("err.reorder_group_only").to_owned()));
    };
    let mut retried = false;
    loop {
        let board = live
            .api
            .call_api(&GetGroupPins::new(group), &live.codec)
            .await;
        let board = match board {
            Ok(board) => board,
            Err(e) => {
                return live.emit(fail(zalor_ui::i18n::tf(
                    "err.move_pin",
                    &[("e", &e.to_string())],
                )));
            }
        };
        let found = board.items.iter().find_map(|t| {
            let pin = map::pinned(t, &live.uid).filter(|p| p.msg == msg)?;
            Some((t.id.to_string(), pin))
        });
        let Some((topic, pin)) = found else {
            return live.emit(ClientEvent::PinRemoved { conv, msg });
        };
        let call = ReorderGroupPins {
            group_id: group.to_owned(),
            topics: top_first(&board.items, &topic),
            board_version: board.board_version,
        };
        match live.api.call_api_raw(&call, &live.codec).await {
            Ok(_) => {
                // The next reader of the board asks the server again.
                if let Some(cached) = live.social().boards.get_mut(&conv) {
                    cached.fetched = None;
                }
                return live.emit(ClientEvent::PinAdded { conv, pin });
            }
            Err(e)
                if !retried
                    && e.api_code().map(zalo_client::ApiCode::code)
                        == Some(INVALID_BOARD_VERSION) =>
            {
                retried = true;
            }
            Err(e) => {
                return live.emit(fail(zalor_ui::i18n::tf(
                    "err.move_pin",
                    &[("e", &e.to_string())],
                )));
            }
        }
    }
}

/// `Unpin`: answers `PinRemoved`, or `PinFailed`. A stale board version (267) reloads the board
/// and retries once, as PC does.
pub async fn unpin<T: Transport + 'static>(live: Arc<Live<T>>, conv: ConvId, msg: MsgId) {
    let fail = |reason: String| ClientEvent::PinFailed {
        conv: conv.clone(),
        msg: msg.clone(),
        reason,
    };
    let Some((thread, id)) = map::parse_conv(&conv) else {
        return live.emit(fail(zalor_ui::i18n::t("err.unknown_conv").to_owned()));
    };
    let mut reload = false;
    loop {
        let Some((topic, version)) = topic_for(&live, &conv, &msg, reload).await else {
            // Not on the board (any more): nothing to unpin.
            return live.emit(ClientEvent::PinRemoved { conv, msg });
        };
        match unpin_call(&live, thread, id, &topic, &msg, version).await {
            Ok(()) => {
                if let Some(board) = live.social().boards.get_mut(&conv) {
                    board.topics.remove(msg.as_str());
                }
                return live.emit(ClientEvent::PinRemoved { conv, msg });
            }
            Err(e)
                if !reload
                    && e.api_code().map(zalo_client::ApiCode::code)
                        == Some(INVALID_BOARD_VERSION) =>
            {
                reload = true;
            }
            Err(e) => {
                log::warn!("unpin in {conv} failed: {e}");
                return live.emit(fail(pin_error(&e, false)));
            }
        }
    }
}

fn kind(group: bool) -> ThreadKind {
    if group {
        ThreadKind::Group
    } else {
        ThreadKind::User
    }
}

/// The message pinned with `topic_id` on `board`, removed from it.
fn take_topic(board: &mut Board, topic_id: &str) -> Option<String> {
    let msg = board
        .topics
        .iter()
        .find(|(_, t)| t.as_str() == topic_id)
        .map(|(m, _)| m.clone())?;
    board.topics.remove(&msg);
    Some(msg)
}

/// What to do for a realtime pin change: model events now, and boards to reload.
pub fn pin_change<T: Transport + 'static>(
    live: &Live<T>,
    event: PinEvent,
) -> (Vec<ClientEvent>, Vec<ConvId>) {
    let mut social = live.social();
    match event {
        PinEvent::Pinned {
            group,
            thread,
            topic,
            dropped,
            version,
        } => {
            let conv = map::conv_id(kind(group), &thread);
            let mut events = Vec::new();
            let board = social.boards.entry(conv.clone()).or_default();
            if let Some(v) = version {
                board.version = v;
            }
            if let Some(msg) = dropped.and_then(|t| take_topic(board, &t)) {
                events.push(ClientEvent::PinRemoved {
                    conv: conv.clone(),
                    msg: MsgId::new(msg),
                });
            }
            // Reminders are not shown.
            if let Some(pin) = map::pinned(&topic, &live.uid) {
                board
                    .topics
                    .insert(pin.msg.as_str().to_owned(), topic.id.to_string());
                events.push(ClientEvent::PinAdded { conv, pin });
            }
            (events, Vec::new())
        }
        PinEvent::Unpinned {
            group,
            thread,
            topic_ids,
            version,
        } => {
            let conv = map::conv_id(kind(group), &thread);
            let loaded = social.boards.contains_key(&conv);
            let board = social.boards.entry(conv.clone()).or_default();
            if let Some(v) = version {
                board.version = v;
            }
            let mut events = Vec::new();
            let mut unknown = false;
            for topic in topic_ids {
                match take_topic(board, &topic) {
                    Some(msg) => events.push(ClientEvent::PinRemoved {
                        conv: conv.clone(),
                        msg: MsgId::new(msg),
                    }),
                    None => unknown = true,
                }
            }
            // A topic this client never saw (a note, or a pin from before the board was
            // loaded): reload boards the model already asked for.
            let reload = if unknown && loaded {
                vec![conv]
            } else {
                Vec::new()
            };
            (events, reload)
        }
        PinEvent::Reload { group, threads } => {
            let reload = if threads.is_empty() {
                social
                    .boards
                    .keys()
                    .filter(|c| map::parse_conv(c).is_some_and(|(k, _)| k == kind(group)))
                    .cloned()
                    .collect()
            } else {
                threads
                    .iter()
                    .map(|t| map::conv_id(kind(group), t))
                    .filter(|c| social.boards.contains_key(c))
                    .collect()
            };
            (Vec::new(), reload)
        }
    }
}

/// Messages kept. A full history page is 50; this covers many open conversations.
pub const CAPACITY: usize = 20_000;

#[derive(Default)]
pub struct KnownMessages {
    by_id: HashMap<(ConvId, String), GroupMsg>,
    order: VecDeque<(ConvId, String)>,
}

impl KnownMessages {
    /// Remembers `m` (by its `msgId`) as a message of `conv`. Messages without an id are
    /// skipped; a known id is replaced.
    pub fn insert(&mut self, conv: &ConvId, m: &GroupMsg) {
        let id = m.msg_id.to_string();
        if id.is_empty() || id == "0" {
            return;
        }
        let key = (conv.clone(), id);
        if self.by_id.insert(key.clone(), m.clone()).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > CAPACITY {
            if let Some(old) = self.order.pop_front() {
                self.by_id.remove(&old);
            }
        }
    }

    pub fn get(&self, conv: &ConvId, msg_id: &str) -> Option<&GroupMsg> {
        self.by_id.get(&(conv.clone(), msg_id.to_owned()))
    }

    /// The `msgId` this device knows for a message of `conv` that another device names by
    /// `global` (its `msgId` here, or the `realMsgId` an E2EE copy carries) or by its
    /// `cliMsgId` (`client`). `None` when nothing matches.
    pub fn local_id(&self, conv: &ConvId, global: &str, client: Option<&str>) -> Option<String> {
        if self.get(conv, global).is_some() {
            return Some(global.to_owned());
        }
        let in_conv = || self.by_id.iter().filter(|((c, _), _)| c == conv);
        in_conv()
            .find(|(_, m)| m.real_msg_id.as_str() == global)
            .or_else(|| {
                let client = client.filter(|c| !c.is_empty() && *c != "0")?;
                in_conv().find(|(_, m)| m.cli_msg_id.as_str() == client)
            })
            .map(|((_, id), _)| id.clone())
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_id.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str) -> GroupMsg {
        GroupMsg {
            msg_id: id.into(),
            ..GroupMsg::default()
        }
    }

    #[test]
    fn keeps_the_newest_and_skips_unacked() {
        let mut k = KnownMessages::default();
        let c = ConvId::new("g:1");
        k.insert(&c, &msg("0"));
        assert_eq!(k.len(), 0);
        for i in 1..=CAPACITY + 5 {
            k.insert(&c, &msg(&i.to_string()));
        }
        assert_eq!(k.len(), CAPACITY);
        assert!(k.get(&c, "1").is_none());
        assert!(k.get(&c, &(CAPACITY + 5).to_string()).is_some());
        assert!(k.get(&ConvId::new("u:1"), "10").is_none());
    }

    #[test]
    fn another_devices_ids_find_this_devices_copy() {
        let mut k = KnownMessages::default();
        let conv = ConvId::new("u:5");
        k.insert(
            &conv,
            &GroupMsg {
                msg_id: "901".into(),
                real_msg_id: "900".into(),
                cli_msg_id: "7".into(),
                ..GroupMsg::default()
            },
        );
        assert_eq!(k.local_id(&conv, "901", None).as_deref(), Some("901"));
        assert_eq!(k.local_id(&conv, "900", None).as_deref(), Some("901"));
        assert_eq!(k.local_id(&conv, "1", Some("7")).as_deref(), Some("901"));
        assert_eq!(k.local_id(&conv, "1", Some("8")), None);
        assert_eq!(k.local_id(&ConvId::new("u:6"), "900", None), None);
    }
}
