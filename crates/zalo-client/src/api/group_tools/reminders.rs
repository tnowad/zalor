//! Reminder calls, group and personal.

use super::ApiCall;
use super::types::{JsonString, NumStr};
use super::{
    BOARD_TYPE_REMINDER, NO_TIME, TOPIC_TEXT, Topic, TopicParams, lenient_i64, rule_list,
    topic_params,
};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

// ---- reminders --------------------------------------------------------------------------------

/// The reminder list object of [`ListGroupReminders`] and
/// [`ListUserReminders`] (`objectData`, a JSON string).
pub(super) fn list_object(id_key: &str, id: &str, page: i64, count: i64) -> String {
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
/// ([`is_empty_list`](super::is_empty_list)).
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
pub(super) fn user_reminder_object(
    d: &UserReminderDraft,
    creator_uid: &str,
    tail: &Params,
) -> String {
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
/// (`type` [`EVENT_ACCEPT`](super::EVENT_ACCEPT)) or decline ([`EVENT_REJECT`](super::EVENT_REJECT)) a group reminder.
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
