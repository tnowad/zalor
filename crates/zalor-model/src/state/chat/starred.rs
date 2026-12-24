//! Starring on the state: the per-account list, its cache and the clean-up when a message or
//! conversation goes away. See [`crate::starred`] for the rules and where the original keeps stars.

use super::State;
use crate::ids::{ConvId, MsgId, Timestamp};
use crate::starred::{StarredMessage, starrable};

impl State {
    /// The starred messages, newest star first.
    pub fn starred(&self) -> &[StarredMessage] {
        self.stars.items()
    }

    pub fn is_starred(&self, conv: &ConvId, msg: &MsgId) -> bool {
        self.stars.is_starred(conv, msg)
    }

    /// Stars (`star`) or unstars the message with row id `uid` of `conv`; `now` is the time it is
    /// starred at. Returns whether anything changed (starring a message the menu would not offer
    /// Star for does nothing, see [`starrable`]). Local only: no command is sent.
    pub fn set_starred(&mut self, conv: &ConvId, uid: u64, star: bool, now: Timestamp) -> bool {
        let Some(m) = self.windows.get(conv).and_then(|w| w.by_uid(uid)) else {
            return false;
        };
        let Some(server_id) = m.server_id.clone() else {
            return false;
        };
        let encrypted = self.e2ee(conv).is_some() && !self.unencrypted.contains(&server_id);
        let changed = if star {
            starrable(m)
                && self.stars.star(StarredMessage {
                    encrypted,
                    conv: conv.clone(),
                    server_id,
                    sender: m.sender.clone(),
                    outgoing: m.outgoing,
                    ts: m.ts,
                    body: m.body.clone(),
                    starred_at: now,
                })
        } else {
            self.stars.unstar(conv, &server_id)
        };
        if changed {
            self.mark_changed();
        }
        changed
    }

    /// Unstars by server id (the Starred list, where the message may not be loaded).
    pub fn unstar(&mut self, conv: &ConvId, msg: &MsgId) -> bool {
        let changed = self.stars.unstar(conv, msg);
        if changed {
            self.mark_changed();
        }
        changed
    }

    /// A message was recalled or deleted: its star goes (`_delStarEventHandler`).
    pub(in crate::state) fn drop_star(&mut self, conv: &ConvId, msg: &MsgId) {
        self.unstar(conv, msg);
        if self.organizer.collections.drop_message(conv, Some(msg)) {
            self.mark_changed();
        }
        self.drop_notices(conv, Some(msg));
    }

    /// A conversation was deleted or left (`_delConversationHandler`).
    pub(in crate::state) fn drop_stars_of(&mut self, conv: &ConvId) {
        self.drop_notices(conv, None);
        if self.organizer.collections.drop_message(conv, None) {
            self.mark_changed();
        }
        if self.stars.remove_conv(conv) {
            self.mark_changed();
        }
    }

    /// Adds the stars of a cache; the ones made since start-up stay.
    pub(in crate::state) fn restore_stars(&mut self, stars: Vec<StarredMessage>) {
        self.stars.load(stars);
    }
}
