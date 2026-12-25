//! Disappearing messages (the official client's "TTL", `STR_VANISH_*`).
//!
//! A conversation has a time to live: every message sent in it after the setting disappears
//! that long after it was sent. The rules below are the PC bundle's (`compact-app-pc`):
//!
//! - the choices are `ttl.durations` = 1 hour, 1 day, 7 days, 14 days and "Never" (0);
//!   module `QFoy`, `p=[36e5,A,7*A,14*A,0]`, and the config `C` of module `WQki` `durations`;
//! - who may set it, module `BkFw` `g` (`canSetTTL`): not "My Documents" (`Send2Me`), not a
//!   community (not modelled here), and in a group only the creator (`In0l` `i`: `creatorId`,
//!   not the deputies). `ttl.support_group_size` is `Number.MAX_SAFE_INTEGER`, so there is no
//!   member limit;
//! - the line that tells about a change, `update_ttl` of the `conv_settings` control (`wt`,
//!   `Lt`; shown by `ni`, `STR_SET_TTL_INFO` and `STR_STOP_TTL_INFO`);
//! - a message with a ttl is alive while `now < ttl + (serverTime || sendDttm)`
//!   (`8Nax` `_predicateByTime`), and the countdown mark is `ceil(8 * remaining / ttl)` of an
//!   8-step circle (`e5U2` `J`);
//! - the duration text is moment's `humanize` with `{ss: 1, s: 60, m: 60, h: 24, d: 31, M: 12}`
//!   (`qQ5U` `c`) and "Never" for 0.
//!
//! The server-side calls are in `zalo_client::api::vanish`.
//!
//! Block sharing: in a conversation that has it on, messages are not forwarded or copied and
//! photos and videos are not saved (PC `STR_BLOCK_SHARING_STATUS_TIP`; files stay
//! downloadable, `STR_BLOCK_SHARING_ONBOARDING_NOTE_DOWNLOAD_FILE`). The setting is made on
//! another client; zalor only obeys it.

use crate::domain::AttachmentKind;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::ids::{ConvId, MsgId, Timestamp, UserId};

pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 24 * HOUR_MS;

/// The picker's choices, in the order shown (`ttl.durations`); 0 is "Never".
pub const DURATIONS_MS: [i64; 5] = [HOUR_MS, DAY_MS, 7 * DAY_MS, 14 * DAY_MS, 0];

/// The `serverId` prefix of the line that tells a ttl change: `ev:ttl:{ts}:{ttl}:{sub}:{actor}`.
pub const EVENT_PREFIX: &str = "ev:ttl:";

/// The units of [`humanize`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Second,
    Minute,
    Hour,
    Day,
    Month,
    Year,
}

/// `count` and `unit` of moment's `humanize` for `ms`, with the bundle's thresholds
/// (`{ss: 1, s: 60, m: 60, h: 24, d: 31, M: 12}`). `None` for 0 or less ("Never").
pub fn humanize(ms: i64) -> Option<(i64, Unit)> {
    if ms <= 0 {
        return None;
    }
    // moment rounds each step from the one before (`Math.round` on the ratio).
    let round = |n: i64, d: i64| (n + d / 2) / d;
    let seconds = round(ms, 1000);
    let minutes = round(seconds, 60);
    let hours = round(minutes, 60);
    let days = round(hours, 24);
    // moment: months = round(days / 30.4375 ...) through `daysToMonths`; whole months here.
    let months = (days * 1000 + 15_219) / 30_437;
    let years = round(months, 12);
    Some(if seconds <= 1 {
        (1, Unit::Second)
    } else if seconds < 60 {
        (seconds, Unit::Second)
    } else if minutes <= 1 {
        (1, Unit::Minute)
    } else if minutes < 60 {
        (minutes, Unit::Minute)
    } else if hours <= 1 {
        (1, Unit::Hour)
    } else if hours < 24 {
        (hours, Unit::Hour)
    } else if days <= 1 {
        (1, Unit::Day)
    } else if days < 31 {
        (days, Unit::Day)
    } else if months <= 1 {
        (1, Unit::Month)
    } else if months < 12 {
        (months, Unit::Month)
    } else if years <= 1 {
        (1, Unit::Year)
    } else {
        (years, Unit::Year)
    })
}

