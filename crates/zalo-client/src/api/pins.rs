//! Pinned messages ("pin topics"): the board under a chat's header.
//!
//! **Not captured.** Paths, command ids and domains come from `endpoints_table.rs`; the methods,
//! parameter names and orders, constants and event shapes from the official Zalo PC bundle
//! (`docs/re/reactions-and-pins.md` §2, which marks each fact seen in the code or inferred).
//! Behind the `unverified-api` feature like the rest of [`super::unverified`].
//!
//! A pinned message is a board *topic* of type [`TOPIC_MESSAGE`] whose `params` (a JSON string)
//! describe the message: `client_msg_id, global_msg_id, senderUid, senderName`, then
//! type-specific keys, then `msg_type` ([`TopicParams`]).
//!
//! - Groups use the `group_board` domain: list `GET /api/board/pin/list`, pin
//!   `POST /api/board/topic/createv2` (creates the topic pinned), unpin `GET /api/board/unpinv2`.
//!   The board has a version (`boardVersion`) that unpin sends back.
//! - 1-1 chats use `friend_board`: `GET /api/friendboard/{list,create,multi_unpin}` with a
//!   `version`. PC gates them behind a server feature flag (`pin_topic_one_on_one`), so the server
//!   may refuse them for some accounts.
//! - Realtime: group controls (`act_type` `group`) `new_pin_topic` / `unpin_topic` /
//!   `update_pin_topic` / `reorder_pin_topic`; 1-1 controls (`act_type` `fr`) `pin_create` /
//!   `pin_unpin` / `pin_reorder` / `pin_force_sync` ([`pin_event`]).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ApiCall;
use super::models::GroupMsg;
use super::types::{IntOrStr, JsonString, NumStr};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// Topic type of a pinned message (PC `MSG_TOPIC`; text 0, link 1, poll 3, reminder 4).
pub const TOPIC_MESSAGE: i64 = 2;
/// `color` PC sends when the server settings have no `group.topic_colors` (0xFF000000).
pub const DEFAULT_TOPIC_COLOR: i64 = -16_777_216;
/// Pins a group keeps when the server does not say (`group_topics.pin_limit`).
pub const GROUP_PIN_LIMIT: i64 = 10;
/// Pins a 1-1 chat keeps (PC's `PIN_LIMIT_MODAL`).
pub const ONE_TO_ONE_PIN_LIMIT: i64 = 3;
/// `error_code` 267: the board changed since `boardVersion`; PC reloads the list and retries.
pub const INVALID_BOARD_VERSION: i64 = 267;
/// `error_code` 268 / 287: the board is full.
pub const PIN_BOARD_FULL: [i64; 2] = [268, 287];

/// PC's client message types used in topic `params.msg_type` (`CLI_MSG_TYPE_*`). These differ
/// from the reaction `msgType` codes.
pub mod cli_msg_type {
    pub const TEXT: i64 = 1;
    pub const VOICE: i64 = 31;
    pub const PHOTO: i64 = 32;
    pub const STICKER: i64 = 36;
    pub const DOODLE: i64 = 37;
    pub const CONTACT: i64 = 38;
    pub const LINK: i64 = 40;
    pub const LOCATION: i64 = 43;
    pub const VIDEO: i64 = 44;
    pub const FILE: i64 = 46;
    pub const GIF: i64 = 49;
}

/// A board topic (`items[]` of the pin list, `data` of create, `topic` of realtime events).
/// Keys from what PC reads: `id, type, params, emoji, color, startTime, duration, creatorId,
/// editorId, createTime, editTime, action`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Topic {
    /// `id` (`topicId` in some events).
    #[serde(alias = "topicId")]
    pub id: NumStr,
    /// `type` (`topicType` in some events); [`TOPIC_MESSAGE`] for a pinned message.
    #[serde(rename = "type", alias = "topicType")]
    pub kind: i64,
    /// A JSON string on the wire (parsed leniently from an object too).
    pub params: Option<JsonString<TopicParams>>,
    pub emoji: String,
    pub color: IntOrStr,
    #[serde(alias = "creator")]
    pub creator_id: NumStr,
    #[serde(alias = "editor")]
    pub editor_id: NumStr,
    pub create_time: IntOrStr,
    pub edit_time: IntOrStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct Topic { kind });

