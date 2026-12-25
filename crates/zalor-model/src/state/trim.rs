//! Letting go of old messages of chats nobody looks at. A window keeps up to
//! [`super::MAX_WINDOW_MESSAGES`]; over a day that adds up across thousands of chats. With the
//! history kept on this device ([`State::keep_history`]) the older ones can be read again, so a
//! chat that was not opened since the last pass goes back to about what a restart would give it.
//!
//! What goes is always a stretch at the old end, so the oldest message left is still where
//! paging goes on from, and it stops before anything that exists only here or that something
//! looks for among the loaded messages. The ids that went are remembered
//! ([`MessageWindow::forgot`]): the same message arriving again is still not news.

use super::State;
use crate::MentionKind;
use crate::account::e2ee::{GROUP_UNREADABLE_TEXT, UNREADABLE_TEXT};
use crate::domain::{DeliveryStatus, Message, MessageBody, SpecialChat};
use crate::ids::ConvId;
use crate::window::MessageWindow;
use crate::{Command, MsgId, UserId};

/// What a chat keeps: what the cache restores after a restart.
const KEPT: usize = super::CACHED_MESSAGES;

impl State {
    /// The chats shown in windows of their own: they are not idle, however long nothing
    /// happens in them.
    pub fn set_shown_apart(&mut self, convs: Vec<ConvId>) {
        self.shown_apart = convs;
    }

    /// Trims every chat that is not on screen and was not opened since the last call. The
    /// caller paces it (half an hour apart is plenty). Returns how many messages were let go.
    pub fn trim_idle_chats(&mut self) -> usize {
        if !self.keeps_history() {
            return 0;
        }
        let mut lately = std::mem::take(&mut self.opened_lately);
        lately.extend(self.active.clone());
        lately.extend(self.watched.clone());
        lately.extend(self.shown_apart.iter().cloned());
        let cuts: Vec<(ConvId, usize)> = self
            .windows
            .iter()
            .filter(|(conv, window)| {
                window.len() > KEPT && !window.is_loading_older() && !lately.contains(*conv)
            })
            .map(|(conv, window)| (conv.clone(), self.cut(conv, window)))
            .filter(|(_, cut)| *cut > 0)
            .collect();
        // What is on screen counts as opened until it is left.
        self.opened_lately
            .extend(self.active.clone().into_iter().chain(self.watched.clone()));
        let mut gone = 0;
        for (conv, cut) in cuts {
            self.keep_calls(&conv, cut);
            if let Some(window) = self.windows.get_mut(&conv) {
                gone += window.forget_oldest(cut);
            }
        }
        gone
    }

    /// How many of the oldest messages of `window` can go.
    fn cut(&self, conv: &ConvId, window: &MessageWindow) -> usize {
        let chat = self.conversations.get(conv);
        // My Documents lists its chat without opening it.
        if chat.is_some_and(|c| c.special == SpecialChat::MyCloud) {
            return 0;
        }
        let unread = usize::try_from(chat.map_or(0, |c| c.unread)).unwrap_or(usize::MAX);
        // The "new messages" divider goes above the first unread one, and catching up counts
        // as many messages that arrived, not counting lines of the group itself.
        let arrived = window
            .iter()
            .rev()
            .enumerate()
            .filter(|(_, m)| !m.outgoing && !m.body.is_notice())
            .nth(unread.wrapping_sub(1))
            .map_or(0, |(back, _)| back + 1);
        let keep = KEPT.max(arrived.max(unread).saturating_add(1));
        let most = window.len().saturating_sub(keep);
        // Still on its way to the disk, or the write failed.
        let unsaved = window.unsaved(self.history_saved_to());
        window
            .iter()
            .take(most)
            .position(|m| unsaved.contains(&m.uid) || self.stays(conv, m))
            .unwrap_or(most)
    }