/// Why a conversation's ttl cannot be set (`BkFw` `p`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    /// "My Documents" (`Send2Me`): no row at all.
    SendToMe,
    /// Only the group's creator may (`STR_VANISH_ONLY_FOR_OWNER`).
    NotOwner,
}

/// Whether `message` has expired: it is alive while `now < ttl + ts` (`8Nax` `_predicateByTime`).
pub fn expired(ttl_ms: i64, ts: Timestamp, now_ms: i64) -> bool {
    ttl_ms > 0 && now_ms >= ts.millis().saturating_add(ttl_ms)
}

/// The countdown circle of a message: 0 (spent) to 8 (full), `ceil(8 * remaining / ttl)`
/// (`e5U2` `J`). The remaining time is clamped to `0..=ttl`.
pub fn progress(ttl_ms: i64, ts: Timestamp, now_ms: i64) -> u8 {
    if ttl_ms <= 0 {
        return 0;
    }
    let remaining = (ts.millis().saturating_add(ttl_ms) - now_ms).clamp(0, ttl_ms);
    // ceil(8 * remaining / ttl) without floats.
    let steps = (8 * i128::from(remaining) + i128::from(ttl_ms) - 1) / i128::from(ttl_ms);
    u8::try_from(steps).unwrap_or(8).min(8)
}

/// Milliseconds left of a message's life (never negative).
pub fn remaining_ms(ttl_ms: i64, ts: Timestamp, now_ms: i64) -> i64 {
    (ts.millis().saturating_add(ttl_ms) - now_ms).max(0)
}

/// A ttl change as the server reports it (a `conv_settings` control, or the answer to ours).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TtlChange {
    pub conv: ConvId,
    /// Milliseconds; 0 when turned off.
    pub ttl_ms: i64,
    pub actor: UserId,
    pub ts: Timestamp,
    /// `subAct`: 0 an ordinary change, 1 communities do not support it, 2 the zBusiness plan
    /// ended, 3 the group's owner changed (it is off now).
    pub sub_act: i64,
    /// `isMsgInfo`: whether the conversation gets a line for it.
    pub show_line: bool,
}

/// What the UI asks of the client ([`crate::Command::Vanish`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VanishCommand {
    /// Read the conversations that have a ttl.
    /// Reads in which chats sharing is blocked again; answered by
    /// [`crate::ClientEvent::Sharing`].
    LoadSharing,
    Load,
    /// Set the ttl of `conv` (0 for off).
    Set {
        conv: ConvId,
        ttl_ms: i64,
    },
    /// Messages of `conv` that expired and left the log: the client drops them from its own
    /// stores (the synced history and the search index built from it).
    Purge {
        conv: ConvId,
        ids: Vec<MsgId>,
    },
}

/// What the client tells the model ([`crate::ClientEvent::Vanish`]).
#[derive(Clone, PartialEq, Eq)]
pub enum VanishEvent {
    /// `autodelete/getConvers`: every conversation that has a ttl.
    Loaded(Vec<(ConvId, i64)>),
    /// A ttl was set, here or on another device.
    Changed(TtlChange),
    /// The ttl of messages that arrived (ms; 0 entries are not sent).
    MessageTtls(Vec<(MsgId, i64)>),
    /// A [`VanishCommand::Set`] failed; `reason` is the text to show.
    SetFailed { conv: ConvId, reason: String },
    /// The times could not be read and a message of `conv` goes all the same: with `ttl_ms`,
    /// the last known, or with none (0). Said once per chat.
    Unchecked { conv: ConvId, ttl_ms: i64 },
}