impl Topic {
    /// Whether this is a pinned message with a message id.
    pub fn is_message(&self) -> bool {
        self.kind == TOPIC_MESSAGE
            && self
                .params
                .as_ref()
                .is_some_and(|p| !p.global_msg_id.is_empty() && p.global_msg_id.as_str() != "0")
    }
}

/// A pinned message's description (`getTopicDataFromMessage`). Key order on the wire: the four
/// ids, then type-specific keys, then `msg_type` (see [`TopicParams::to_params`]).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopicParams {
    pub client_msg_id: NumStr,
    pub global_msg_id: NumStr,
    #[serde(rename = "senderUid")]
    pub sender_uid: NumStr,
    #[serde(rename = "senderName")]
    pub sender_name: String,
    /// The text, a caption or a file name.
    pub title: String,
    /// A picture's or video's thumbnail URL.
    pub thumb: String,
    pub href: String,
    /// [`cli_msg_type`].
    pub msg_type: IntOrStr,
    /// File params, the sticker, ... (kept as given).
    pub extra: Option<Value>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct TopicParams {}
);

impl TopicParams {
    /// The params PC builds to pin `m` (a message in the `groupMsgs[]` shape). `self_uid`
    /// replaces a `"0"` sender. Returns the params and the topic `emoji`.
    pub fn for_message(m: &GroupMsg, self_uid: &str) -> (Self, &'static str) {
        use cli_msg_type as t;
        let s = |k: &str| {
            m.content
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let sender = match m.uid_from.as_str() {
            "0" | "" => self_uid.to_owned(),
            uid => uid.to_owned(),
        };
        let mut p = Self {
            client_msg_id: m.cli_msg_id.clone(),
            global_msg_id: m.msg_id.clone(),
            sender_uid: NumStr::new(sender),
            sender_name: m.d_name.clone(),
            ..Self::default()
        };
        let thumb = || {
            ["thumb", "thumbUrl", "normalUrl", "href", "oriUrl"]
                .iter()
                .map(|k| s(k))
                .find(|v| !v.is_empty())
                .unwrap_or_default()
        };
        let (kind, emoji) = match m.msg_type.as_str() {
            "webchat" => {
                p.title = m.text().map_or_else(|| s("title"), str::to_owned);
                (t::TEXT, "\u{1F4CC}")
            }
            "chat.photo" => {
                p.thumb = thumb();
                p.title = s("title");
                (t::PHOTO, "\u{1F304}")
            }
            "chat.gif" => {
                p.thumb = thumb();
                (t::GIF, "\u{1F304}")
            }
            "chat.doodle" => {
                p.thumb = thumb();
                (t::DOODLE, "\u{1F304}")
            }
            "chat.video.msg" => {
                p.thumb = thumb();
                p.title = s("title");
                (t::VIDEO, "\u{1F3A5}")
            }
            "chat.sticker" => {
                p.extra = Some(m.content.clone());
                (t::STICKER, "\u{1F4CE}")
            }
            "share.file" => {
                p.title = s("title");
                p.extra = m.content.get("params").cloned();
                (t::FILE, "\u{1F4CE}")
            }
            "chat.voice" => (t::VOICE, "\u{1F4CE}"),
            "chat.location.new" => {
                p.title = s("desc");
                (t::LOCATION, "\u{1F4CD}")
            }
            "chat.recommended" | "chat.link" => {
                p.title = s("title");
                p.href = s("href");
                p.thumb = s("thumb");
                (t::CONTACT, "\u{1F517}")
            }
            _ => {
                p.title = m.text().map_or_else(|| s("title"), str::to_owned);
                (t::TEXT, "\u{1F4CC}")
            }
        };
        p.msg_type = IntOrStr::Int(kind);
        p.drop_media_keys();
        (p, emoji)
    }

    /// A media URL of an end-to-end encrypted message carries the key that opens the file
    /// (`?e2esession=`). A pin goes to the server unencrypted, so such a URL is left out: the
    /// pin then has no picture.
    fn drop_media_keys(&mut self) {
        const KEY: &str = "e2esession=";
        for url in [&mut self.thumb, &mut self.href] {
            if url.contains(KEY) {
                url.clear();
            }
        }
        if self
            .extra
            .as_ref()
            .is_some_and(|v| v.to_string().contains(KEY))
        {
            self.extra = None;
        }
    }

    /// The `params` object in PC's key order: the ids, the type's keys, `msg_type`.
    pub fn to_params(&self) -> Params {
        let mut out = Params::new()
            .with("client_msg_id", self.client_msg_id.as_str())
            .with("global_msg_id", self.global_msg_id.as_str())
            .with("senderUid", self.sender_uid.as_str())
            .with("senderName", self.sender_name.as_str());
        let kind = self.msg_type.as_i64().unwrap_or(cli_msg_type::TEXT);
        let thumb_first = matches!(
            kind,
            cli_msg_type::PHOTO | cli_msg_type::GIF | cli_msg_type::DOODLE
        );
        if thumb_first && !self.thumb.is_empty() {
            out = out.with("thumb", self.thumb.as_str());
        }
        if kind == cli_msg_type::VIDEO {
            out = out.with("msg_type", kind);
            if !self.thumb.is_empty() {
                out = out.with("thumb", self.thumb.as_str());
            }
        }
        if !self.title.is_empty() || matches!(kind, cli_msg_type::TEXT | cli_msg_type::FILE) {
            out = out.with("title", self.title.as_str());
        }
        if !self.href.is_empty() {
            out = out.with("href", self.href.as_str());
        }
        if !thumb_first && kind != cli_msg_type::VIDEO && !self.thumb.is_empty() {
            out = out.with("thumb", self.thumb.as_str());
        }
        if let Some(extra) = &self.extra {
            out = out.with("extra", extra.clone());
        }
        if kind != cli_msg_type::VIDEO {
            out = out.with("msg_type", kind);
        }
        out
    }
}

/// `{topicId, topicType}`: a topic reference for unpin and reorder.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TopicRef {
    #[serde(rename = "topicId")]
    pub topic_id: String,
    #[serde(rename = "topicType")]
    pub topic_type: i64,
}

