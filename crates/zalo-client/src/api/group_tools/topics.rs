//! Group board topics: notes and group reminders.

use super::ApiCall;
use super::types::{JsonString, NumStr};
use super::{
    BOARD_NOTE, BOARD_PINNED_MSG, BOARD_POLL, BOARD_TYPE_ALL, DEFAULT_COLOR, NO_TIME, PIN_NONE,
    PIN_YES, PollDetail, REMINDER_COLOR, REPEAT_NONE, SRC_CHAT_BAR, TOPIC_TEXT, lenient_i64,
};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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
pub(super) fn rule_list(rule: &str) -> String {
    if rule.is_empty() {
        String::new()
    } else {
        Value::from(vec![rule]).to_string()
    }
}

/// `{title}`, plus `onlyMe: 1` for a reminder that is only the creator's.
pub(super) fn topic_params(title: &str, reminder: Option<&(String, bool)>) -> Params {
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
    /// `pinAct`: see [`PIN_NONE`], [`PIN_YES`], [`PIN_KEEP`](super::PIN_KEEP).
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

    pub(super) fn params_json(&self) -> String {
        topic_params(&self.title, self.reminder.as_ref()).to_json()
    }

    /// Adds `repeatRule, onlyMe` of a reminder.
    pub(super) fn rule_params(&self, p: Params) -> Params {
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

/// `{acceptMember, rejectMember, myResp}` counts of a group reminder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ResponseCounts {
    #[serde(deserialize_with = "lenient_i64")]
    pub accept_member: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub reject_member: i64,
    /// [`EVENT_NONE`](super::EVENT_NONE), [`EVENT_ACCEPT`](super::EVENT_ACCEPT) or [`EVENT_REJECT`](super::EVENT_REJECT).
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
