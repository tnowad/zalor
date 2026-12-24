//! Group tools: polls (bình chọn), reminders (nhắc hẹn) and board notes
//! (ghi chú) — `docs/re/group-tools.md`.
//!
//! Domains, paths and command ids are from `endpoints_table.rs`. Request
//! key names and **key order** were read from the official Zalo PC bundle
//! (`docs/re/group-tools.md` §1, reimplemented, nothing copied), and cross-checked
//! against zca-js@7d514b9c1b761521d5763a391858efe64b291430
//! (`src/apis/createPoll.ts`, `votePoll.ts`, `createReminder.ts`,
//! `createNote.ts`, `getListBoard.ts`, ...; MIT, Copyright (c) 2024 - 2025
//! RFS-ADRENO, truong9c2208, `JustKemForFun`).
//!
//! Seen on the wire: [`ListGroupReminders`] and [`ListPinTopics`] (capture
//! `web-1`), and the four list calls with their response keys in a read-only
//! live check (`docs/re/group-tools.md` §7). Everything that changes state is
//! **unverified**: the shapes are what PC builds, but none was sent by zalor.
//! Response types are lenient (`#[serde(default)]`, unknown keys kept in
//! `extra`).
//!
//! The pinned-messages board (`board/pin/*`, topic type
//! [`TOPIC_MSG`]) belongs to the pinned-messages feature; [`PinTopic`],
//! [`UnpinTopic`] and [`ListPinTopics`] are here only so a note or a poll can
//! be pinned to and listed on that board. See `docs/re/group-tools.md` §5.

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ApiCall;
use super::types::{JsonString, NumStr};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

// ---- constants ---------------------------------------------------------------------------------

/// Board topic types (PC `TEXT_TOPIC` .. `REMINDER_TOPIC`).
pub const TOPIC_TEXT: i64 = 0;
pub const TOPIC_LINK: i64 = 1;
pub const TOPIC_MSG: i64 = 2;
pub const TOPIC_POLL: i64 = 3;
pub const TOPIC_REMINDER: i64 = 4;

/// `boardType` of `board/list` items (zca-js `BoardType`).
pub const BOARD_NOTE: i64 = 1;
pub const BOARD_PINNED_MSG: i64 = 2;
pub const BOARD_POLL: i64 = 3;

/// `board_type` asked for by `board/list` (all) and the reminder lists.
pub const BOARD_TYPE_ALL: i64 = 0;
pub const BOARD_TYPE_REMINDER: i64 = 1;

/// `src` of a creation from the chat bar / toolbar (PC `CREATE_POLL_SRC_CHAT_BAR`).
pub const SRC_CHAT_BAR: i64 = 1;
/// `src` of a creation from the group board (PC `CREATE_POLL_SRC_GROUP_BOARD`).
pub const SRC_GROUP_BOARD: i64 = 2;

/// `color` PC sends when none is chosen (opaque black, ARGB as a signed int).
pub const DEFAULT_COLOR: i64 = -16_777_216;
/// `color` PC's reminder form sends (zca-js too).
pub const REMINDER_COLOR: i64 = -16_245_706;
/// `startTime` / `duration` of a topic without a time (a note).
pub const NO_TIME: i64 = -1;

/// `pinAct` on create: 0 do not pin, 1 pin. On update: 1 pin, 2 leave as is
/// (PC `needPin ? 1 : 2`).
pub const PIN_NONE: i64 = 0;
pub const PIN_YES: i64 = 1;
pub const PIN_KEEP: i64 = 2;

/// `type` of `topic/updateEventResponse` (PC `EVENT_STATUS`).
pub const EVENT_NONE: i64 = 0;
pub const EVENT_ACCEPT: i64 = 1;
pub const EVENT_REJECT: i64 = 2;

/// `repeat` of a reminder (PC `REPEAT_*`). 4 (`REPEAT_CUSTOM`) comes with a
/// `repeatRule` that zalor does not build.
pub const REPEAT_NONE: i64 = 0;
pub const REPEAT_DAILY: i64 = 1;
pub const REPEAT_WEEKLY: i64 = 2;
pub const REPEAT_MONTHLY: i64 = 3;
pub const REPEAT_CUSTOM: i64 = 4;

/// `error_code` `board/listReminder` answers when the list is empty (capture
/// `web-1`: `error_code -1`, `data "[]"`).
pub const EMPTY_LIST: i64 = -1;

/// Whether `err` is the "empty list" answer of the reminder lists.
pub fn is_empty_list(err: &crate::Error) -> bool {
    err.api_code().map(crate::ApiCode::code) == Some(EMPTY_LIST)
}

// ---- lenient field helpers ---------------------------------------------------------------------

/// A bool that may come as `true`/`false`, `0`/`1` or `"0"`/`"1"`.
fn lenient_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        Value::String(s) => matches!(s.as_str(), "1" | "true"),
        _ => false,
    })
}

/// An integer that may come as a number or a decimal string.
fn lenient_i64<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    match Value::deserialize(d)? {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .ok_or_else(|| de::Error::custom("integer out of range")),
        Value::String(s) if s.is_empty() => Ok(0),
        Value::String(s) => s.parse().map_err(de::Error::custom),
        Value::Bool(b) => Ok(i64::from(b)),
        _ => Ok(0),
    }
}

// ---- polls -------------------------------------------------------------------------------------

/// The settings of a new poll, in the order PC's creation dialog builds them.
#[allow(clippy::struct_excessive_bools, reason = "independent wire flags")]
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PollSettings {
    pub question: String,
    pub options: Vec<String>,
    pub allow_multi_choices: bool,
    pub allow_add_new_option: bool,
    /// Results hidden until the user voted (`is_hide_vote_preview`).
    pub hide_vote_preview: bool,
    pub is_anonymous: bool,
    /// Deadline in ms since the epoch; 0 = none.
    pub expired_time: i64,
    /// Pin the poll to the top of the chat (`pinAct` true).
    pub pin: bool,
}