zalo_redact::redacted_debug!(struct TopicRef { topic_type });

impl TopicRef {
    /// A pinned message's topic.
    pub fn message(topic_id: impl Into<String>) -> Self {
        Self {
            topic_id: topic_id.into(),
            topic_type: TOPIC_MESSAGE,
        }
    }
}

// --- groups ----------------------------------------------------------------------------------

#[doc = "UNVERIFIED: from endpoints table / PC bundle"]
///
/// `GET {group_board}/api/board/pin/list` (12001): a group's pinned topics.
/// Params (PC): `groupId` (no `g` prefix), `boardVersion` (the last known one, 0 at first),
/// `imei`. Answers [`GroupPins`].
#[derive(Clone, PartialEq, Eq)]
pub struct GetGroupPins {
    pub group_id: String,
    pub board_version: i64,
}

zalo_redact::redacted_debug!(struct GetGroupPins { board_version });

impl GetGroupPins {
    pub fn new(group_id: impl Into<String>) -> Self {
        Self {
            group_id: group_id.into(),
            board_version: 0,
        }
    }
}

impl ApiCall for GetGroupPins {
    const COMMAND_ID: u32 = 12001;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/pin/list";
    const METHOD: Method = Method::Get;
    type Response = GroupPins;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("groupId", self.group_id.as_str())
                .with("boardVersion", self.board_version)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `pin/list` data: `{items, boardVersion, pinLimit}`. `items` mixes pinned messages with
/// notes, polls and reminders; see [`Topic::is_message`].
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupPins {
    pub items: Vec<Topic>,
    pub board_version: i64,
    pub pin_limit: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct GroupPins { board_version, pin_limit });

#[doc = "UNVERIFIED: from endpoints table / PC bundle"]
///
/// `POST {group_board}/api/board/topic/createv2` (12007): pins a message by creating a message
/// topic. Params (PC `createGroupTopicv2`, in this order): `grid, type (2), color, emoji,
/// startTime (-1), duration (-1), params: json<TopicParams>, repeat (0), imei, pinAct (1)`
/// (`src` is undefined for a message pin, so PC sends none). Answers the new [`Topic`].
#[derive(Clone, PartialEq)]
pub struct PinGroupMessage {
    pub grid: String,
    pub params: TopicParams,
    pub emoji: String,
    pub color: i64,
}

zalo_redact::redacted_debug!(struct PinGroupMessage { color });

impl PinGroupMessage {
    /// Pins `m` in group `grid`.
    pub fn new(grid: impl Into<String>, m: &GroupMsg, self_uid: &str) -> Self {
        let (params, emoji) = TopicParams::for_message(m, self_uid);
        Self {
            grid: grid.into(),
            params,
            emoji: emoji.to_owned(),
            color: DEFAULT_TOPIC_COLOR,
        }
    }
}

impl ApiCall for PinGroupMessage {
    const COMMAND_ID: u32 = 12007;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/topic/createv2";
    const METHOD: Method = Method::Post;
    type Response = Topic;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("type", TOPIC_MESSAGE)
                .with("color", self.color)
                .with("emoji", self.emoji.as_str())
                .with("startTime", -1)
                .with("duration", -1)
                .with("params", self.params.to_params().to_json())
                .with("repeat", 0)
                .with("imei", info.imei.as_str())
                .with("pinAct", 1),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / PC bundle"]
///
/// `GET {group_board}/api/board/unpinv2` (12005): unpins one topic. Params (PC, in this order):
/// `grid, imei, topic: {topicId, topicType}, boardVersion`. PC does not read the answer.
#[derive(Clone, PartialEq, Eq)]
pub struct UnpinGroupTopic {
    pub grid: String,
    pub topic: TopicRef,
    pub board_version: i64,
}

zalo_redact::redacted_debug!(struct UnpinGroupTopic { board_version });

impl ApiCall for UnpinGroupTopic {
    const COMMAND_ID: u32 = 12005;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/unpinv2";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("imei", info.imei.as_str())
                .with_ordered("topic", &self.topic)
                .with("boardVersion", self.board_version),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / PC bundle"]
///
/// `POST {group_board}/api/board/pin/update` (12002): sets the order of a group's pinned
/// topics. Params (PC `reorderPinTopic`, in this order): `groupId` (no `g` prefix), `topics`
/// (every pinned topic as `{topicId, topicType}`, first one on top), `boardVersion`.
#[derive(Clone, PartialEq, Eq)]
pub struct ReorderGroupPins {
    pub group_id: String,
    pub topics: Vec<TopicRef>,
    pub board_version: i64,
}

zalo_redact::redacted_debug!(struct ReorderGroupPins { board_version });

impl ApiCall for ReorderGroupPins {
    const COMMAND_ID: u32 = 12002;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/pin/update";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("groupId", self.group_id.as_str())
                .with_ordered("topics", &self.topics)
                .with("boardVersion", self.board_version),
        )
    }
}

// --- 1-1 -------------------------------------------------------------------------------------

#[doc = "UNVERIFIED: from endpoints table / PC bundle"]
///
/// `GET {friend_board}/api/friendboard/list` (12065): a 1-1 chat's pinned topics.
/// Params (PC): `conversationId` (the peer's uid), `version` (0 at first). Answers
/// [`FriendPins`].
#[derive(Clone, PartialEq, Eq)]
pub struct GetFriendPins {
    pub conversation_id: String,
    pub version: i64,
}

zalo_redact::redacted_debug!(struct GetFriendPins { version });

impl GetFriendPins {
    pub fn new(peer: impl Into<String>) -> Self {
        Self {
            conversation_id: peer.into(),
            version: 0,
        }
    }
}

impl ApiCall for GetFriendPins {
    const COMMAND_ID: u32 = 12065;
    const DOMAIN: DomainType = DomainType::FriendBoard;
    const PATH: &'static str = "/api/friendboard/list";
    const METHOD: Method = Method::Get;
    type Response = FriendPins;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("conversationId", self.conversation_id.as_str())
                .with("version", self.version),
        )
    }
}

