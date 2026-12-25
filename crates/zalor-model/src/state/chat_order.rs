//! The order of the chat list: pinned first (highest pin first), then by last activity, newest
//! first, then by id.
//!
//! A message moves one chat, so [`State::reposition`] takes that one out and puts it back by
//! binary search; [`State::resort`] sorts everything, for changes to many chats at once. Each
//! listed chat's [`SortKey`] is kept with the order, so the chat to move is found by binary search
//! too, and comparing two chats does not work out their times again.

use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};

use super::State;
use crate::domain::Conversation;
use crate::ids::{ConvId, Timestamp};

/// What a chat is placed by, smallest first: its pin, then its time.
pub(super) type SortKey = (Reverse<Option<i64>>, Reverse<Timestamp>);

fn compare(a: (SortKey, &ConvId), b: (SortKey, &ConvId)) -> Ordering {
    #[cfg(test)]
    tests::COMPARISONS.with(|n| n.set(n.get() + 1));
    a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1))
}

impl State {
    /// A contact opened to write to is not listed until a message is there.
    fn listed(&self, c: &Conversation) -> bool {
        !(c.last_message.is_none() && self.contacts.drafts.contains(&c.id))
    }

    fn sort_key(&self, c: &Conversation) -> SortKey {
        // A draft counts like a message from when it was started (the original sorts by
        // `max(messageTime, draftTime)`).
        let reacted = self.list.reaction_lines.get(&c.id).map(|l| l.bumped);
        let woke = self.arrangement.woken.get(&c.id).map(|w| w.at);
        let time = c
            .last_activity
            .max(self.drafts.sort_time(&c.id))
            .max(reacted.unwrap_or_default())
            .max(woke.unwrap_or_default());
        (Reverse(c.pin_ts), Reverse(time))
    }

    /// Where `(key, id)` is in the order, or where it goes.
    fn place_of(&self, key: SortKey, id: &ConvId) -> Result<usize, usize> {
        let keys = &self.sort_keys;
        self.order
            .binary_search_by(|other| compare((keys[other], other), (key, id)))
    }

    /// Puts `conv`, and nothing else, where it belongs now: the only chat whose key or whose
    /// being listed may have changed.
    pub(crate) fn reposition(&mut self, conv: &ConvId) {
        let id = self
            .sort_keys
            .get(conv)
            .and_then(|key| self.place_of(*key, conv).ok())
            .map(|at| self.order.remove(at));
        let Some(c) = self.conversations.get(conv).filter(|c| self.listed(c)) else {
            self.sort_keys.remove(conv);
            return;
        };
        let key = self.sort_key(c);
        let id = id.unwrap_or_else(|| c.id.clone());
        // Kept before the search: the other keys are read from the same map.
        self.sort_keys.insert(id.clone(), key);
        let at = self.place_of(key, &id).unwrap_or_else(|at| at);
        self.order.insert(at, id);
    }

    /// Orders the whole chat list. It sorts the order it already has in place: nearly sorted
    /// input takes one pass, and no id of a chat already listed is cloned.
    pub(crate) fn resort(&mut self) {
        let mut keys = std::mem::take(&mut self.sort_keys);
        keys.clear();
        keys.extend(
            self.conversations
                .values()
                .filter(|c| self.listed(c))
                .map(|c| (c.id.clone(), self.sort_key(c))),
        );
        let mut order = std::mem::take(&mut self.order);
        order.retain(|id| keys.contains_key(id));
        // The ids are unique, so a matching count means nothing is missing.
        if order.len() != keys.len() {
            let have: HashSet<&ConvId> = order.iter().collect();
            let missing: Vec<ConvId> = keys
                .keys()
                .filter(|id| !have.contains(id))
                .cloned()
                .collect();
            order.extend(missing);
        }
        sort(&mut order, &keys);
        self.order = order;
        self.sort_keys = keys;
    }
}

#[cfg(any(test, feature = "order-check"))]
impl State {
    /// Panics if a change to what a chat is placed by was not followed by
    /// [`State::reposition`] or [`State::resort`].
    pub(super) fn check_order(&self) {
        let listed = self
            .conversations
            .values()
            .filter(|c| self.listed(c))
            .count();
        assert_eq!(
            self.order.len(),
            listed,
            "the listed chats are not the order"
        );
        assert_eq!(self.sort_keys.len(), listed, "a key of a chat that is gone");
        let mut before: Option<(SortKey, &ConvId)> = None;
        for id in &self.order {
            let c = self.conversations.get(id).filter(|c| self.listed(c));
            let key = c.map(|c| self.sort_key(c));
            let stale = "a chat was changed without being repositioned";
            assert!(
                key.is_some() && self.sort_keys.get(id) == key.as_ref(),
                "{stale}"
            );
            let here = key.map(|key| (key, id));
            assert!(before < here, "the chat list is out of order");
            before = here;
        }
    }
}

fn sort(order: &mut [ConvId], keys: &HashMap<ConvId, SortKey>) {
    order.sort_by(|a, b| compare((keys[a], a), (keys[b], b)));
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::Cell;

    thread_local! {
        /// Chats compared with each other on this thread.
        pub(in crate::state) static COMPARISONS: Cell<u64> = const { Cell::new(0) };
    }
}