zalo_redact::redacted_debug!(struct PollSettings { allow_multi_choices, allow_add_new_option, hide_vote_preview, is_anonymous, expired_time });

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_poll}/api/poll/create` (12080): a poll in a group.
/// Params (PC poll v3 `createPollRequestData`, spread after `group_id`):
/// `group_id, question, options, expired_time, pinAct (bool),
/// allow_multi_choices, allow_add_new_option, is_hide_vote_preview,
/// is_anonymous, poll_type, src, imei`. PC pins the poll with a separate
/// [`PinTopic`] after the create succeeds when `pinAct` is set.
#[derive(Clone, PartialEq, Eq)]
pub struct CreatePoll {
    pub group_id: String,
    pub settings: PollSettings,
    /// [`SRC_CHAT_BAR`] from the toolbar.
    pub src: i64,
}

zalo_redact::redacted_debug!(struct CreatePoll { src });

impl CreatePoll {
    pub fn new(group_id: impl Into<String>, settings: PollSettings) -> Self {
        Self {
            group_id: group_id.into(),
            settings,
            src: SRC_CHAT_BAR,
        }
    }
}

impl ApiCall for CreatePoll {
    const COMMAND_ID: u32 = 12080;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/create";
    const METHOD: Method = Method::Post;
    type Response = PollDetail;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let s = &self.settings;
        Some(
            Params::new()
                .with("group_id", self.group_id.as_str())
                .with("question", s.question.trim())
                .with("options", s.options.clone())
                .with("expired_time", s.expired_time)
                .with("pinAct", s.pin)
                .with("allow_multi_choices", s.allow_multi_choices)
                // PC: adding options is off while results are hidden.
                .with(
                    "allow_add_new_option",
                    s.allow_add_new_option && !s.hide_vote_preview,
                )
                .with("is_hide_vote_preview", s.hide_vote_preview)
                .with("is_anonymous", s.is_anonymous)
                .with("poll_type", 0)
                .with("src", self.src)
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_poll}/api/poll/detail` (12081): `{poll_id, imei}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GetPollDetail {
    pub poll_id: i64,
}

impl ApiCall for GetPollDetail {
    const COMMAND_ID: u32 = 12081;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/detail";
    const METHOD: Method = Method::Post;
    type Response = PollDetail;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_poll}/api/poll/vote` (12084): `{poll_id, option_ids, imei}`.
/// The full new selection; an empty list removes the vote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VotePoll {
    pub poll_id: i64,
    pub option_ids: Vec<i64>,
}

impl ApiCall for VotePoll {
    const COMMAND_ID: u32 = 12084;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/vote";
    const METHOD: Method = Method::Get;
    type Response = PollOptionsResp;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("option_ids", self.option_ids.clone())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// One new option of [`AddPollOptions`]: `{voted, content}`.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct NewPollOption {
    /// Vote for it right away.
    pub voted: bool,
    pub content: String,
}

zalo_redact::redacted_debug!(struct NewPollOption { voted });

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_poll}/api/poll/option/add` (12083):
/// `{poll_id, new_options: json<[{voted, content}]>, voted_option_ids}` (no
/// `imei`). `voted_option_ids` is the user's current selection among the
/// existing options, kept as is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddPollOptions {
    pub poll_id: i64,
    pub new_options: Vec<NewPollOption>,
    pub voted_option_ids: Vec<i64>,
}

impl ApiCall for AddPollOptions {
    const COMMAND_ID: u32 = 12083;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/option/add";
    const METHOD: Method = Method::Get;
    type Response = PollOptionsResp;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("new_options", JsonString(&self.new_options).to_json())
                .with("voted_option_ids", self.voted_option_ids.clone()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_poll}/api/poll/end` (12089): `{poll_id, imei}`. Locks the
/// poll (creator or admin).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockPoll {
    pub poll_id: i64,
}

impl ApiCall for LockPoll {
    const COMMAND_ID: u32 = 12089;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/end";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_poll}/api/poll/share` (12085): `{poll_id, imei}`. Posts the
/// poll into the group chat again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharePoll {
    pub poll_id: i64,
}

impl ApiCall for SharePoll {
    const COMMAND_ID: u32 = 12085;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/share";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// A poll (`poll/create`, `poll/detail`, `board/list` items of type
/// [`BOARD_POLL`]).
#[allow(clippy::struct_excessive_bools, reason = "mirrors the wire shape")]
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollDetail {
    #[serde(deserialize_with = "lenient_i64")]
    pub poll_id: i64,
    pub creator: NumStr,
    pub question: String,
    pub options: Vec<PollOption>,
    /// The user voted.
    #[serde(deserialize_with = "lenient_bool")]
    pub joined: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub closed: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub allow_multi_choices: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub allow_add_new_option: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub is_anonymous: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub is_hide_vote_preview: bool,
    #[serde(deserialize_with = "lenient_i64")]
    pub poll_type: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub created_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub updated_time: i64,
    /// ms since the epoch; 0 = no deadline.
    #[serde(deserialize_with = "lenient_i64")]
    pub expired_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub num_vote: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct PollDetail { poll_id, joined, closed, allow_multi_choices, allow_add_new_option, is_anonymous, is_hide_vote_preview, poll_type, created_time, updated_time, expired_time, num_vote });

/// One option of a [`PollDetail`].
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollOption {
    #[serde(deserialize_with = "lenient_i64")]
    pub option_id: i64,
    pub content: String,
    #[serde(deserialize_with = "lenient_i64")]
    pub votes: i64,
    /// The user picked it.
    #[serde(deserialize_with = "lenient_bool")]
    pub voted: bool,
    /// Voter uids (empty for anonymous polls).
    pub voters: Vec<NumStr>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct PollOption { option_id, votes, voted });

/// `poll/vote` and `poll/option/add` data: `{options}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollOptionsResp {
    pub options: Vec<PollOption>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct PollOptionsResp {}
);

// ---- board topics (group notes and group reminders) -------------------------------------------