zalo_redact::redacted_debug!(
    enum VanishEvent {
        Loaded,
        Changed,
        MessageTtls,
        SetFailed,
        Unchecked,
    }
);

/// The ttl of a conversation and its messages.
#[derive(Clone, Debug, Default)]
pub struct Vanish {
    conv: HashMap<ConvId, i64>,
    /// Messages sent from this client, by row id (known when the row is made).
    by_uid: HashMap<u64, i64>,
    /// Messages the server told the ttl of, by message id.
    by_server: HashMap<MsgId, i64>,
    /// A change succeeded and the one-time introduction has not been seen yet.
    intro: bool,
    intro_seen: bool,
    /// When the next message of a window disappears.
    due: DueCache,
}

#[cfg(test)]
thread_local! {
    /// Windows looked through message by message on this thread.
    pub(crate) static SCANNED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The earliest end of life in each window, by [`crate::MessageWindow::stamp`]: finding it looks
/// at every message, and the model is asked after every batch of events.
#[derive(Clone, Debug, Default)]
pub(crate) struct DueCache(std::cell::RefCell<HashMap<u64, Option<i64>>>);

impl DueCache {
    /// What `find` said the last time for these messages, or says now.
    pub(crate) fn of(&self, stamp: u64, find: impl FnOnce() -> Option<i64>) -> Option<i64> {
        *self.0.borrow_mut().entry(stamp).or_insert_with(|| {
            #[cfg(test)]
            SCANNED.with(|n| n.set(n.get() + 1));
            find()
        })
    }

    /// Drops the answers for windows that are not there any more, once they are the most.
    pub(crate) fn keep(&self, stamps: impl ExactSizeIterator<Item = u64>) {
        let mut all = self.0.borrow_mut();
        if all.len() > 2 * stamps.len() + 16 {
            let stamps: std::collections::HashSet<u64> = stamps.collect();
            all.retain(|stamp, _| stamps.contains(stamp));
        }
    }

    /// A time to live was set or taken: nothing known holds.
    fn forget(&mut self) {
        self.0.get_mut().clear();
    }
}

/// The stored part ([`crate::Snapshot`]): conversation ttls and the ttl of messages by id, so a
/// restart still knows which cached messages expire.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VanishSnapshot {
    pub conversations: Vec<(ConvId, i64)>,
    pub messages: Vec<(MsgId, i64)>,
}

zalo_redact::redacted_debug!(
    struct VanishSnapshot {}
);

impl VanishSnapshot {
    pub fn is_empty(&self) -> bool {
        self.conversations.is_empty() && self.messages.is_empty()
    }
}

impl Vanish {
    /// The ttl of `conv` in milliseconds, 0 for none.
    pub fn conv_ttl(&self, conv: &ConvId) -> i64 {
        self.conv.get(conv).copied().unwrap_or(0)
    }

    /// The ttl of a message: its own, else (for rows from this client) the one set when it
    /// was made.
    pub fn message_ttl(&self, uid: u64, server_id: Option<&MsgId>) -> i64 {
        self.by_uid
            .get(&uid)
            .or_else(|| server_id.and_then(|id| self.by_server.get(id)))
            .copied()
            .unwrap_or(0)
    }

    /// Whether any message has a ttl (the sweep has nothing to do otherwise).
    pub fn any_message(&self) -> bool {
        !self.by_uid.is_empty() || !self.by_server.is_empty()
    }

    /// The introduction is due ("Disappearing messages", shown once after the first change).
    pub fn intro_due(&self) -> bool {
        self.intro
    }

    pub fn intro_done(&mut self) {
        self.intro = false;
        self.intro_seen = true;
    }

    pub(crate) fn set_conv(&mut self, conv: &ConvId, ttl_ms: i64) {
        if ttl_ms > 0 {
            self.conv.insert(conv.clone(), ttl_ms);
        } else {
            self.conv.remove(conv);
        }
    }

