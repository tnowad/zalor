//! Messages marked important or urgent when sending, like Zalo PC (`important_msg_config`,
//! `metaData.urgency`). The server turns the feature on per account; a mark applies to the next
//! text message only. The PC limits marks per day, and per 1-1 chat to one every few minutes:
//! past a limit the message goes out as a normal one, with a notice.

use std::collections::HashMap;

use crate::ids::{ConvId, LocalId};

/// The mark (`URGENCY_MODE`; the value is what goes on the wire).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    Important,
    /// The recipient is notified 5 times in 10 minutes.
    Urgent,
}

impl Urgency {
    pub fn code(self) -> i64 {
        match self {
            Self::Important => 1,
            Self::Urgent => 2,
        }
    }
}

/// `important_msg_config`, with the PC client's defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UrgencyConfig {
    /// `enable_mark_urgency`: off until the server turns it on.
    pub enabled: bool,
    /// `limit_send_11`: marked messages per day; -1 means no limit (and no gap either).
    pub per_day: i64,
    /// `gap_send_11`: milliseconds between two marked messages in one 1-1 chat.
    pub gap_ms: i64,
}

impl Default for UrgencyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            per_day: 30,
            gap_ms: 600_000,
        }
    }
}

/// Why a mark was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrgencyRefused {
    /// The day's allowance (this many) is used up.
    DailyLimit(i64),
    /// The chat had a marked message less than this many milliseconds ago.
    TooSoon(i64),
}

/// The marks' state: the server's settings, what is armed, what was used.
#[derive(Clone, Debug, Default)]
pub struct Urgencies {
    pub(crate) config: UrgencyConfig,
    armed: HashMap<ConvId, Urgency>,
    /// The day the count is for, and the count.
    used: (i64, i64),
    last_direct: HashMap<ConvId, i64>,
    sent: HashMap<LocalId, Urgency>,
}

impl Urgencies {
    pub fn armed(&self, conv: &ConvId) -> Option<Urgency> {
        self.armed.get(conv).copied()
    }

    /// Arms `mark` for `conv`'s next message; `None` or the armed mark again disarms.
    pub(crate) fn toggle(&mut self, conv: &ConvId, mark: Option<Urgency>) {
        match mark {
            Some(m) if self.armed(conv) != Some(m) => {
                self.armed.insert(conv.clone(), m);
            }
            _ => {
                self.armed.remove(conv);
            }
        }
    }

    /// Whether another mark may be sent now. `day` numbers the local calendar day, `now` is in
    /// milliseconds.
    pub(crate) fn check(
        &mut self,
        conv: &ConvId,
        group: bool,
        day: i64,
        now: i64,
    ) -> Result<(), UrgencyRefused> {
        if self.used.0 != day {
            self.used = (day, 0);
        }
        let UrgencyConfig {
            per_day, gap_ms, ..
        } = self.config;
        if per_day == -1 {
            return Ok(());
        }
        if self.used.1 >= per_day {
            return Err(UrgencyRefused::DailyLimit(per_day));
        }
        let soon = self
            .last_direct
            .get(conv)
            .is_some_and(|t| now - t <= gap_ms);
        if !group && soon {
            return Err(UrgencyRefused::TooSoon(gap_ms));
        }
        Ok(())
    }

    pub(crate) fn record(
        &mut self,
        conv: &ConvId,
        group: bool,
        now: i64,
        local_id: LocalId,
        mark: Urgency,
    ) {
        self.used.1 += 1;
        if !group {
            self.last_direct.insert(conv.clone(), now);
        }
        self.sent.insert(local_id, mark);
    }

    /// The mark the pending message `local_id` was sent with (for a retry).
    pub(crate) fn sent(&self, local_id: LocalId) -> Option<Urgency> {
        self.sent.get(&local_id).copied()
    }
}
