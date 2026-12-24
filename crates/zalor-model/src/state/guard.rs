//! A panic while a message is applied must not take the app down, nor come back at every start:
//! the queue would deliver the same message again, or the cache would hand it back. The panic is
//! caught, what the message changed is undone, and the message is set aside
//! ([`State::take_rejected`]). Needs `panic = "unwind"` (the crate refuses to build without it,
//! except on the web). Aborts, such as a stack overflow or running out of memory, are not caught.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::State;
use crate::domain::{Conversation, IncomingMessage, Message, MessageBody};
use crate::ids::{ConvId, MsgId};
use crate::segments::CloudSegment;

/// The most set-aside messages held until a writer takes them, by number and by size.
const MAX_REJECTED: usize = 2048;
const MAX_REJECTED_BYTES: usize = 16 << 20;
/// The most messages told apart for the count the user is shown.
const MAX_SEEN: usize = 4096;

/// What could not be applied.
#[derive(Clone, PartialEq, Eq)]
pub enum Rejected {
    /// A message that arrived, or one of the cache.
    Live {
        conv: ConvId,
        message: Box<IncomingMessage>,
    },
    /// A message that could not even be read, as it came.
    Unparsed {
        conv: ConvId,
        msg: MsgId,
        raw: String,
    },
}

zalo_redact::redacted_debug!(
    enum Rejected {
        Live,
        Unparsed,
    }
);

impl Rejected {
    /// Roughly what it holds in memory.
    fn size(&self) -> usize {
        match self {
            Self::Live { message, .. } => 512 + message.body.preview_text().len(),
            Self::Unparsed { raw, .. } => 512 + raw.len(),
        }
    }
}

/// The messages that could not be shown, as far as the user has not been told.
#[derive(Clone, Default)]
pub(super) struct Unshown {
    /// Each is counted once, however often it comes back.
    seen: HashSet<(ConvId, MsgId)>,
    count: u32,
    /// Set aside and then dropped to stay within the limits.
    lost: u32,
}

/// What a message may change, as it was before.
pub(super) struct Before {
    row: Option<Conversation>,
    segment: Option<CloudSegment>,
    mentioned: bool,
    /// How much was logged for the history.
    logged: usize,
    /// The row of the log the message would change: what a redelivery, the echo of an own
    /// message or the server's line of a call finds there.
    held: Option<Message>,
}

impl State {
    /// What could not be applied since the last call, oldest first.
    pub fn take_rejected(&mut self) -> Vec<Rejected> {
        std::mem::take(&mut self.rejected)
    }

    /// The messages that could not be shown since this was last dismissed, and how many set
    /// aside were then dropped. `None` when there is nothing to say.
    pub fn unshown(&self) -> Option<(u32, u32)> {
        let Unshown { count, lost, .. } = self.unshown;
        (count > 0 || lost > 0).then_some((count, lost))
    }

    pub fn dismiss_unshown(&mut self) {
        self.unshown.count = 0;
        self.unshown.lost = 0;
    }

    /// `dropped` set-aside messages were thrown away to stay within the limits.
    pub fn note_unkept(&mut self, dropped: u32) {
        self.unshown.lost = self.unshown.lost.saturating_add(dropped);
    }

    pub(super) fn note_unshown(&mut self, conv: &ConvId, id: &MsgId) {
        if self.unshown.seen.len() == MAX_SEEN {
            self.unshown.seen.clear();
        }
        if self.unshown.seen.insert((conv.clone(), id.clone())) {
            self.unshown.count = self.unshown.count.saturating_add(1);
        }
    }

    pub(super) fn reject(&mut self, rejected: Rejected) {
        log::warn!("a message could not be applied and was set aside");
        match &rejected {
            Rejected::Live { conv, message } => self.note_unshown(conv, &message.server_id),
            Rejected::Unparsed { conv, msg, .. } => self.note_unshown(conv, msg),
        }
        self.rejected.push(rejected);
        let mut size: usize = self.rejected.iter().map(Rejected::size).sum();
        while self.rejected.len() > MAX_REJECTED || size > MAX_REJECTED_BYTES {
            size -= self.rejected.remove(0).size();
            self.note_unkept(1);
        }
    }

