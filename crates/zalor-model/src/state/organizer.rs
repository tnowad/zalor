//! [`State`]'s local organizer ([`crate::organizer`]). Nothing here sends a command.

use super::State;
use crate::ids::{ConvId, Timestamp};
use crate::organizer::Organizer;
use crate::starred::{StarredMessage, starrable};

impl State {
    pub fn organizer(&self) -> &Organizer {
        &self.organizer
    }

    /// Changes the organizer; `change` says whether it did. Nothing while nobody is signed in.
    pub fn organize(&mut self, change: impl FnOnce(&mut Organizer) -> bool) -> bool {
        if self.account().is_none() {
            return false;
        }
        let changed = change(&mut self.organizer);
        if changed {
            self.mark_changed();
        }
        changed
    }

    /// Adds the message with row id `uid` of `conv` to the collection `id`. Only what could be
    /// starred, and no disappearing message: the copy would outlive it.
    pub fn collect_message(&mut self, id: u64, conv: &ConvId, uid: u64, now: Timestamp) -> bool {
        let Some(item) = self.collectable(conv, uid, now) else {
            return false;
        };
        self.organize(|o| o.collections.add(id, item))
    }

    /// The copy of a message a collection would keep.
    pub fn collectable(&self, conv: &ConvId, uid: u64, now: Timestamp) -> Option<StarredMessage> {
        let m = self.windows.get(conv)?.by_uid(uid)?;
        let server_id = m.server_id.clone()?;
        (starrable(m) && self.message_ttl(m) == 0).then(|| StarredMessage {
            conv: conv.clone(),
            server_id,
            sender: m.sender.clone(),
            outgoing: m.outgoing,
            ts: m.ts,
            body: m.body.clone(),
            starred_at: now,
        })
    }

    /// Takes the organizer of a cache; one changed since start-up stays.
    pub(super) fn restore_organizer(&mut self, organizer: Organizer) {
        if self.organizer.is_empty() {
            self.organizer = organizer;
        }
    }
}

#[cfg(test)]
#[path = "organizer_tests.rs"]
mod tests;