/// `friendboard/list` data: `{data: [topic], version}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FriendPins {
    pub data: Vec<Topic>,
    pub version: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct FriendPins { version });

/// `friendboard/create` data: `{data: topic, version}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FriendPinCreated {
    pub data: Topic,
    pub version: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct FriendPinCreated { version });

/// The `topic` object of `friendboard/create`, in PC's order: `color, duration, emoji, params
/// (a JSON string), repeat, startTime, type, src (-1), pinAct (1)`.
#[derive(Clone, PartialEq, Serialize)]
struct FriendTopic {
    color: i64,
    duration: i64,
    emoji: String,
    params: String,
    repeat: i64,
    #[serde(rename = "startTime")]
    start_time: i64,
    #[serde(rename = "type")]
    kind: i64,
    src: i64,
    #[serde(rename = "pinAct")]
    pin_act: i64,
}

zalo_redact::redacted_debug!(struct FriendTopic { color, duration, repeat, start_time, kind, src, pin_act });

#[doc = "UNVERIFIED: from endpoints table / PC bundle"]
///
/// `GET {friend_board}/api/friendboard/create` (12067): pins a message in a 1-1 chat.
/// Params (PC): `conversationId, topic: {color, duration, emoji, params, repeat, startTime,
/// type, src, pinAct}, version, lang` (`"vi"` or `"en"`). Answers [`FriendPinCreated`].
#[derive(Clone, PartialEq)]
pub struct PinFriendMessage {
    pub conversation_id: String,
    pub params: TopicParams,
    pub emoji: String,
    pub color: i64,
    pub version: i64,
    pub lang: String,
}

