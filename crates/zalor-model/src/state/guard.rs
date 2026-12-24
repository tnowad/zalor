//! A panic while a message is applied must not take the app down, nor come back at every start:
//! the queue would deliver the same message again, or the cache would hand it back. The panic is
//! caught, what the message changed is undone, and the message is set aside
//! ([`State::take_rejected`]). Needs `panic = "unwind"` (the crate refuses to build without it,
//! except on the web). Aborts, such as a stack overflow or running out of memory, are not caught.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::State;
use crate::domain::{Conversation, IncomingMessage};
use crate::ids::{ConvId, MsgId};
use crate::segments::CloudSegment;

/// The most set-aside messages held until a writer takes them.
const MAX_REJECTED: usize = 32;

/// What could not be applied.
#[derive(Clone, PartialEq, Eq)]
pub enum Rejected {
    /// A message that arrived.
    Live {
        conv: ConvId,
        message: Box<IncomingMessage>,
    },
    /// The cached messages of a conversation.
    Cached { conv: ConvId },
}

zalo_redact::redacted_debug!(
    enum Rejected {
        Live,
        Cached,
    }
);

/// What a message may change, as it was before.
pub(super) struct Before {
    row: Option<Conversation>,
    segment: Option<CloudSegment>,
    mentioned: bool,
    /// How much was logged for the history.
    logged: usize,
}

impl State {
    /// What could not be applied since the last call, oldest first.
    pub fn take_rejected(&mut self) -> Vec<Rejected> {
        std::mem::take(&mut self.rejected)
    }

    pub(super) fn reject(&mut self, rejected: Rejected) {
        log::warn!("a message could not be applied and was set aside");
        if self.rejected.len() == MAX_REJECTED {
            self.rejected.remove(0);
        }
        self.rejected.push(rejected);
    }

    pub(super) fn before(&self, conv: &ConvId) -> Before {
        Before {
            row: self.conversations.get(conv).cloned(),
            segment: self.segments.get(conv).cloned(),
            mentioned: self.list.mentions.contains(conv),
            logged: self.history_logged(),
        }
    }

    /// Runs `apply`; `None` when it panicked, and then whatever `undo` names of `conv` is as it
    /// was: the row, its place in the list, its mention mark and its verified history.
    pub(super) fn caught<R>(
        &mut self,
        conv: &ConvId,
        before: &Before,
        apply: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        // What is half done is put right below.
        let result = catch_unwind(AssertUnwindSafe(|| apply(self))).ok();
        if result.is_none() {
            self.drop_history_since(before.logged);
            match &before.row {
                Some(row) => {
                    let mut row = row.clone();
                    row.rev = self.conversations.get(conv).map_or(row.rev, |c| c.rev) + 1;
                    self.conversations.insert(conv.clone(), row);
                }
                None => {
                    self.conversations.remove(conv);
                }
            }
            self.segments.set(conv, before.segment.clone());
            if !before.mentioned {
                self.list.mentions.remove(conv);
            }
            self.resort();
            self.mark_changed();
        }
        result
    }

    /// Takes the message `id` out of the window of `conv`, if it got there.
    pub(super) fn drop_half_added(&mut self, conv: &ConvId, id: &MsgId) {
        if let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.uid_for_server(id)
        {
            window.remove(uid);
        }
    }

    /// After a panic in an event other than a message: the list's order is rebuilt and no
    /// history request is taken to be still under way.
    pub fn repair(&mut self) {
        for window in self.windows.values_mut() {
            window.loading_older = false;
        }
        self.resort();
        self.mark_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{conv, incoming, signed_in};
    use crate::{ClientEvent, MessageBody, PANIC_SEAM};

    fn receive(s: &mut State, message: IncomingMessage) {
        s.apply(ClientEvent::MessageReceived {
            conv: conv("a"),
            message,
        });
    }

    fn state_of_a(s: &State) -> (Option<Conversation>, Vec<IncomingMessage>, Vec<ConvId>) {
        let row = s.conversations.get(&conv("a")).cloned().map(|mut c| {
            c.rev = 0;
            c
        });
        let messages = s
            .windows
            .get(&conv("a"))
            .and_then(|w| crate::CachedMessages::newest(&conv("a"), w, 100))
            .map_or_else(Vec::new, |m| m.messages);
        (row, messages, s.order.clone())
    }

    /// The panic comes after the message is in the window and the row counts it unread.
    #[test]
    fn a_panic_halfway_leaves_no_trace_of_the_message() {
        let mut s = signed_in();
        receive(&mut s, incoming("1", "alice", 100, "hi"));
        let before = state_of_a(&s);
        receive(&mut s, incoming("2", "alice", 200, PANIC_SEAM));
        assert_eq!(state_of_a(&s), before);
        let rejected = s.take_rejected();
        assert!(matches!(&rejected[..], [Rejected::Live { message, .. }]
                if message.server_id.as_str() == "2"));
        // What comes after is applied as ever.
        receive(&mut s, incoming("3", "alice", 300, "again"));
        assert_eq!(s.conversations[&conv("a")].unread, 2);
        assert!(s.take_rejected().is_empty());
    }

    #[test]
    fn a_panic_on_a_first_message_leaves_no_conversation() {
        let mut s = signed_in();
        s.apply(ClientEvent::MessageReceived {
            conv: conv("new"),
            message: incoming("2", "alice", 200, PANIC_SEAM),
        });
        assert!(!s.conversations.contains_key(&conv("new")));
        assert!(!s.order.contains(&conv("new")));
    }

    #[test]
    fn a_history_page_keeps_its_other_messages() {
        let mut s = signed_in();
        receive(&mut s, incoming("1", "alice", 100, "hi"));
        s.apply(ClientEvent::HistoryLoaded {
            conv: conv("a"),
            messages: vec![
                incoming("7", "alice", 70, "old"),
                incoming("8", "alice", 80, PANIC_SEAM),
                incoming("9", "alice", 90, "older"),
            ],
            has_older: false,
        });
        let held: Vec<MessageBody> = state_of_a(&s).1.into_iter().map(|m| m.body).collect();
        assert_eq!(held.len(), 3, "{}", held.len());
    }

    #[test]
    fn a_cached_conversation_that_panics_is_left_out_and_named() {
        let mut saved = signed_in();
        receive(&mut saved, incoming("1", "alice", 100, "hi"));
        let mut snapshot = saved.snapshot(10).expect("signed in");
        snapshot.messages[0]
            .messages
            .push(incoming("2", "alice", 200, PANIC_SEAM));
        let mut s = State::new();
        s.apply(ClientEvent::Restored(Box::new(snapshot)));
        assert!(s.conversations.contains_key(&conv("a")), "the row stays");
        assert!(!s.windows.contains_key(&conv("a")));
        assert!(matches!(&s.take_rejected()[..], [Rejected::Cached { .. }]));
    }
}
