//! Per-conversation mute: how long, and who is muted.
//!
//! The settings file keeps the list, and the app mirrors it on the server like the official
//! client does: the account's mutes are read at sign-in (`GET /api/social/profile/getmute`), a
//! mute or unmute made here is written (`POST /api/social/profile/setmute`) and the ones other
//! devices make arrive as `mute` controls (`docs/re/chat-list-actions.md` §10). The list the
//! window shows is this one. A muted conversation shows the grey badge and a bell in the chat
//! list, raises no notification and stays out of the tray's count.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

/// "Until turned on again": the end time of a mute that never ends.
pub const FOREVER: i64 = i64::MAX;

/// The durations the official client offers (`STR_MUTE_ONE_HOURS`, `STR_MUTE_FOUR_HOUR`,
/// `STR_MUTE_TO_8_AM`, `STR_MUTE_NO_LIMIT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuteChoice {
    OneHour,
    FourHours,
    Until8Am,
    Forever,
}

impl MuteChoice {
    pub const ALL: [Self; 4] = [
        Self::OneHour,
        Self::FourHours,
        Self::Until8Am,
        Self::Forever,
    ];

    /// The language key of the menu entry.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::OneHour => "mute.one_hour",
            Self::FourHours => "mute.four_hours",
            Self::Until8Am => "mute.until_8am",
            Self::Forever => "mute.forever",
        }
    }

    /// When a mute chosen at `now` ends, in milliseconds since the epoch. "Until 8:00" is the
    /// next 8:00 in local time, tomorrow's if it is already past.
    pub fn until(self, now: DateTime<Local>) -> i64 {
        match self {
            Self::OneHour => (now + Duration::hours(1)).timestamp_millis(),
            Self::FourHours => (now + Duration::hours(4)).timestamp_millis(),
            Self::Forever => FOREVER,
            Self::Until8Am => {
                let eight = NaiveTime::from_hms_opt(8, 0, 0).unwrap_or_default();
                let mut day = now.date_naive();
                loop {
                    // `earliest`: a missing local 8:00 (a time zone change) gives no result and
                    // the next day is tried.
                    if let Some(at) = Local.from_local_datetime(&day.and_time(eight)).earliest()
                        && at > now
                    {
                        return at.timestamp_millis();
                    }
                    day = day.succ_opt().unwrap_or(day);
                    if day > now.date_naive() + Duration::days(3) {
                        return (now + Duration::hours(12)).timestamp_millis();
                    }
                }
            }
        }
    }
}

/// Muted conversations and when each mute ends.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MuteList(BTreeMap<String, i64>);

impl MuteList {
    pub fn is_muted(&self, conv: &str, now_ms: i64) -> bool {
        self.0.get(conv).is_some_and(|until| *until > now_ms)
    }

    /// When the mute of `conv` ends, if it is muted at `now_ms`.
    pub fn until(&self, conv: &str, now_ms: i64) -> Option<i64> {
        self.0.get(conv).copied().filter(|until| *until > now_ms)
    }

    pub fn mute(&mut self, conv: &str, until_ms: i64) {
        self.0.insert(conv.to_owned(), until_ms);
    }

    /// When the mute of `conv` ends, ended or not.
    pub fn end_of(&self, conv: &str) -> Option<i64> {
        self.0.get(conv).copied()
    }

    /// The mutes that are still on at `now_ms`.
    pub fn active(&self, now_ms: i64) -> impl Iterator<Item = (&String, &i64)> {
        self.0.iter().filter(move |(_, until)| **until > now_ms)
    }

    pub fn unmute(&mut self, conv: &str) {
        self.0.remove(conv);
    }

    /// Drops mutes that have ended. Returns whether anything went.
    pub fn prune(&mut self, now_ms: i64) -> bool {
        let before = self.0.len();
        self.0.retain(|_, until| *until > now_ms);
        self.0.len() != before
    }

    /// `(conversation id, end of the mute)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &i64)> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// What still notifies from one muted conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct MuteExceptions {
    /// Messages that mention the account.
    pub me: bool,
    /// Messages that mention everyone (`@All`).
    pub all: bool,
    /// Due reminders.
    pub reminders: bool,
}

/// The conversations with a choice of their own, by id. One without an entry follows the
/// global "mentions in muted groups" switch and lets no reminder through.
pub type ExceptionList = BTreeMap<String, MuteExceptions>;

