//! The notification center on the state: where the notices come from (ingested messages and
//! reaction events), the unread rule and the clean-up. See [`crate::notices`].

use super::State;
use crate::domain::{Message, MessageBody};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::notices::{MentionNotice, REACTION_DAYS, ReactionNotice, Saved, mention_kind};

const DAY_MS: i64 = 86_400_000;

/// The wall clock in milliseconds. Reaction events carry no time (`ReactionChanged`), and the
/// original stamps them on arrival (`reacts.lastUpdate`), so this one read stands in for it.
fn wall_clock() -> Timestamp {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
    Timestamp(ms)
}

impl State {
    /// The Mention tab's notices, newest first.
    pub fn mention_notices(&self) -> &[MentionNotice] {
        self.notices.mentions()
    }

    /// The Emotion tab's notices at `now`, newest reaction first: the cached ones that are at
    /// most [`REACTION_DAYS`] days old.
    pub fn reaction_notices(&self, now: Timestamp) -> Vec<&ReactionNotice> {
        self.notices
            .reactions()
            .iter()
            .filter(|r| now.0.saturating_sub(r.updated.0) <= REACTION_DAYS * DAY_MS)
            .collect()
    }

    /// Whether a mention row shows as unread: not dismissed, and its chat still has unread
    /// messages (`isUnreadMessage`).
    pub fn mention_unread(&self, n: &MentionNotice) -> bool {
        n.unread
            && self
                .conversation(&n.conv)
                .is_some_and(crate::domain::Conversation::has_unread)
    }

    /// Clicking a row or "Mark as read" on a mention.
    pub fn dismiss_mention(&mut self, conv: &ConvId, msg: &MsgId) {
        if self.notices.dismiss_mention(conv, msg) {
            self.mark_changed();
        }
    }

    pub fn dismiss_reaction(&mut self, conv: &ConvId, msg: &MsgId) {
        if self.notices.dismiss_reaction(conv, msg) {
            self.mark_changed();
        }
    }

    /// Takes the notices of a message off the lists.
    pub fn drop_notices_of(&mut self, conv: &ConvId, msg: &MsgId) {
        self.drop_notices(conv, Some(msg));
    }

    /// A received message came in (live or from history): a mention of the account is a notice.
    pub(in crate::state) fn note_notice_message(
        &mut self,
        conv: &ConvId,
        message: &Message,
        live: bool,
    ) {
        if message.outgoing {
            return;
        }
        let (Some(me), Some(server_id)) = (self.my_id(), message.server_id.clone()) else {
            return;
        };
        if matches!(message.body, MessageBody::Recalled) {
            return;
        }
        let Some(kind) = mention_kind(&message.body, me) else {
            return;
        };
        let unread = live && !self.reading(conv);
        let added = self.notices.add_mention(MentionNotice {
            conv: conv.clone(),
            server_id,
            sender: message.sender.clone(),
            ts: message.ts,
            body: message.body.clone(),
            kind,
            unread,
        });
        if added {
            self.mark_changed();
        }
    }

    /// Somebody else reacted (`icon`: `Some`) to the message, or took the reactions back.
    /// Only reactions on the account's own messages are notices.
    pub(crate) fn note_notice_reaction(
        &mut self,
        conv: &ConvId,
        msg: &MsgId,
        user: &UserId,
        icon: Option<&str>,
    ) {
        let now = wall_clock();
        let Some(m) = self
            .windows
            .get(conv)
            .and_then(|w| w.uid_for_server(msg).and_then(|u| w.by_uid(u)))
        else {
            return;
        };
        if !m.outgoing {
            return;
        }
        if m.reactions.is_empty() {
            if self.notices.clear_reactions_of(conv, msg) {
                self.mark_changed();
            }
            return;
        }
        let Some(icon) = icon.filter(|_| self.my_id() != Some(user)) else {
            return;
        };
        let item = ReactionNotice {
            conv: conv.clone(),
            server_id: msg.clone(),
            ts: m.ts,
            body: m.body.clone(),
            reactor: user.clone(),
            icon: icon.to_owned(),
            updated: now,
            unread: !self.reading(conv),
        };
        self.notices.add_reaction(item);
        self.mark_changed();
    }

    /// A message was recalled or deleted (`Some`), or its chat went (`None`).
    pub(in crate::state) fn drop_notices(&mut self, conv: &ConvId, msg: Option<&MsgId>) {
        let changed = match msg {
            Some(msg) => self.notices.remove_msg(conv, msg),
            None => self.notices.remove_conv(conv),
        };
        if changed {
            self.mark_changed();
        }
    }

    pub(in crate::state) fn restore_notices(&mut self, saved: Saved) {
        self.notices.load(saved);
    }
}
