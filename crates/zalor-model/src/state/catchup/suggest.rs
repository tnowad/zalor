//! Chats suggested when starting a forward or a new chat, by the account's own use on this
//! device.

use super::State;
use crate::domain::ConversationKind;
use crate::ids::{ConvId, Timestamp};

/// The score from which somebody counts as written to often: about two messages lately.
const FREQUENT: u64 = 2000;
/// Most people who count as frequent.
const MAX_FREQUENT: usize = 10;

impl State {
    /// The account sent something to `conv`.
    pub(crate) fn count_use(&mut self, conv: &ConvId, now: Timestamp) {
        if !self.organizer.catchup.suggestions_off {
            self.organize(|o| {
                o.catchup.count_use(conv, now);
                true
            });
        }
    }

    fn by_use(&self, now: Timestamp) -> Vec<(u64, ConvId)> {
        let mut all: Vec<(u64, ConvId)> = self
            .catch_up_data()
            .used
            .iter()
            .filter(|(conv, _)| self.conversation(conv).is_some() && !self.is_hidden(conv))
            .map(|(conv, used)| (used.at(now.millis()), conv.clone()))
            .filter(|(score, _)| *score > 0)
            .collect();
        all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        all
    }

    /// Up to `n` chats to suggest, the most used first; none while suggestions are off.
    pub fn suggested_chats(&self, now: Timestamp, n: usize) -> Vec<ConvId> {
        if self.hidden_withheld() {
            return Vec::new();
        }
        self.by_use(now)
            .into_iter()
            .take(n)
            .map(|(_, c)| c)
            .collect()
    }

    /// The people the account writes to often.
    pub(super) fn frequent_people(&self, now: Timestamp) -> Vec<ConvId> {
        self.by_use(now)
            .into_iter()
            .filter(|(score, _)| *score >= FREQUENT)
            .map(|(_, conv)| conv)
            .filter(|conv| {
                self.conversation(conv)
                    .is_some_and(|c| matches!(c.kind, ConversationKind::Direct { .. }))
            })
            .take(MAX_FREQUENT)
            .collect()
    }

    /// Switches suggested chats; off also forgets what was counted.
    pub fn set_suggestions(&mut self, on: bool) {
        self.organize(|o| {
            let changed = o.catchup.suggestions_off == on;
            o.catchup.suggestions_off = !on;
            if !on {
                o.catchup.used.clear();
            }
            changed
        });
    }

    /// Forgets how much the account wrote to whom.
    pub fn clear_suggestions(&mut self) {
        self.organize(|o| {
            let had = !o.catchup.used.is_empty();
            o.catchup.used.clear();
            had
        });
    }
}
