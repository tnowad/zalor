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

mod polls;
pub use polls::*;
mod topics;
pub use topics::*;
mod reminders;
pub use reminders::*;
mod pins;
pub use pins::*;

use super::{from_value_lenient, types};
use serde::Deserialize;
use serde::de::{self, Deserializer};
use serde_json::Value;

use super::ApiCall;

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

#[cfg(test)]
mod tests;
