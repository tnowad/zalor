//! The chat-list row menu's account-side settings: mute, the hidden-chat PIN, the nickname (the
//! official client's "alias") and "Report" (`docs/re/chat-list-actions.md` §10 to §13).
//!
//! Paths, ids and request keys are from the PC bundle (`setMuteConversation`,
//! `updatePINCodeHiddenChat`, `updateAlias`, `reportUser`); none of these writes was sent live, so
//! they sit behind `unverified-api` with the other bundle-derived writes. The matching reads
//! ([`super::GetMute`], [`super::ListAliases`], [`super::ListHidden`]) are safe to try.

use serde_json::Value;

use super::ApiCall;
use super::models::Mute;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `action` of `setmute` that mutes (the bundle's `SET_MUTE`).
pub const MUTE_SET: i64 = 1;
/// `action` of `setmute` that turns notifications back on (`UNSET_MUTE`).
pub const MUTE_UNSET: i64 = 3;
/// `duration` of a mute that ends only when turned off.
pub const MUTE_FOREVER: i64 = -1;
/// `muteType` for a person.
pub const MUTE_TYPE_USER: i64 = 1;
/// `muteType` for a group.
pub const MUTE_TYPE_GROUP: i64 = 2;

/// `POST {profile}/api/social/profile/setmute` (11288): mutes or unmutes one conversation. Params
/// `{toid, duration, action, startTime, muteType, imei}` (PC `setMuteConversation`); `toid` is the
/// bare user or group id, `duration` seconds (or [`MUTE_FOREVER`]) and `startTime` Unix seconds.
#[derive(Clone, PartialEq, Eq)]
pub struct SetMute {
    pub to_id: String,
    pub group: bool,
    /// `None` turns notifications on.
    pub duration_secs: Option<i64>,
    /// Unix seconds.
    pub start_time: i64,
}

zalo_redact::redacted_debug!(struct SetMute { group, duration_secs, start_time });

impl ApiCall for SetMute {
    const COMMAND_ID: u32 = 11288;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/setmute";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let (action, duration) = match self.duration_secs {
            Some(d) => (MUTE_SET, d),
            None => (MUTE_UNSET, MUTE_FOREVER),
        };
        Some(
            Params::new()
                .with("toid", self.to_id.as_str())
                .with("duration", duration)
                .with("action", action)
                .with("startTime", self.start_time)
                .with(
                    "muteType",
                    if self.group {
                        MUTE_TYPE_GROUP
                    } else {
                        MUTE_TYPE_USER
                    },
                )
                .with("imei", info.imei.as_str()),
        )
    }
}

/// When a `getmute` entry (or a `mute` control's data) ends, in milliseconds since the epoch;
/// `i64::MAX` for a mute with no end, `None` for one that already ended at `now_ms`.
///
/// The PC counts `duration` seconds from `startTime`; an entry with no start falls back to
/// `systemTime`, the server's clock when it took the mute.
pub fn mute_until_ms(entry: &Mute, now_ms: i64) -> Option<i64> {
    if entry.duration == MUTE_FOREVER {
        return Some(i64::MAX);
    }
    let start = if entry.start_time > 0 {
        entry.start_time
    } else {
        entry.system_time
    };
    if start <= 0 {
        return None;
    }
    let until = start.saturating_add(entry.duration).saturating_mul(1000);
    (until > now_ms).then_some(until)
}

/// What a realtime `mute` control says: `act` `set` or `unset`, `data {toId, duration,
/// systemTime, muteType, startTime, ...}` (PC `_processMuteConversations`).
#[derive(Clone, PartialEq, Eq)]
pub struct MuteChange {
    pub to_id: String,
    pub group: bool,
    /// End of the mute in milliseconds (`i64::MAX` for none); `None` for an unmute (or a mute
    /// that already ended).
    pub until_ms: Option<i64>,
}

zalo_redact::redacted_debug!(struct MuteChange { group, until_ms });

