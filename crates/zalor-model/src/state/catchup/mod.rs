//! "Catch up": what is new since the last visit, who is waiting for an answer, what happened in
//! a chat while away and which chats to suggest. All of it is worked out from what is already
//! here, by the plain rules of [`rules`]; nothing is asked of anyone and nothing is kept but the
//! ids and times of [`crate::organizer::catchup`].
//!
//! Hidden, archived and snoozed chats are in none of it.

mod digest;
mod page;
pub mod rules;
mod suggest;
#[cfg(test)]
mod tests;
mod waiting;

pub use digest::AwayDigest;
pub use page::{CatchUpItem, CatchUpWhy, Summary, Tally};
pub use waiting::{Waiting, WaitingList};

use super::State;
use crate::MessageWindow;
use crate::domain::{Conversation, SpecialChat};
use crate::event::Command;
use crate::ids::{ConvId, Timestamp};
use crate::organizer::catchup::CatchUpData;

const DAY_MS: i64 = 86_400_000;

/// The key of a chat's lines on the page.
pub fn chat_key(conv: &ConvId) -> String {
    format!("c:{}", conv.as_str())
}

/// The key of a chat's "waiting" line.
pub fn waiting_key(conv: &ConvId) -> String {
    format!("w:{}", conv.as_str())
}

impl State {
    pub fn catch_up_data(&self) -> &CatchUpData {
        &self.organizer.catchup
    }

    /// Whether anything of `conv` may be on the page.
    fn catches_up(&self, c: &Conversation) -> bool {
        c.special != SpecialChat::MyCloud && !self.is_hidden(&c.id) && !self.is_set_aside(&c.id)
    }

    /// Marks the line `key` as handled up to `stamp`; the old mark, for
    /// [`Self::restore_catch_up_mark`].
    pub fn mark_catch_up(&mut self, key: &str, stamp: i64) -> Option<i64> {
        let mut before = None;
        self.organize(|o| {
            before = o.catchup.set_mark(key, Some(stamp));
            before != Some(stamp)
        });
        before
    }

    /// Takes a mark back.
    pub fn restore_catch_up_mark(&mut self, key: &str, before: Option<i64>) {
        self.organize(|o| o.catchup.set_mark(key, before) != before);
    }

    /// Clears the unread mark of `conv` after "Mark as read" on the page, unless something
    /// arrived after `stamp`, which then stays unread. The sender is told ("seen") only with
    /// [`CatchUpData::send_seen`]; otherwise the mark goes on the account's own devices only.
    pub fn read_from_catch_up(&mut self, conv: &ConvId, stamp: i64) -> Vec<Command> {
        let fresh = self
            .conversation(conv)
            .is_none_or(|c| c.last_activity.millis() > stamp || !c.has_unread());
        if fresh || self.is_hidden(conv) {
            return Vec::new();
        }
        // With no message loaded there is nothing to send a receipt for: the mark still goes.
        let receipt = (self.windows.get(conv))
            .and_then(MessageWindow::newest_server_id)
            .is_some();
        if self.organizer.catchup.send_seen && receipt {
            self.mark_conversation_read(conv)
        } else {
            self.mark_unread(conv, false).into_iter().collect()
        }
    }

    pub fn set_send_seen_on_catch_up(&mut self, on: bool) {
        self.organize(|o| std::mem::replace(&mut o.catchup.send_seen, on) != on);
    }

    /// Gives a summary every day at `minute` after local midnight, or none. `given` is today's
    /// day number when that time has passed already, so that the first one comes tomorrow.
    pub fn set_daily_summary(&mut self, minute: Option<u16>, given: i64) {
        let minute = minute.filter(|m| *m < 24 * 60);
        self.organize(|o| {
            let changed = o.catchup.summary_minute != minute;
            o.catchup.summary_minute = minute;
            o.catchup.summary_day = o.catchup.summary_day.max(given);
            changed
        });
    }

    /// The page was left.
    pub fn visited_catch_up(&mut self, now: Timestamp) {
        self.organize(|o| std::mem::replace(&mut o.catchup.visited, now.millis()) != now.millis());
    }

    /// Takes the daily summary of the local day `day`, once: `None` when it was given already or
    /// there is nothing to say.
    pub fn take_daily_summary(
        &mut self,
        day: i64,
        now: Timestamp,
        utc_offset_s: i32,
        muted: &dyn Fn(&ConvId) -> bool,
    ) -> Option<Summary> {
        // Before the chats and the hidden ones are known there is nothing to count, and the day
        // must not be used up by that.
        if self.account().is_none()
            || self.hidden_withheld()
            || self.conversations.is_empty()
            || self.organizer.catchup.summary_day >= day
        {
            return None;
        }
        let summary = self.catch_up_summary(now, utc_offset_s, muted);
        self.organize(|o| {
            o.catchup.summary_day = day;
            true
        });
        (!summary.is_empty()).then_some(summary)
    }
}
