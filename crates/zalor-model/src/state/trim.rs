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
use crate::domain::{DeliveryStatus, Message, MessageBody};
use crate::ids::ConvId;
use crate::window::MessageWindow;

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
            if let Some(window) = self.windows.get_mut(&conv) {
                gone += window.forget_oldest(cut);
            }
        }
        gone
    }

    /// How many of the oldest messages of `window` can go.
    fn cut(&self, conv: &ConvId, window: &MessageWindow) -> usize {
        let unread = self.conversations.get(conv).map_or(0, |c| c.unread);
        // The "new messages" divider goes above the first unread one.
        let keep = KEPT.max(
            usize::try_from(unread)
                .unwrap_or(usize::MAX)
                .saturating_add(1),
        );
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
        only_here || disappears || unreadable || mentions_me || reacting
    }
}

#[cfg(test)]
#[path = "trim_tests.rs"]
mod tests;