/// Reads a `mute` control; `None` for another `act` or data without a target.
pub fn mute_change(act: &str, data: &Value, now_ms: i64) -> Option<MuteChange> {
    let int = |k: &str| {
        data.get(k).and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
    };
    let to_id = match data.get("toId").or_else(|| data.get("id"))? {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let group = int("muteType").is_some_and(|t| t != MUTE_TYPE_USER);
    let until_ms = match act {
        "set" => {
            let entry = Mute {
                duration: int("duration").unwrap_or(MUTE_FOREVER),
                start_time: int("startTime").unwrap_or(0),
                system_time: int("systemTime").unwrap_or(0),
                ..Mute::default()
            };
            mute_until_ms(&entry, now_ms)
        }
        "unset" => None,
        _ => return None,
    };
    Some(MuteChange {
        to_id,
        group,
        until_ms,
    })
}

/// `GET {conversation}/api/hiddenconvers/update-pin` (10050): sets or changes the PIN of the
/// hidden chats. Params `{new_pin, imei}`; `new_pin` is the MD5 of the 4 digits as lowercase hex
/// (PC `updatePin`: `md5(pin)`). Resetting the PIN deletes the hidden chats and is not offered.
#[derive(Clone, PartialEq, Eq)]
pub struct UpdateHiddenPin {
    pub new_pin: String,
}

zalo_redact::redacted_debug!(
    struct UpdateHiddenPin {}
);

impl ApiCall for UpdateHiddenPin {
    const COMMAND_ID: u32 = 10050;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/hiddenconvers/update-pin";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("new_pin", self.new_pin.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {alias}/api/alias/update` (12201): gives a friend a nickname (`{friendId, alias, imei}`,
/// PC `updateAlias`). An empty `alias` is not a removal; [`RemoveNickname`] is.
#[derive(Clone, PartialEq, Eq)]
pub struct UpdateNickname {
    pub friend_id: String,
    pub alias: String,
}

zalo_redact::redacted_debug!(
    struct UpdateNickname {}
);

impl ApiCall for UpdateNickname {
    const COMMAND_ID: u32 = 12201;
    const DOMAIN: DomainType = DomainType::Alias;
    const PATH: &'static str = "/api/alias/update";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("friendId", self.friend_id.as_str())
                .with("alias", self.alias.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {alias}/api/alias/remove` (12202): takes a nickname away (`{friendId}`, PC `removeAlias`).
#[derive(Clone, PartialEq, Eq)]
pub struct RemoveNickname {
    pub friend_id: String,
}

zalo_redact::redacted_debug!(
    struct RemoveNickname {}
);

impl ApiCall for RemoveNickname {
    const COMMAND_ID: u32 = 12202;
    const DOMAIN: DomainType = DomainType::Alias;
    const PATH: &'static str = "/api/alias/remove";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("friendId", self.friend_id.as_str()))
    }
}

/// `reason` of [`ReportAbuse`]: sensitive content (the PC's `STATUS_REPORT.SENSITIVE`).
pub const REPORT_SENSITIVE: i64 = 1;
/// Annoying (`ANOYING`).
pub const REPORT_ANNOYING: i64 = 2;
/// Scam (`FRAUDING`).
pub const REPORT_SCAM: i64 = 3;
/// Another reason; the text is then required (`0`, the dialog's "Other").
pub const REPORT_OTHER: i64 = 0;
/// `type` of a report about a person.
pub const REPORT_TYPE_USER: i64 = 2;
/// `type` of a report about a group.
pub const REPORT_TYPE_GROUP: i64 = 14;

/// `POST {profile}/api/social/profile/reportabuse` (31582): reports a person or a group. Params
/// `{uidTo, type, reason, content, imei}` (PC `reportUser`); `uidTo` is the bare id and `content`
/// the text of the "Other" reason (it may be empty for the three fixed ones).
///
/// The PC's newer dialog posts a multipart form to `report/abuse-v2` with attachments and
/// server-sent reasons; this is the plain form its older dialog still carries.
#[derive(Clone, PartialEq, Eq)]
pub struct ReportAbuse {
    pub to_id: String,
    pub group: bool,
    pub reason: i64,
    pub content: String,
}

zalo_redact::redacted_debug!(struct ReportAbuse { group, reason });

impl ApiCall for ReportAbuse {
    const COMMAND_ID: u32 = 31582;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/reportabuse";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("uidTo", self.to_id.as_str())
                .with(
                    "type",
                    if self.group {
                        REPORT_TYPE_GROUP
                    } else {
                        REPORT_TYPE_USER
                    },
                )
                .with("reason", self.reason)
                .with("content", self.content.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// The nickname `(friend id, alias)` pairs of an `alias/list` answer (`items[].userId`,
/// `.alias`), skipping empty ones.
pub fn nicknames(items: &[super::Alias]) -> Vec<(String, String)> {
    items
        .iter()
        .filter(|a| !a.alias.trim().is_empty() && !a.user_id.as_str().is_empty())
        .map(|a| (a.user_id.to_string(), a.alias.clone()))
        .collect()
}