zalo_redact::redacted_debug!(struct PinFriendMessage { color, version });

impl PinFriendMessage {
    /// Pins `m` in the 1-1 chat with `peer`.
    pub fn new(peer: impl Into<String>, m: &GroupMsg, self_uid: &str, version: i64) -> Self {
        let (params, emoji) = TopicParams::for_message(m, self_uid);
        Self {
            conversation_id: peer.into(),
            params,
            emoji: emoji.to_owned(),
            color: DEFAULT_TOPIC_COLOR,
            version,
            lang: "vi".to_owned(),
        }
    }
}

impl ApiCall for PinFriendMessage {
    const COMMAND_ID: u32 = 12067;
    const DOMAIN: DomainType = DomainType::FriendBoard;
    const PATH: &'static str = "/api/friendboard/create";
    const METHOD: Method = Method::Get;
    type Response = FriendPinCreated;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let topic = FriendTopic {
            color: self.color,
            duration: -1,
            emoji: self.emoji.clone(),
            params: self.params.to_params().to_json(),
            repeat: 0,
            start_time: -1,
            kind: TOPIC_MESSAGE,
            src: -1,
            pin_act: 1,
        };
        Some(
            Params::new()
                .with("conversationId", self.conversation_id.as_str())
                .with_ordered("topic", &topic)
                .with("version", self.version)
                .with("lang", self.lang.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / PC bundle"]
///
/// `GET {friend_board}/api/friendboard/multi_unpin` (12069): unpins topics of a 1-1 chat.
/// Params (PC): `conversationId, topics: [{topicId, topicType}], version, lang`.
#[derive(Clone, PartialEq, Eq)]
pub struct UnpinFriendTopics {
    pub conversation_id: String,
    pub topics: Vec<TopicRef>,
    pub version: i64,
    pub lang: String,
}

zalo_redact::redacted_debug!(struct UnpinFriendTopics { version });

impl ApiCall for UnpinFriendTopics {
    const COMMAND_ID: u32 = 12069;
    const DOMAIN: DomainType = DomainType::FriendBoard;
    const PATH: &'static str = "/api/friendboard/multi_unpin";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("conversationId", self.conversation_id.as_str())
                .with_ordered("topics", &self.topics)
                .with("version", self.version)
                .with("lang", self.lang.as_str()),
        )
    }
}

// --- realtime --------------------------------------------------------------------------------

/// A pin change from a realtime control.
#[derive(Clone, PartialEq)]
pub enum PinEvent {
    /// A topic was pinned in `thread` (a group id, or the peer's uid for 1-1).
    Pinned {
        group: bool,
        thread: String,
        topic: Box<Topic>,
        /// A topic pushed off the board to make room (`oldTopic`), if any.
        dropped: Option<String>,
        version: Option<i64>,
    },
    /// The topics `topic_ids` were unpinned.
    Unpinned {
        group: bool,
        thread: String,
        topic_ids: Vec<String>,
        version: Option<i64>,
    },
    /// The board changed in a way that needs a reload (reorder, update, force sync). An empty
    /// `threads` means every board of that kind is stale.
    Reload { group: bool, threads: Vec<String> },
}

zalo_redact::redacted_debug!(
    enum PinEvent {
        Pinned,
        Unpinned,
        Reload,
    }
);

fn str_id(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// `{id|topicId}` of a topic reference.
fn topic_id(v: &Value) -> Option<String> {
    str_id(v.get("id")).or_else(|| str_id(v.get("topicId")))
}

fn parse_topic(v: &Value) -> Option<Topic> {
    let v = match v {
        Value::String(s) => serde_json::from_str(s).ok()?,
        other => other.clone(),
    };
    super::from_value_lenient(v).ok()
}

/// The pin change a control describes (`act_type`, `act` and its parsed `data`), if any.
pub fn pin_event(act_type: &str, act: &str, data: &Value) -> Option<PinEvent> {
    let group = match act_type {
        "group" => true,
        "fr" => false,
        _ => return None,
    };
    let thread = if group {
        str_id(data.get("groupId")).or_else(|| str_id(data.get("group_id")))
    } else {
        str_id(data.get("conversationId"))
    };
    let version = if group {
        int(data.get("boardVersion"))
    } else {
        int(data.get("version"))
    };
    match (group, act) {
        (true, "new_pin_topic") | (false, "pin_create") => {
            let topic = parse_topic(data.get("topic")?)?;
            Some(PinEvent::Pinned {
                group,
                thread: thread?,
                topic: Box::new(topic),
                dropped: data.get("oldTopic").and_then(topic_id),
                version,
            })
        }
        (true, "unpin_topic") | (false, "pin_unpin") => {
            let mut topic_ids: Vec<String> =
                data.get("topic").and_then(topic_id).into_iter().collect();
            topic_ids.extend(
                data.get("topics")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(topic_id),
            );
            Some(PinEvent::Unpinned {
                group,
                thread: thread?,
                topic_ids,
                version,
            })
        }
        (true, "update_pin_topic" | "reorder_pin_topic" | "force_sync")
        | (false, "pin_reorder") => Some(PinEvent::Reload {
            group,
            threads: thread.into_iter().collect(),
        }),
        (false, "pin_force_sync") => {
            let mut threads: Vec<String> = data
                .get("conversationIds")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| str_id(Some(v)))
                .collect();
            threads.extend(thread);
            Some(PinEvent::Reload { group, threads })
        }
        _ => None,
    }
}