    /// Whether `m` must not leave memory.
    fn stays(&self, conv: &ConvId, m: &Message) -> bool {
        // Not sent, or never stored.
        let only_here = m.server_id.is_none()
            || matches!(
                m.status,
                DeliveryStatus::Pending | DeliveryStatus::Failed { .. }
            );
        // The sweep removes it, and tells the stores to, from the loaded messages.
        let disappears = self.message_ttl(m) > 0;
        // A key that arrives later gives it its words.
        let unreadable = matches!(&m.body, MessageBody::Text(t)
            if t == UNREADABLE_TEXT || t == GROUP_UNREADABLE_TEXT);
        // The list's "Mentions me" filter reads the loaded messages.
        let mentions_me = !m.outgoing
            && matches!(&m.body, MessageBody::RichText(r) if r.mentions.iter().any(|x| {
                x.kind == MentionKind::All || self.my_id().is_some_and(|me| x.uid == me.as_str())
            }));
        let reacting = self
            .pending_reactions
            .iter()
            .any(|p| &p.conv == conv && m.server_id.as_ref() == Some(&p.msg));
        // Its words go into the notification when it is due, and into catching up after.
        let snoozed = m.server_id.as_ref().is_some_and(|id| {
            let due =
                |s: &crate::organizer::arrange::MessageSnooze| &s.conv == conv && &s.msg == id;
            self.arrangement.messages.iter().any(due)
                || self.woken(conv).and_then(|w| w.msg.as_ref()) == Some(id)
        });
        // Its collection copies it from the chat.
        let collected = (m.server_id.as_ref()).is_some_and(|id| {
            let all = self.organizer().collections.all();
            all.iter().any(|c| c.contains(conv, id))
        });
        only_here || disappears || unreadable || mentions_me || reacting || snoozed || collected
    }
}

const MAX_TRIMMED_REACTIONS: usize = 500;

fn reaction_key(conv: &ConvId, msg: &MsgId, user: &UserId, emoji: &str) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one((conv, msg, user, emoji))
}

/// A call line that was let go of with the rest: the call history still lists it.
#[derive(Clone)]
pub(super) struct TrimmedCall {
    pub(super) conv: ConvId,
    pub(super) line: Message,
    /// The account wrote in the chat after it: not a missed call to catch up on.
    pub(super) answered: bool,
}

impl State {
    /// Keeps the call lines among the `cut` oldest messages of `conv`; the newest
    /// [`super::CALL_LOG_LIMIT`] of all chats, which is what the call history lists.
    fn keep_calls(&mut self, conv: &ConvId, cut: usize) {
        let Some(window) = self.windows.get(conv) else {
            return;
        };
        let calls = window
            .iter()
            .take(cut)
            .filter(|m| matches!(m.body, MessageBody::Call(_)))
            .map(|line| TrimmedCall {
                conv: conv.clone(),
                line: line.clone(),
                answered: window.iter().any(|m| m.outgoing && m.ts > line.ts),
            });
        self.trimmed_calls.extend(calls);
        self.trimmed_calls
            .sort_by_key(|c| std::cmp::Reverse(c.line.ts.millis()));
        self.trimmed_calls.truncate(super::CALL_LOG_LIMIT);
    }

    /// Whether a reaction `emoji` by `user` to `msg` is news although the message is not
    /// loaded: it was let go of, is the account's own, and this was not said before.
    pub fn trimmed_reaction_is_news(
        &self,
        conv: &ConvId,
        msg: &MsgId,
        user: &UserId,
        emoji: &str,
    ) -> bool {
        self.windows.get(conv).and_then(|w| w.forgot(msg)) == Some(true)
            && !self
                .trimmed_reacted
                .contains(&reaction_key(conv, msg, user, emoji))
    }

    /// Remembers such a reaction, so that another tap of it stays quiet.
    pub(crate) fn note_trimmed_reaction(
        &mut self,
        conv: &ConvId,
        msg: &MsgId,
        user: &UserId,
        emoji: &str,
    ) {
        if !self.trimmed_reaction_is_news(conv, msg, user, emoji) {
            return;
        }
        if self.trimmed_reacted.len() >= MAX_TRIMMED_REACTIONS {
            self.trimmed_reacted.pop_first();
        }
        let key = reaction_key(conv, msg, user, emoji);
        self.trimmed_reacted.insert(key);
    }

    /// Drops the kept call lines that `gone` names: recalled, deleted or cleared.
    pub(super) fn drop_trimmed_calls(&mut self, gone: impl Fn(&ConvId, &Message) -> bool) {
        self.trimmed_calls.retain(|c| !gone(&c.conv, &c.line));
    }

    /// What opening `conv` reads back from the history on this device: what was let go of, so
    /// that the gallery, a search and the rest of the open chat have what they had.
    pub(super) fn read_back_trimmed(&mut self, conv: &ConvId) -> Option<Command> {
        let window = self.windows.get_mut(conv)?;
        let oldest = window.iter().next()?;
        let (down_to, ts) = (window.trimmed_to?, oldest.ts);
        let before = oldest.server_id.clone()?;
        if ts <= down_to || window.loading_older {
            return None;
        }
        window.loading_older = true;
        Some(Command::LoadTrimmedHistory {
            conv: conv.clone(),
            before,
            down_to,
            limit: u32::try_from(crate::MAX_WINDOW_MESSAGES).unwrap_or(u32::MAX),
        })
    }
}

#[cfg(test)]
#[path = "trim_tests.rs"]
mod tests;
