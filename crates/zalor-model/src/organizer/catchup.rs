//! What "Catch up" keeps on this device (ids and times only, never message text): what was
//! marked as handled, how much the account writes to whom, and the two switches. Part of
//! [`super::Organizer`], so it is stored per account and goes at sign-out.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::{ConvId, Timestamp};

/// Most "handled" marks kept; the oldest go first.
pub const MAX_MARKS: usize = 2000;
/// Most chats whose use is counted; the least used go first.
pub const MAX_USED: usize = 200;
/// The use of a chat counts half after this long.
const HALF_LIFE_MS: i64 = 14 * 86_400_000;
/// One message, in [`Use::score`] units.
const ONE: u64 = 1000;

/// How much the account wrote in a chat lately.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Use {
    score: u64,
    last: i64,
}

impl Use {
    /// The score at `now`: halved for every [`HALF_LIFE_MS`] since the last use.
    pub fn at(self, now: i64) -> u64 {
        let age = now.saturating_sub(self.last).max(0);
        let halves = u32::try_from(age / HALF_LIFE_MS).unwrap_or(u32::MAX);
        let score = self.score.checked_shr(halves).unwrap_or(0);
        // Linear between two halvings: no floating point, and it never rises with age.
        let rest = u64::try_from(age % HALF_LIFE_MS).unwrap_or(0);
        let half = u64::try_from(HALF_LIFE_MS).unwrap_or(1);
        score - (score / 2).saturating_mul(rest) / half
    }
}

/// Everything of [`super::Organizer::catchup`].
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatchUpData {
    /// When the page was last left.
    pub visited: i64,
    /// Lines handled, by line key, up to this time.
    pub marks: BTreeMap<String, i64>,
    pub used: BTreeMap<ConvId, Use>,
    /// No suggested chats, and no counting.
    pub suggestions_off: bool,
    /// Marking as read on the page also tells the sender ("seen").
    pub send_seen: bool,
    /// The minute after local midnight of the daily summary; `None`: no summary.
    pub summary_minute: Option<u16>,
    /// The day (days since 1970, local) the daily summary was last given.
    pub summary_day: i64,
}

zalo_redact::redacted_debug!(struct CatchUpData { visited, suggestions_off, send_seen });

impl CatchUpData {
    /// Whether the line `key` is handled as far as `stamp`.
    pub fn handled(&self, key: &str, stamp: i64) -> bool {
        self.marks.get(key).is_some_and(|at| *at >= stamp)
    }

    /// Puts the mark of `key` to `stamp` (`None`: takes it away) and returns the old one.
    pub fn set_mark(&mut self, key: &str, stamp: Option<i64>) -> Option<i64> {
        let before = match stamp {
            Some(stamp) => self.marks.insert(key.to_owned(), stamp),
            None => self.marks.remove(key),
        };
        while self.marks.len() > MAX_MARKS {
            let Some(oldest) = (self.marks.iter())
                .filter(|(k, _)| *k != key)
                .min_by_key(|(_, at)| **at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.marks.remove(&oldest);
        }
        before
    }

    /// Counts one message the account sent to `conv` at `now`.
    pub fn count_use(&mut self, conv: &ConvId, now: Timestamp) {
        if self.suggestions_off {
            return;
        }
        let now = now.millis();
        let entry = self.used.entry(conv.clone()).or_default();
        *entry = Use {
            score: entry.at(now).saturating_add(ONE),
            last: now.max(entry.last),
        };
        if self.used.len() > MAX_USED
            && let Some(least) = (self.used.iter())
                .filter(|(c, _)| *c != conv)
                .min_by_key(|(_, u)| (u.at(now), u.last))
                .map(|(c, _)| c.clone())
        {
            self.used.remove(&least);
        }
    }

    /// Takes in what a cache holds, keeping what changed since start-up.
    pub(crate) fn merge_cached(&mut self, cached: Self) {
        self.visited = self.visited.max(cached.visited);
        self.summary_day = self.summary_day.max(cached.summary_day);
        self.suggestions_off |= cached.suggestions_off;
        self.send_seen |= cached.send_seen;
        self.summary_minute = self.summary_minute.or(cached.summary_minute);
        for (key, at) in cached.marks {
            let mine = self.marks.entry(key).or_insert(at);
            *mine = (*mine).max(at);
        }
        if !self.suggestions_off {
            for (conv, used) in cached.used {
                self.used.entry(conv).or_insert(used);
            }
        } else {
            self.used.clear();
        }
    }
}