    pub(crate) fn replace_convs(&mut self, list: Vec<(ConvId, i64)>) {
        self.conv = list.into_iter().filter(|(_, t)| *t > 0).collect();
    }

    pub(crate) fn set_by_uid(&mut self, uid: u64, ttl_ms: i64) {
        if ttl_ms > 0 {
            self.due.forget();
            self.by_uid.insert(uid, ttl_ms);
        }
    }

    pub(crate) fn set_by_server(&mut self, id: MsgId, ttl_ms: i64) {
        if ttl_ms > 0 {
            self.due.forget();
            self.by_server.insert(id, ttl_ms);
        }
    }

    pub(crate) fn forget(&mut self, uid: u64, server_id: Option<&MsgId>) {
        self.due.forget();
        self.by_uid.remove(&uid);
        if let Some(id) = server_id {
            self.by_server.remove(id);
        }
    }

    /// A change of ours went through: the introduction is due once, and only for a ttl.
    pub(crate) fn changed(&mut self, ttl_ms: i64) {
        if ttl_ms > 0 && !self.intro_seen {
            self.intro = true;
        }
    }

    pub(crate) fn snapshot(&self) -> VanishSnapshot {
        let mut conversations: Vec<_> = self.conv.iter().map(|(c, t)| (c.clone(), *t)).collect();
        conversations.sort();
        let mut messages: Vec<_> = self
            .by_server
            .iter()
            .map(|(m, t)| (m.clone(), *t))
            .collect();
        messages.sort();
        VanishSnapshot {
            conversations,
            messages,
        }
    }

    pub(crate) fn due(&self) -> &DueCache {
        &self.due
    }

