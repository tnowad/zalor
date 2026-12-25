//! What has gone since the start: recalled, deleted, disappeared, cleared. A search of the
//! history answers with copies of messages, and what is on screen must lose them at once.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::list_actions::Undo;
use crate::{ConvId, HistoryOp, MessageBody, MsgId, State, Timestamp};

/// The most single messages remembered; an older one is long gone from the stores too.
const REMEMBERED: usize = 4096;

#[derive(Clone, Default)]
pub(crate) struct Unlisted {
    /// Grows whenever something that could be on screen is gone.
    pub removals: u64,
    messages: HashSet<(ConvId, MsgId)>,
    order: VecDeque<(ConvId, MsgId)>,
    /// Nothing of the chat up to this time.
    chats: HashMap<ConvId, i64>,
    /// Nothing at all up to this time.
    everything: i64,
}

impl State {
    /// Changes whenever a message or a chat that a search may show is gone. A chat being
    /// hidden is not counted: [`State::is_hidden`] says it wherever results are drawn.
    pub fn removals(&self) -> u64 {
        self.list.unlisted.removals
    }

    /// Whether this stored message must not be shown.
    pub fn is_unlisted(&self, conv: &ConvId, id: &MsgId, ts: Timestamp) -> bool {
        let gone = &self.list.unlisted;
        ts.millis() <= gone.everything
            || gone
                .chats
                .get(conv)
                .is_some_and(|&up_to| ts.millis() <= up_to)
            || gone.messages.contains(&(conv.clone(), id.clone()))
            // Being deleted: gone already for the user, on the server not yet.
            || self
                .list
                .undo
                .values()
                .any(|u| matches!(u, Undo::Delete { conv: c, .. } if c.id == *conv))
    }

    pub(crate) fn unlist_message(&mut self, conv: &ConvId, id: &MsgId) {
        let gone = &mut self.list.unlisted;
        let key = (conv.clone(), id.clone());
        if !gone.messages.insert(key.clone()) {
            return;
        }
        gone.removals += 1;
        gone.order.push_back(key);
        self.drop_trimmed_calls(|c, m| c == conv && m.server_id.as_ref() == Some(id));
        let gone = &mut self.list.unlisted;
        if gone.order.len() > REMEMBERED
            && let Some(old) = gone.order.pop_front()
        {
            gone.messages.remove(&old);
        }
        self.drop_stored_hits();
    }

    pub(super) fn unlist(&mut self, op: &HistoryOp) {
        match op {
            HistoryOp::Recall { conv, msg } | HistoryOp::Delete { conv, msg } => {
                self.unlist_message(conv, msg);
            }
            HistoryOp::Put { conv, message, .. } if message.body == MessageBody::Recalled => {
                let id = message.server_id.clone();
                self.unlist_message(conv, &id);
            }
            HistoryOp::DropChat { conv, up_to } => {
                let at = self.list.unlisted.chats.entry(conv.clone()).or_default();
                *at = (*at).max(up_to.millis());
                self.list.unlisted.removals += 1;
                self.drop_trimmed_calls(|c, m| c == conv && m.ts <= *up_to);
                self.drop_stored_hits();
            }
            _ => {}
        }
    }

    /// The history on this device was deleted, up to `now`.
    pub fn forget_found(&mut self, now: Timestamp) {
        self.list.unlisted.everything = now.millis();
        self.list.unlisted.removals += 1;
        self.drop_stored_hits();
    }

    /// What [`State::forget_found`] hid can be found again: the deletion did not happen, or
    /// the history is being brought in anew.
    pub fn find_again(&mut self) {
        self.list.unlisted.everything = 0;
    }

    fn drop_stored_hits(&mut self) {
        let Some((query, mut hits, scope)) = self.list.stored.take() else {
            return;
        };
        hits.retain(|h| !self.is_unlisted(&h.conv, &h.message.server_id, h.message.ts));
        self.list.stored = Some((query, hits, scope));
    }

    pub(super) fn next_found_expiry(&self) -> Option<i64> {
        let (_, hits, _) = self.list.stored.as_ref()?;
        hits.iter().map(|h| h.expires).filter(|&at| at > 0).min()
    }

    pub(super) fn unlist_expired(&mut self, now_ms: i64) {
        let Some((_, hits, _)) = &self.list.stored else {
            return;
        };
        let due: Vec<(ConvId, MsgId)> = hits
            .iter()
            .filter(|h| h.expires > 0 && h.expires <= now_ms)
            .map(|h| (h.conv.clone(), h.message.server_id.clone()))
            .collect();
        for (conv, id) in due {
            self.unlist_message(&conv, &id);
        }
    }
}