    pub(super) fn before(&self, conv: &ConvId, message: &IncomingMessage) -> Before {
        let held = self.windows.get(conv).and_then(|w| {
            let uid = w
                .uid_for_server(&message.server_id)
                .or_else(|| message.local_id.and_then(|id| w.uid_for_local(id)))
                .or_else(|| {
                    let outgoing = self.my_id() == Some(&message.sender);
                    matches!(message.body, MessageBody::Call(_))
                        .then(|| w.call_line_near(outgoing, message.ts, false))?
                })?;
            w.by_uid(uid).cloned()
        });
        Before {
            held,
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

    /// Takes what a message that panicked left in the window of `conv` out again; the copy
    /// that was there before stays as it was.
    pub(super) fn drop_half_added(&mut self, conv: &ConvId, id: &MsgId, before: Before) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        if let Some(uid) = window.uid_for_server(id) {
            window.remove(uid);
        }
        if let Some(held) = before.held {
            window.remove(held.uid);
            window.insert(held);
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
    fn a_panic_on_a_redelivery_or_an_echo_keeps_the_copy_that_was_there() {
        let mut s = signed_in();
        receive(&mut s, incoming("1", "alice", 100, "hi"));
        let before = state_of_a(&s);
        // The same id again, and this time applying it panics.
        receive(&mut s, incoming("1", "alice", 100, PANIC_SEAM));
        assert_eq!(state_of_a(&s), before);
        s.apply(ClientEvent::HistoryLoaded {
            conv: conv("a"),
            messages: vec![incoming("1", "alice", 100, PANIC_SEAM)],
            has_older: false,
        });
        assert_eq!(state_of_a(&s).1, before.1);
    }

    #[test]
    fn the_user_is_told_once_per_message_and_of_what_was_dropped() {
        let mut s = signed_in();
        assert_eq!(s.unshown(), None);
        let page = |s: &mut State| {
            s.apply(ClientEvent::HistoryLoaded {
                conv: conv("a"),
                messages: vec![incoming("8", "alice", 80, PANIC_SEAM)],
                has_older: false,
            });
        };
        page(&mut s);
        page(&mut s);
        assert_eq!(s.unshown(), Some((1, 0)), "the same one again");
        receive(&mut s, incoming("2", "alice", 200, PANIC_SEAM));
        assert_eq!(s.unshown(), Some((2, 0)));
        s.dismiss_unshown();
        assert_eq!(s.unshown(), None);
        for i in 0..=MAX_REJECTED {
            receive(&mut s, incoming(&format!("9{i}"), "alice", 300, PANIC_SEAM));
        }
        let count = u32::try_from(MAX_REJECTED).unwrap() + 1;
        assert_eq!(s.unshown(), Some((count, 2)));
        assert_eq!(s.take_rejected().len(), MAX_REJECTED);
    }

    #[test]
    fn a_cached_message_that_panics_is_the_only_one_set_aside() {
        let mut saved = signed_in();
        receive(&mut saved, incoming("1", "alice", 100, "hi"));
        let mut snapshot = saved.snapshot(10).expect("signed in");
        snapshot.messages[0].messages.extend([
            incoming("2", "alice", 200, PANIC_SEAM),
            incoming("3", "alice", 300, "there"),
        ]);
        let mut s = State::new();
        s.apply(ClientEvent::Restored(Box::new(snapshot)));
        assert!(s.conversations.contains_key(&conv("a")), "the row stays");
        assert_eq!(state_of_a(&s).1.len(), 2);
        assert!(
            matches!(&s.take_rejected()[..], [Rejected::Live { message, .. }]
                if message.server_id.as_str() == "2")
        );
    }
}