/// What gets through the mute of `conv`.
pub fn exceptions_of(list: &ExceptionList, conv: &str, mentions_default: bool) -> MuteExceptions {
    list.get(conv).copied().unwrap_or(MuteExceptions {
        me: mentions_default,
        all: mentions_default,
        reminders: false,
    })
}

/// [`ExceptionList`] and the global switch for the row menus of one frame.
pub(crate) fn publish_exceptions(
    ctx: &egui::Context,
    list: &Arc<ExceptionList>,
    mentions_default: bool,
) {
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::NULL.with("zalor-mute-exceptions"),
            (Arc::clone(list), mentions_default),
        );
    });
}

/// What gets through the mute of `conv`, as published for this frame.
pub(crate) fn published_exceptions(ctx: &egui::Context, conv: &str) -> MuteExceptions {
    let published = ctx.data(|d| {
        d.get_temp::<(Arc<ExceptionList>, bool)>(egui::Id::NULL.with("zalor-mute-exceptions"))
    });
    match published {
        Some((list, default)) => exceptions_of(&list, conv, default),
        None => exceptions_of(&ExceptionList::new(), conv, true),
    }
}

/// The mute list for the widgets of one frame (egui's temporary data).
pub(crate) fn publish(ctx: &egui::Context, list: &Arc<MuteList>) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("zalor-mutes"), Arc::clone(list)));
}

/// Whether `conv` is muted now, as published for this frame.
pub(crate) fn is_muted(ctx: &egui::Context, conv: &str, now_ms: i64) -> bool {
    ctx.data(|d| d.get_temp::<Arc<MuteList>>(egui::Id::NULL.with("zalor-mutes")))
        .is_some_and(|list| list.is_muted(conv, now_ms))
}

/// A mute decision from the chat list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MuteRequest {
    pub conv: String,
    /// `None` turns notifications back on.
    pub choice: Option<MuteChoice>,
    /// Set: change only what gets through the mute, not the mute itself.
    pub exceptions: Option<MuteExceptions>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(h: u32, m: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 6, 15, h, m, 0)
            .earliest()
            .expect("a valid local time")
    }

    #[test]
    fn durations() {
        let now = local(14, 30);
        let ms = |c: MuteChoice| c.until(now);
        assert_eq!(ms(MuteChoice::OneHour), now.timestamp_millis() + 3_600_000);
        assert_eq!(
            ms(MuteChoice::FourHours),
            now.timestamp_millis() + 4 * 3_600_000
        );
        assert_eq!(ms(MuteChoice::Forever), FOREVER);
    }

    #[test]
    fn until_8am_is_the_next_8am() {
        let evening = local(22, 0);
        let morning = MuteChoice::Until8Am.until(evening);
        let at = Local.timestamp_millis_opt(morning).unwrap();
        assert_eq!(at.format("%H:%M").to_string(), "08:00");
        assert_eq!(at.date_naive(), evening.date_naive().succ_opt().unwrap());
        // Before 8:00 the same day's.
        let early = local(6, 15);
        let at = Local
            .timestamp_millis_opt(MuteChoice::Until8Am.until(early))
            .unwrap();
        assert_eq!(at.date_naive(), early.date_naive());
        // Exactly 8:00 already is past.
        let exact = local(8, 0);
        assert!(MuteChoice::Until8Am.until(exact) > exact.timestamp_millis());
    }

    #[test]
    fn list_expires_and_serializes() {
        let mut list = MuteList::default();
        list.mute("a", 1_000);
        list.mute("b", FOREVER);
        assert!(list.is_muted("a", 999));
        assert!(!list.is_muted("a", 1_000));
        assert!(list.is_muted("b", i64::MAX - 1));
        assert!(!list.is_muted("c", 0));
        assert_eq!(list.until("a", 500), Some(1_000));
        let json = serde_json::to_string(&list).unwrap();
        assert_eq!(json, r#"{"a":1000,"b":9223372036854775807}"#);
        assert_eq!(serde_json::from_str::<MuteList>(&json).unwrap(), list);
        assert!(list.prune(2_000));
        assert_eq!(list.len(), 1);
        list.unmute("b");
        assert!(list.is_empty());
    }
}