/// `params` of a topic: `{title}` (plus whatever else PC put there).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopicParams {
    pub title: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct TopicParams {}
);

/// `repeatRule` on the wire: `["RRULE:..."]` as a string, `""` without a rule.
fn rule_list(rule: &str) -> String {
    if rule.is_empty() {
        String::new()
    } else {
        Value::from(vec![rule]).to_string()
    }
}

/// `{title}`, plus `onlyMe: 1` for a reminder that is only the creator's.
fn topic_params(title: &str, reminder: Option<&(String, bool)>) -> Params {
    let p = Params::new().with("title", title);
    if reminder.is_some_and(|(_, only_me)| *only_me) {
        p.with("onlyMe", 1)
    } else {
        p
    }
}

/// A topic to create or update on a group board: a note (`start_time` -1)
/// or a reminder (`start_time` set).
#[derive(Clone, PartialEq, Eq)]
pub struct TopicDraft {
    /// [`TOPIC_TEXT`] for notes and group reminders alike.
    pub kind: i64,
    pub color: i64,
    pub emoji: String,
    /// ms since the epoch, or [`NO_TIME`].
    pub start_time: i64,
    pub duration: i64,
    pub title: String,
    pub repeat: i64,
    /// `pinAct`: see [`PIN_NONE`], [`PIN_YES`], [`PIN_KEEP`].
    pub pin_act: i64,
    /// Reminders only: `(repeatRule, onlyMe)`, sent as PC does.
    pub reminder: Option<(String, bool)>,
}

zalo_redact::redacted_debug!(struct TopicDraft { kind, color, start_time, duration, repeat, pin_act });

impl TopicDraft {
    /// A board note (ghi chú).
    pub fn note(title: impl Into<String>, pin: bool) -> Self {
        Self {
            kind: TOPIC_TEXT,
            color: DEFAULT_COLOR,
            emoji: String::new(),
            start_time: NO_TIME,
            duration: NO_TIME,
            title: title.into(),
            repeat: REPEAT_NONE,
            pin_act: if pin { PIN_YES } else { PIN_NONE },
            reminder: None,
        }
    }

    /// A group reminder (nhắc hẹn) at `start_time` ms.
    pub fn reminder(
        title: impl Into<String>,
        emoji: impl Into<String>,
        start_time: i64,
        repeat: i64,
    ) -> Self {
        Self {
            kind: TOPIC_TEXT,
            color: REMINDER_COLOR,
            emoji: emoji.into(),
            start_time,
            duration: NO_TIME,
            title: title.into(),
            repeat,
            pin_act: PIN_NONE,
            reminder: Some((String::new(), false)),
        }
    }

    /// The `repeatRule` (a JSON list, empty for none) and audience of a reminder.
    #[must_use]
    pub fn with_rule(mut self, rule: &str, only_me: bool) -> Self {
        self.reminder = Some((rule_list(rule), only_me));
        self
    }

    fn params_json(&self) -> String {
        topic_params(&self.title, self.reminder.as_ref()).to_json()
    }