    pub(crate) fn restore(&mut self, snapshot: VanishSnapshot) {
        self.due.forget();
        for (conv, ttl) in snapshot.conversations {
            self.conv.entry(conv).or_insert(ttl);
        }
        for (id, ttl) in snapshot.messages {
            self.by_server.entry(id).or_insert(ttl);
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The id of the line that tells a ttl change.
pub fn event_id(change: &TtlChange) -> MsgId {
    MsgId::new(format!(
        "{EVENT_PREFIX}{}:{}:{}:{}",
        change.ts.millis(),
        change.ttl_ms,
        change.sub_act,
        change.actor
    ))
}

/// What an [`event_id`] says: `(ttl in ms, subAct, actor)`.
pub fn parse_event_id(id: &MsgId) -> Option<(i64, i64, UserId)> {
    let rest = id.as_str().strip_prefix(EVENT_PREFIX)?;
    let mut parts = rest.splitn(4, ':');
    let _ts = parts.next()?;
    let ttl = parts.next()?.parse().ok()?;
    let sub = parts.next()?.parse().ok()?;
    Some((ttl, sub, UserId::new(parts.next()?)))
}

/// The English text of the line, the fallback of the line kept in the log
/// ([`crate::system_line`]); the window words it in the language of the app (`STR_SET_TTL_INFO`,
/// `STR_STOP_TTL_INFO`).
pub fn english_line(actor: &str, ttl_ms: i64) -> String {
    match humanize(ttl_ms) {
        Some((n, unit)) => format!(
            "{actor} set the disappearing time for messages to {n} {}.",
            unit_word(n, unit)
        ),
        None => format!("{actor} stopped disappearing messages."),
    }
}

fn unit_word(n: i64, unit: Unit) -> &'static str {
    let (one, many) = match unit {
        Unit::Second => ("second", "seconds"),
        Unit::Minute => ("minute", "minutes"),
        Unit::Hour => ("hour", "hours"),
        Unit::Day => ("day", "days"),
        Unit::Month => ("month", "months"),
        Unit::Year => ("year", "years"),
    };
    if n == 1 { one } else { many }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharingEvent {
    /// Every conversation with block sharing on (replaces what was known).
    Loaded(Vec<ConvId>),
    /// One conversation turned it on or off.
    Changed { conv: ConvId, blocked: bool },
    /// The list could not be read.
    Failed,
}

/// Whether block sharing keeps an attachment of this kind off the disk: photos and videos.
/// Files and voice messages stay downloadable.
pub fn protected(kind: AttachmentKind) -> bool {
    matches!(
        kind,
        AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } | AttachmentKind::Video { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_offers_the_bundles_durations() {
        assert_eq!(
            DURATIONS_MS,
            [3_600_000, 86_400_000, 604_800_000, 1_209_600_000, 0]
        );
    }

    #[test]
    fn humanize_matches_the_thresholds() {
        assert_eq!(humanize(0), None);
        assert_eq!(humanize(HOUR_MS), Some((1, Unit::Hour)));
        assert_eq!(humanize(DAY_MS), Some((1, Unit::Day)));
        assert_eq!(humanize(7 * DAY_MS), Some((7, Unit::Day)));
        assert_eq!(humanize(14 * DAY_MS), Some((14, Unit::Day)));
        assert_eq!(humanize(1_000), Some((1, Unit::Second)));
        assert_eq!(humanize(59_000), Some((59, Unit::Second)));
        assert_eq!(humanize(60_000), Some((1, Unit::Minute)));
        assert_eq!(humanize(90 * 60_000), Some((2, Unit::Hour)));
        assert_eq!(humanize(23 * HOUR_MS), Some((23, Unit::Hour)));
        assert_eq!(humanize(30 * DAY_MS), Some((30, Unit::Day)));
        assert_eq!(humanize(45 * DAY_MS), Some((1, Unit::Month)));
        assert_eq!(humanize(400 * DAY_MS), Some((1, Unit::Year)));
    }

    #[test]
    fn a_message_lives_until_ttl_after_its_time() {
        let ts = Timestamp(1_000_000);
        assert!(!expired(HOUR_MS, ts, 1_000_000 + HOUR_MS - 1));
        assert!(expired(HOUR_MS, ts, 1_000_000 + HOUR_MS));
        assert!(!expired(0, ts, i64::MAX));
    }

    #[test]
    fn the_circle_counts_down_in_eight_steps() {
        let ts = Timestamp(0);
        assert_eq!(progress(HOUR_MS, ts, 0), 8);
        assert_eq!(progress(HOUR_MS, ts, 1), 8);
        assert_eq!(progress(HOUR_MS, ts, HOUR_MS / 2), 4);
        assert_eq!(progress(HOUR_MS, ts, HOUR_MS - 1), 1);
        assert_eq!(progress(HOUR_MS, ts, HOUR_MS), 0);
        assert_eq!(progress(HOUR_MS, ts, 2 * HOUR_MS), 0);
        // Before its time (a clock a little behind the server's): still full.
        assert_eq!(progress(HOUR_MS, Timestamp(10_000), 0), 8);
    }

    #[test]
    fn the_event_id_round_trips() {
        let change = TtlChange {
            conv: ConvId::new("g:1"),
            ttl_ms: DAY_MS,
            actor: UserId::new("42"),
            ts: Timestamp(5),
            sub_act: 0,
            show_line: true,
        };
        let id = event_id(&change);
        assert_eq!(id.as_str(), "ev:ttl:5:86400000:0:42");
        assert_eq!(parse_event_id(&id), Some((DAY_MS, 0, UserId::new("42"))));
        assert_eq!(parse_event_id(&MsgId::new("123")), None);
    }

    #[test]
    fn the_english_line() {
        assert_eq!(
            english_line("An", DAY_MS),
            "An set the disappearing time for messages to 1 day."
        );
        assert_eq!(
            english_line("An", 14 * DAY_MS),
            "An set the disappearing time for messages to 14 days."
        );
        assert_eq!(english_line("An", 0), "An stopped disappearing messages.");
    }
}