    /// Adds `repeatRule, onlyMe` of a reminder.
    fn rule_params(&self, p: Params) -> Params {
        match &self.reminder {
            Some((rule, only_me)) => p
                .with("repeatRule", rule.as_str())
                .with("onlyMe", i64::from(*only_me)),
            None => p,
        }
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_board}/api/board/topic/createv2` (12007): a note or a
/// reminder in a group. Params: `grid, type, color, emoji, startTime,
/// duration, params: json<{title}>, repeat, src, imei, pinAct`.
#[derive(Clone, PartialEq, Eq)]
pub struct CreateTopic {
    pub group_id: String,
    pub draft: TopicDraft,
    pub src: i64,
}

zalo_redact::redacted_debug!(struct CreateTopic { src });

impl CreateTopic {
    pub fn new(group_id: impl Into<String>, draft: TopicDraft) -> Self {
        Self {
            group_id: group_id.into(),
            draft,
            src: SRC_CHAT_BAR,
        }
    }
}

impl ApiCall for CreateTopic {
    const COMMAND_ID: u32 = 12007;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/topic/createv2";
    const METHOD: Method = Method::Post;
    type Response = Topic;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let d = &self.draft;
        Some(
            d.rule_params(
                Params::new()
                    .with("grid", self.group_id.as_str())
                    .with("type", d.kind)
                    .with("color", d.color)
                    .with("emoji", d.emoji.as_str())
                    .with("startTime", d.start_time)
                    .with("duration", d.duration)
                    .with("params", d.params_json())
                    .with("repeat", d.repeat)
                    .with("src", self.src)
                    .with("imei", info.imei.as_str()),
            )
            .with("pinAct", d.pin_act),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_board}/api/board/topic/updatev2` (12008): edit a note or a
/// reminder. Params: `grid, type, color, emoji, startTime, duration, params,
/// topicId, repeat, imei, pinAct`.
#[derive(Clone, PartialEq, Eq)]
pub struct UpdateTopic {
    pub group_id: String,
    pub topic_id: String,
    pub draft: TopicDraft,
}

zalo_redact::redacted_debug!(
    struct UpdateTopic {}
);

impl ApiCall for UpdateTopic {
    const COMMAND_ID: u32 = 12008;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/topic/updatev2";
    const METHOD: Method = Method::Post;
    type Response = Topic;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let d = &self.draft;
        Some(
            d.rule_params(
                Params::new()
                    .with("grid", self.group_id.as_str())
                    .with("type", d.kind)
                    .with("color", d.color)
                    .with("emoji", d.emoji.as_str())
                    .with("startTime", d.start_time)
                    .with("duration", d.duration)
                    .with("params", d.params_json())
                    .with("topicId", self.topic_id.as_str())
                    .with("repeat", d.repeat)
                    .with("imei", info.imei.as_str()),
            )
            .with("pinAct", d.pin_act),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_board}/api/board/topic/remove` (12143): `{grid, topicId, imei}`.
#[derive(Clone, PartialEq, Eq)]
pub struct RemoveTopic {
    pub group_id: String,
    pub topic_id: String,
}

zalo_redact::redacted_debug!(
    struct RemoveTopic {}
);

impl ApiCall for RemoveTopic {
    const COMMAND_ID: u32 = 12143;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/topic/remove";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.group_id.as_str())
                .with("topicId", self.topic_id.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {group_board}/api/board/list` (12140): polls, notes and pinned
/// messages of a group. Params: `group_id, board_type, page, count, last_id,
/// last_type, imei`. **Verified** live (2026-12-06, read-only):
/// the request is accepted and answers `{count, items:[{boardType, data}]}`.
#[derive(Clone, PartialEq, Eq)]
pub struct ListBoard {
    pub group_id: String,
    pub board_type: i64,
    pub page: i64,
    pub count: i64,
    pub last_id: i64,
    pub last_type: i64,
}

zalo_redact::redacted_debug!(struct ListBoard { board_type, page, count, last_id, last_type });

impl ListBoard {
    /// The first `count` items of every type.
    pub fn first(group_id: impl Into<String>, count: i64) -> Self {
        Self {
            group_id: group_id.into(),
            board_type: BOARD_TYPE_ALL,
            page: 1,
            count,
            last_id: 0,
            last_type: 0,
        }
    }
}

impl ApiCall for ListBoard {
    const COMMAND_ID: u32 = 12140;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/list";
    const METHOD: Method = Method::Get;
    type Response = BoardList;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("group_id", self.group_id.as_str())
                .with("board_type", self.board_type)
                .with("page", self.page)
                .with("count", self.count)
                .with("last_id", self.last_id)
                .with("last_type", self.last_type)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `board/list` data: `{items:[{boardType, data}], count}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardList {
    pub items: Vec<BoardItem>,
    #[serde(deserialize_with = "lenient_i64")]
    pub count: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct BoardList { count });

/// One `board/list` item. `data` is a [`PollDetail`] for [`BOARD_POLL`],
/// else a [`Topic`].
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BoardItem {
    #[serde(deserialize_with = "lenient_i64")]
    pub board_type: i64,
    pub data: Value,
}

zalo_redact::redacted_debug!(struct BoardItem { board_type });

/// The polls, notes and pinned-message topics of a [`BoardList`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoardContents {
    pub polls: Vec<PollDetail>,
    pub notes: Vec<Topic>,
    /// Pinned-message topics, for the pinned-messages feature.
    pub pinned_messages: Vec<Topic>,
    /// Items whose type or shape was not understood.
    pub other: usize,
}

impl BoardList {
    /// Splits the items by type. Items that do not parse are counted in
    /// [`BoardContents::other`].
    pub fn contents(&self) -> BoardContents {
        let mut out = BoardContents::default();
        for item in &self.items {
            let parsed = match item.board_type {
                BOARD_POLL => super::from_value_lenient(item.data.clone())
                    .map(|p| out.polls.push(p))
                    .is_ok(),
                BOARD_NOTE => super::from_value_lenient(item.data.clone())
                    .map(|t| out.notes.push(t))
                    .is_ok(),
                BOARD_PINNED_MSG => super::from_value_lenient(item.data.clone())
                    .map(|t| out.pinned_messages.push(t))
                    .is_ok(),
                _ => false,
            };
            if !parsed {
                out.other += 1;
            }
        }
        out
    }
}

/// `{acceptMember, rejectMember, myResp}` counts of a group reminder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ResponseCounts {
    #[serde(deserialize_with = "lenient_i64")]
    pub accept_member: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub reject_member: i64,
    /// [`EVENT_NONE`], [`EVENT_ACCEPT`] or [`EVENT_REJECT`].
    #[serde(deserialize_with = "lenient_i64")]
    pub my_resp: i64,
}

/// A group board topic: a note, a group reminder or a pinned message
/// (`topic/createv2`, `topic/updatev2`, `board/list`, `listReminder`,
/// `getReminder`, the `update_board` group event).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Topic {
    pub id: NumStr,
    #[serde(rename = "type", deserialize_with = "lenient_i64")]
    pub kind: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub color: i64,
    pub emoji: String,
    /// ms since the epoch; -1 for notes.
    #[serde(deserialize_with = "lenient_i64")]
    pub start_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub duration: i64,
    /// A JSON string on the wire (`"{\"title\":...}"`), sometimes an object.
    pub params: JsonString<TopicParams>,
    pub creator_id: NumStr,
    pub editor_id: NumStr,
    #[serde(deserialize_with = "lenient_i64")]
    pub create_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub edit_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub repeat: i64,
    /// Reminders only.
    pub group_id: NumStr,
    /// Reminders only.
    pub response_mem: Option<ResponseCounts>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct Topic { kind, color, start_time, duration, create_time, edit_time, repeat });

impl Topic {
    pub fn title(&self) -> &str {
        &self.params.title
    }

    /// A topic with a time is a reminder.
    pub fn is_reminder(&self) -> bool {
        self.start_time > 0
    }
}

// ---- reminders --------------------------------------------------------------------------------

/// The reminder list object of [`ListGroupReminders`] and
/// [`ListUserReminders`] (`objectData`, a JSON string).
fn list_object(id_key: &str, id: &str, page: i64, count: i64) -> String {
    Params::new()
        .with(id_key, id)
        .with("board_type", BOARD_TYPE_REMINDER)
        .with("page", page)
        .with("count", count)
        .with("last_id", 0)
        .with("last_type", 0)
        .to_json()
}

/// How many reminders PC asks for (capture `web-1`).
pub const REMINDER_PAGE: i64 = 99;

/// `GET {group_board}/api/board/listReminder` (12425): a group's reminders.
/// Params: `{objectData: json<{group_id, board_type:1, page, count, last_id:0,
/// last_type:0}>, imei}` (**verified**, capture `web-1`, count 99). `data` is
/// a JSON string of a list; an empty list comes as `error_code` -1
/// ([`is_empty_list`]).
#[derive(Clone, PartialEq, Eq)]
pub struct ListGroupReminders {
    pub group_id: String,
    pub page: i64,
    pub count: i64,
}

zalo_redact::redacted_debug!(struct ListGroupReminders { page, count });

impl ListGroupReminders {
    pub fn new(group_id: impl Into<String>) -> Self {
        Self {
            group_id: group_id.into(),
            page: 1,
            count: REMINDER_PAGE,
        }
    }
}

impl ApiCall for ListGroupReminders {
    const COMMAND_ID: u32 = 12425;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/listReminder";
    const METHOD: Method = Method::Get;
    type Response = JsonString<Vec<Topic>>;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with(
                    "objectData",
                    list_object("group_id", &self.group_id, self.page, self.count),
                )
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {group_board}/api/board/oneone/list` (12432) (**verified** live:
/// accepted; only the empty answer was seen): reminders of a 1-1
/// chat. Params: `{objectData: json<{uid, board_type:1, page, count, last_id,
/// last_type}>}` (no `imei`).
#[derive(Clone, PartialEq, Eq)]
pub struct ListUserReminders {
    pub uid: String,
    pub page: i64,
    pub count: i64,
}

zalo_redact::redacted_debug!(struct ListUserReminders { page, count });

impl ListUserReminders {
    pub fn new(uid: impl Into<String>) -> Self {
        Self {
            uid: uid.into(),
            page: 1,
            count: REMINDER_PAGE,
        }
    }
}

impl ApiCall for ListUserReminders {
    const COMMAND_ID: u32 = 12432;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/oneone/list";
    const METHOD: Method = Method::Get;
    type Response = JsonString<Vec<UserReminder>>;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with(
            "objectData",
            list_object("uid", &self.uid, self.page, self.count),
        ))
    }
}

/// A reminder of a 1-1 chat (`board/oneone/*`).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UserReminder {
    pub reminder_id: NumStr,
    pub creator_uid: NumStr,
    pub to_uid: NumStr,
    pub emoji: String,
    #[serde(deserialize_with = "lenient_i64")]
    pub color: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub start_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub end_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub create_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub edit_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub repeat: i64,
    /// An object here (not a JSON string), leniently either.
    pub params: JsonString<TopicParams>,
    #[serde(rename = "type", deserialize_with = "lenient_i64")]
    pub kind: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct UserReminder { color, start_time, end_time, create_time, edit_time, repeat, kind });

/// A 1-1 reminder to create or update.
#[derive(Clone, PartialEq, Eq)]
pub struct UserReminderDraft {
    /// The other user.
    pub to_uid: String,
    pub color: i64,
    pub emoji: String,
    pub start_time: i64,
    pub title: String,
    pub repeat: i64,
    /// `repeatRule`'s one rule, empty for none.
    pub rule: String,
    pub only_me: bool,
}

zalo_redact::redacted_debug!(struct UserReminderDraft { color, start_time, repeat });

/// `objectData` of a 1-1 reminder: `{toUid, creatorUid, type, color, emoji,
/// startTime, duration, params:{title}, needPin, repeat, ...tail}` (`params`
/// nested, not a string; PC reminder compose form).
fn user_reminder_object(d: &UserReminderDraft, creator_uid: &str, tail: &Params) -> String {
    let mut p = Params::new()
        .with("toUid", d.to_uid.as_str())
        .with("creatorUid", creator_uid)
        .with("type", TOPIC_TEXT)
        .with("color", d.color)
        .with("emoji", d.emoji.as_str())
        .with("startTime", d.start_time)
        .with("duration", NO_TIME)
        .with_ordered(
            "params",
            &topic_params(&d.title, Some(&(String::new(), d.only_me))),
        )
        .with("needPin", false)
        .with("repeat", d.repeat)
        .with("repeatRule", rule_list(&d.rule))
        .with("onlyMe", i64::from(d.only_me));
    for key in tail.keys().map(str::to_owned).collect::<Vec<_>>() {
        if let Some(v) = tail.get(&key) {
            p.set(key, v.clone());
        }
    }
    p.to_json()
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_board}/api/board/oneone/create` (12429): a reminder in a 1-1
/// chat. Params: `{objectData: json<{toUid, creatorUid, type, color, emoji,
/// startTime, duration, params:{title}, needPin, repeat, src}>, imei}`.
#[derive(Clone, PartialEq, Eq)]
pub struct CreateUserReminder {
    pub draft: UserReminderDraft,
    /// The signed-in account.
    pub creator_uid: String,
    pub src: i64,
}

zalo_redact::redacted_debug!(struct CreateUserReminder { src });

impl ApiCall for CreateUserReminder {
    const COMMAND_ID: u32 = 12429;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/oneone/create";
    const METHOD: Method = Method::Post;
    type Response = UserReminder;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let tail = Params::new().with("src", self.src);
        Some(
            Params::new()
                .with(
                    "objectData",
                    user_reminder_object(&self.draft, &self.creator_uid, &tail),
                )
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_board}/api/board/oneone/update` (12430): edit a 1-1
/// reminder. Params: `{objectData: json<{toUid, creatorUid, type, color,
/// emoji, startTime, duration, params:{title}, needPin, repeat,
/// reminderId}>}` (no `imei`).
#[derive(Clone, PartialEq, Eq)]
pub struct UpdateUserReminder {
    pub reminder_id: String,
    /// The reminder's creator (kept on edit).
    pub creator_uid: String,
    pub draft: UserReminderDraft,
}

zalo_redact::redacted_debug!(
    struct UpdateUserReminder {}
);

impl ApiCall for UpdateUserReminder {
    const COMMAND_ID: u32 = 12430;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/oneone/update";
    const METHOD: Method = Method::Post;
    type Response = UserReminder;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let tail = Params::new().with("reminderId", self.reminder_id.as_str());
        Some(Params::new().with(
            "objectData",
            user_reminder_object(&self.draft, &self.creator_uid, &tail),
        ))
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_board}/api/board/oneone/remove` (12431): `{uid, reminderId}`.
#[derive(Clone, PartialEq, Eq)]
pub struct RemoveUserReminder {
    pub uid: String,
    pub reminder_id: String,
}

zalo_redact::redacted_debug!(
    struct RemoveUserReminder {}
);

impl ApiCall for RemoveUserReminder {
    const COMMAND_ID: u32 = 12431;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/oneone/remove";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("uid", self.uid.as_str())
                .with("reminderId", self.reminder_id.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_board}/api/board/topic/updateEventResponse` (12087): join
/// (`type` [`EVENT_ACCEPT`]) or decline ([`EVENT_REJECT`]) a group reminder.
/// Params: `{grid, type, eventId, imei}`.
#[derive(Clone, PartialEq, Eq)]
pub struct RespondReminder {
    pub group_id: String,
    pub response: i64,
    pub event_id: String,
}

zalo_redact::redacted_debug!(struct RespondReminder { response });

impl ApiCall for RespondReminder {
    const COMMAND_ID: u32 = 12087;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/topic/updateEventResponse";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.group_id.as_str())
                .with("type", self.response)
                .with("eventId", self.event_id.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_board}/api/board/topic/listResponseEvent` (12086):
/// `{eventId}` (no `imei`). Who joined and who declined a group reminder.
#[derive(Clone, PartialEq, Eq)]
pub struct ListReminderResponses {
    pub event_id: String,
}

zalo_redact::redacted_debug!(
    struct ListReminderResponses {}
);

impl ApiCall for ListReminderResponses {
    const COMMAND_ID: u32 = 12086;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/topic/listResponseEvent";
    const METHOD: Method = Method::Get;
    type Response = ReminderResponses;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("eventId", self.event_id.as_str()))
    }
}

/// `listResponseEvent` data: member uids.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReminderResponses {
    pub accept_member: Vec<NumStr>,
    pub reject_member: Vec<NumStr>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct ReminderResponses {}
);

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_board}/api/board/topic/getReminder` (12088): `{eventId, imei}`.
#[derive(Clone, PartialEq, Eq)]
pub struct GetReminder {
    pub event_id: String,
}

zalo_redact::redacted_debug!(
    struct GetReminder {}
);

impl ApiCall for GetReminder {
    const COMMAND_ID: u32 = 12088;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/topic/getReminder";
    const METHOD: Method = Method::Get;
    type Response = Topic;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("eventId", self.event_id.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

// ---- the pinned board (shared with the pinned-messages feature) --------------------------------

/// `GET {group_board}/api/board/pin/list` (12001): `{groupId, boardVersion,
/// imei}` (**verified** request, capture `web-1`). Data:
/// `{pinLimit, groupId, boardVersion, items:[]}`.
#[derive(Clone, PartialEq, Eq)]
pub struct ListPinTopics {
    pub group_id: String,
    pub board_version: i64,
}

zalo_redact::redacted_debug!(struct ListPinTopics { board_version });

impl ApiCall for ListPinTopics {
    const COMMAND_ID: u32 = 12001;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/pin/list";
    const METHOD: Method = Method::Get;
    type Response = PinTopics;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("groupId", self.group_id.as_str())
                .with("boardVersion", self.board_version)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `board/pin/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PinTopics {
    #[serde(deserialize_with = "lenient_i64")]
    pub pin_limit: i64,
    pub group_id: NumStr,
    #[serde(deserialize_with = "lenient_i64")]
    pub board_version: i64,
    /// Pinned topics: bare [`Topic`]s (verified live). A pinned poll's `id` is the
    /// topic id; the poll id is `params.pollId`.
    pub items: Vec<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct PinTopics { pin_limit, board_version });

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_board}/api/board/pinv2` (12004): `{grid, topicId, type}` (no
/// `imei`). Pins a topic ([`TOPIC_TEXT`] note, [`TOPIC_POLL`] poll, ...) to
/// the top of the group.
#[derive(Clone, PartialEq, Eq)]
pub struct PinTopic {
    pub group_id: String,
    pub topic_id: String,
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct PinTopic { kind });

impl ApiCall for PinTopic {
    const COMMAND_ID: u32 = 12004;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/pinv2";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.group_id.as_str())
                .with("topicId", self.topic_id.as_str())
                .with("type", self.kind),
        )
    }
}

/// The `topic` of [`UnpinTopic`].
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicRef {
    pub topic_id: String,
    pub topic_type: i64,
}

zalo_redact::redacted_debug!(struct TopicRef { topic_type });

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_board}/api/board/unpinv2` (12005): `{grid, imei, topic,
/// boardVersion}`. `topic` is sent as `{topicId, topicType}` (inferred).
#[derive(Clone, PartialEq, Eq)]
pub struct UnpinTopic {
    pub group_id: String,
    pub topic: TopicRef,
    pub board_version: i64,
}

zalo_redact::redacted_debug!(struct UnpinTopic { board_version });

impl ApiCall for UnpinTopic {
    const COMMAND_ID: u32 = 12005;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/unpinv2";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.group_id.as_str())
                .with("imei", info.imei.as_str())
                .with_ordered("topic", &self.topic)
                .with("boardVersion", self.board_version),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const IMEI: &str = "imei-test";

    fn info() -> ClientInfo {
        ClientInfo::new(IMEI, "box")
    }

    fn keys<C: ApiCall>(call: &C) -> Vec<String> {
        call.params(&info())
            .expect("params")
            .keys()
            .map(str::to_owned)
            .collect()
    }

    fn json<C: ApiCall>(call: &C) -> String {
        call.params(&info()).expect("params").to_json()
    }

    #[test]
    fn create_poll_shape() {
        let call = CreatePoll::new(
            "123",
            PollSettings {
                question: " Ăn gì? ".into(),
                options: vec!["Phở".into(), "Bún".into()],
                allow_multi_choices: true,
                allow_add_new_option: true,
                hide_vote_preview: true,
                is_anonymous: false,
                expired_time: 1_800_000_000_000,
                pin: true,
            },
        );
        assert_eq!(CreatePoll::METHOD, Method::Post);
        assert_eq!(CreatePoll::DOMAIN, DomainType::GroupPoll);
        assert_eq!(
            json(&call),
            r#"{"group_id":"123","question":"Ăn gì?","options":["Phở","Bún"],"expired_time":1800000000000,"pinAct":true,"allow_multi_choices":true,"allow_add_new_option":false,"is_hide_vote_preview":true,"is_anonymous":false,"poll_type":0,"src":1,"imei":"imei-test"}"#
        );
    }

    #[test]
    fn vote_and_option_shapes() {
        let vote = VotePoll {
            poll_id: 42,
            option_ids: vec![1, 3],
        };
        assert_eq!(VotePoll::METHOD, Method::Get);
        assert_eq!(
            json(&vote),
            r#"{"poll_id":42,"option_ids":[1,3],"imei":"imei-test"}"#
        );
        let unvote = VotePoll {
            poll_id: 42,
            option_ids: vec![],
        };
        assert_eq!(
            json(&unvote),
            r#"{"poll_id":42,"option_ids":[],"imei":"imei-test"}"#
        );
        let add = AddPollOptions {
            poll_id: 42,
            new_options: vec![NewPollOption {
                voted: true,
                content: "Cơm".into(),
            }],
            voted_option_ids: vec![1],
        };
        assert_eq!(
            json(&add),
            r#"{"poll_id":42,"new_options":"[{\"voted\":true,\"content\":\"Cơm\"}]","voted_option_ids":[1]}"#
        );
        assert_eq!(keys(&LockPoll { poll_id: 1 }), ["poll_id", "imei"]);
        assert_eq!(keys(&GetPollDetail { poll_id: 1 }), ["poll_id", "imei"]);
        assert_eq!(LockPoll::PATH, "/api/poll/end");
    }

    #[test]
    fn note_and_reminder_topic_shapes() {
        let note = CreateTopic::new("9", TopicDraft::note("Quy định nhóm", true));
        assert_eq!(
            json(&note),
            r#"{"grid":"9","type":0,"color":-16777216,"emoji":"","startTime":-1,"duration":-1,"params":"{\"title\":\"Quy định nhóm\"}","repeat":0,"src":1,"imei":"imei-test","pinAct":1}"#
        );
        let mut draft = TopicDraft::reminder("Họp", "⏰", 1_700_000_000_000, REPEAT_WEEKLY);
        draft.pin_act = PIN_KEEP;
        let update = UpdateTopic {
            group_id: "9".into(),
            topic_id: "77".into(),
            draft,
        };
        assert_eq!(
            keys(&update),
            [
                "grid",
                "type",
                "color",
                "emoji",
                "startTime",
                "duration",
                "params",
                "topicId",
                "repeat",
                "imei",
                "repeatRule",
                "onlyMe",
                "pinAct"
            ]
        );
        let params = update.params(&info()).unwrap();
        assert_eq!(params.get("repeat"), Some(&json!(2)));
        assert_eq!(params.get("pinAct"), Some(&json!(2)));
        assert_eq!(
            keys(&RemoveTopic {
                group_id: "9".into(),
                topic_id: "77".into()
            }),
            ["grid", "topicId", "imei"]
        );
    }

    #[test]
    fn custom_repeats_and_only_me_go_as_pc_sends_them() {
        let draft = TopicDraft::reminder("Họp", "⏰", 1_700_000_000_000, REPEAT_WEEKLY)
            .with_rule("RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,FR;", true);
        let params = CreateTopic::new("9", draft).params(&info()).unwrap();
        assert_eq!(
            params.get("params"),
            Some(&json!(r#"{"title":"Họp","onlyMe":1}"#))
        );
        assert_eq!(
            params.get("repeatRule"),
            Some(&json!(r#"["RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,FR;"]"#))
        );
        assert_eq!(params.get("onlyMe"), Some(&json!(1)));
    }

    #[test]
    fn reminder_lists_match_the_capture() {
        // Capture web-1: objectData {group_id, board_type:1, page:1, count:99, last_id:0,
        // last_type:0}, then imei.
        let call = ListGroupReminders::new("5");
        assert_eq!(ListGroupReminders::METHOD, Method::Get);
        assert_eq!(
            json(&call),
            r#"{"objectData":"{\"group_id\":\"5\",\"board_type\":1,\"page\":1,\"count\":99,\"last_id\":0,\"last_type\":0}","imei":"imei-test"}"#
        );
        assert_eq!(
            json(&ListUserReminders::new("7")),
            r#"{"objectData":"{\"uid\":\"7\",\"board_type\":1,\"page\":1,\"count\":99,\"last_id\":0,\"last_type\":0}"}"#
        );
        assert_eq!(
            keys(&ListPinTopics {
                group_id: "5".into(),
                board_version: 0
            }),
            ["groupId", "boardVersion", "imei"]
        );
    }

    #[test]
    fn user_reminder_shapes() {
        let draft = UserReminderDraft {
            to_uid: "7".into(),
            color: REMINDER_COLOR,
            emoji: "⏰".into(),
            start_time: 1_700_000_000_000,
            title: "Gọi mẹ".into(),
            repeat: REPEAT_DAILY,
            rule: String::new(),
            only_me: false,
        };
        let create = CreateUserReminder {
            draft: draft.clone(),
            creator_uid: "1".into(),
            src: SRC_CHAT_BAR,
        };
        assert_eq!(
            json(&create),
            r#"{"objectData":"{\"toUid\":\"7\",\"creatorUid\":\"1\",\"type\":0,\"color\":-16245706,\"emoji\":\"⏰\",\"startTime\":1700000000000,\"duration\":-1,\"params\":{\"title\":\"Gọi mẹ\"},\"needPin\":false,\"repeat\":1,\"repeatRule\":\"\",\"onlyMe\":0,\"src\":1}","imei":"imei-test"}"#
        );
        let update = UpdateUserReminder {
            reminder_id: "r1".into(),
            creator_uid: "1".into(),
            draft,
        };
        let object = update.params(&info()).unwrap();
        let object = object.get("objectData").and_then(Value::as_str).unwrap();
        assert!(
            object.ends_with(r#""repeat":1,"repeatRule":"","onlyMe":0,"reminderId":"r1"}"#),
            "{object}"
        );
        assert_eq!(
            keys(&RemoveUserReminder {
                uid: "7".into(),
                reminder_id: "r1".into()
            }),
            ["uid", "reminderId"]
        );
    }

    #[test]
    fn respond_and_pin_shapes() {
        assert_eq!(
            json(&RespondReminder {
                group_id: "9".into(),
                response: EVENT_ACCEPT,
                event_id: "77".into()
            }),
            r#"{"grid":"9","type":1,"eventId":"77","imei":"imei-test"}"#
        );
        assert_eq!(
            keys(&ListReminderResponses {
                event_id: "77".into()
            }),
            ["eventId"]
        );
        assert_eq!(
            json(&PinTopic {
                group_id: "9".into(),
                topic_id: "77".into(),
                kind: TOPIC_TEXT
            }),
            r#"{"grid":"9","topicId":"77","type":0}"#
        );
        assert_eq!(
            json(&UnpinTopic {
                group_id: "9".into(),
                topic: TopicRef {
                    topic_id: "77".into(),
                    topic_type: TOPIC_POLL
                },
                board_version: 3
            }),
            r#"{"grid":"9","imei":"imei-test","topic":{"topicId":"77","topicType":3},"boardVersion":3}"#
        );
    }

    #[test]
    fn poll_detail_parses_leniently() {
        let poll: PollDetail = super::super::from_value_lenient(json!({
            "creator": "100", "question": "Q", "joined": 1, "closed": false,
            "poll_id": "42", "allow_multi_choices": true, "allow_add_new_option": 0,
            "is_anonymous": false, "poll_type": 0, "created_time": 1, "updated_time": 2,
            "expired_time": 0, "is_hide_vote_preview": null, "num_vote": 3,
            "options": [
                {"content": "A", "votes": 2, "voted": true, "voters": ["100", 200], "option_id": 1},
                {"content": "B", "votes": 1, "voted": false, "voters": ["300"], "option_id": 2}
            ]
        }))
        .unwrap();
        assert_eq!(poll.poll_id, 42);
        assert!(poll.joined && !poll.allow_add_new_option && !poll.is_hide_vote_preview);
        assert_eq!(poll.options[0].voters[1].as_str(), "200");
        assert_eq!(poll.options[1].option_id, 2);
    }

    #[test]
    fn board_and_topics_parse() {
        let list: BoardList = super::super::from_value_lenient(json!({
            "count": 3,
            "items": [
                {"boardType": 3, "data": {"poll_id": 5, "question": "Q", "options": []}},
                {"boardType": 1, "data": {"id": "11", "type": 0, "params": "{\"title\":\"Note\"}",
                    "startTime": -1, "creatorId": "1", "editTime": 9}},
                {"boardType": 2, "data": {"id": "12", "type": 2, "params": "{\"title\":\"msg\"}"}},
                {"boardType": 9, "data": {}}
            ]
        }))
        .unwrap();
        let c = list.contents();
        assert_eq!(c.polls[0].poll_id, 5);
        assert_eq!(c.notes[0].title(), "Note");
        assert!(!c.notes[0].is_reminder());
        assert_eq!(c.pinned_messages.len(), 1);
        assert_eq!(c.other, 1);

        let reminders: JsonString<Vec<Topic>> = super::super::from_value_lenient(json!(
            "[{\"id\":\"8\",\"type\":0,\"emoji\":\"⏰\",\"startTime\":1700000000000,\"repeat\":2,\
              \"params\":\"{\\\"title\\\":\\\"Họp\\\"}\",\"groupId\":\"9\",\
              \"responseMem\":{\"acceptMember\":2,\"rejectMember\":1,\"myResp\":1}}]"
        ))
        .unwrap();
        let r = &reminders[0];
        assert_eq!(r.title(), "Họp");
        assert!(r.is_reminder());
        assert_eq!(r.repeat, REPEAT_WEEKLY);
        assert_eq!(r.response_mem.as_ref().unwrap().my_resp, EVENT_ACCEPT);

        // The live listReminder shape (2026-12-06): `params` is an object, `repeatRule` and
        // `repeatData` arrays, `onlyMe` a number.
        let live: JsonString<Vec<Topic>> = super::super::from_value_lenient(json!(
            "[{\"color\":-16245706,\"createTime\":1,\"creatorId\":\"7\",\"duration\":-1,\
              \"editTime\":2,\"editorId\":\"7\",\"emoji\":\"⏰\",\"eventType\":0,\"groupId\":\"9\",\
              \"id\":\"8\",\"onlyMe\":0,\"params\":{\"title\":\"Họp\",\"setTitle\":true},\
              \"repeat\":0,\"repeatData\":[],\"repeatInfo\":{\"list_ts\":[]},\"repeatRule\":[],\
              \"responseMem\":{\"acceptMember\":0,\"myResp\":0,\"rejectMember\":0},\
              \"startTime\":1700000000000,\"type\":0}]"
        ))
        .unwrap();
        assert_eq!(live[0].title(), "Họp");
        assert!(live[0].is_reminder());

        let user: UserReminder = super::super::from_value_lenient(json!({
            "reminderId": "r1", "creatorUid": "1", "toUid": "7", "startTime": 5,
            "params": {"title": "Gọi", "setTitle": true}, "repeat": 0
        }))
        .unwrap();
        assert_eq!(user.params.title, "Gọi");
        assert_eq!(user.params.extra.get("setTitle"), Some(&json!(true)));
    }
}
