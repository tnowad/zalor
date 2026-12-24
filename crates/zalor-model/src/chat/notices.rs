//! The notification center: the in-app lists of "Mention" and "Emotion" (reaction) notices.
//!
//! It exists in the original Zalo PC client (`NOTIFY_TAB`, reached from the "Message filtering"
//! chips under the focused search box; `compact-app-pc` PC@13449300 class `Al`, `ol`/`ul` tabs,
//! manager `oH3T` = `FocusedMsgManager` PC@18391500, important messages `h5Sw` PC@16121698,
//! reactions `getLatestReactedMsgV2` PC@18533690).
//!
//! What the original does, and what zalor keeps:
//!
//! - **Mention tab** (`STR_TOOLTIP_MENTION_GROUP`): every received message that mentions the
//!   account or `@All` (`isMentionMeOrAll`, uid `-1` or the own uid, and `fromUid != "0"`) or that
//!   is important / urgent (`urgency`). Newest send time first, one row per message id
//!   (`sortAndDedup`). The original stores them in its database (`Core.MsgUrgency`) and pages
//!   them from `/api/message/fetchImportant` (50 per page, `newestId` / `lastId`); zalor keeps the
//!   mentions it has seen itself (live and loaded history) and does not model urgency.
//! - **Emotion tab** (`STR_EMOTE_NOTIFICATION_TAB`): own messages somebody reacted to, built from
//!   the reaction events only: the newest [`MAX_REACTIONS`] (`S = 100`) reacted messages of the
//!   last [`REACTION_DAYS`] days (`dateDiff(lastUpdate, now) <= 3`); `loadMoreReactdMsg` returns
//!   nothing, so there is no paging. A new reaction on a message already listed moves it to the
//!   top only when the last one is at least five minutes old (`3e5`, `_addToDataList`); otherwise
//!   the row is updated in place. A message whose reactions are all gone leaves the list.
//! - **Unread**: a mention is unread while its chat has unread messages and it was not dismissed
//!   (`isUnreadMessage`: `smsUnreadCount && checkIsUnread && !isDismissMessage`); clicking the
//!   row or "Mark as read" dismisses it. A reaction is unread until the chat is opened or the row
//!   is dismissed (`isReadReact`).
//!
//! Nothing here is sent to the server.

use crate::compose::{Mention, MentionKind};
use crate::domain::MessageBody;
use crate::ids::{ConvId, MsgId, Timestamp, UserId};

/// Most mention notices kept (zalor's own bound; the original's database is unbounded).
pub const MAX_MENTIONS: usize = 500;
/// `S` of the reaction cache: the newest reacted messages kept.
pub const MAX_REACTIONS: usize = 100;
/// `noti_center_config.date_other_tab` (3): reaction notices older than this many days drop out.
pub const REACTION_DAYS: i64 = 3;
/// A reaction on an already listed message moves it to the top only when the previous one is at
/// least this old (`e.reacts.lastUpdate - i.reacts.lastUpdate >= 3e5`).
pub const BUMP_AFTER_MS: i64 = 300_000;
/// Rows shown per page of the Mention tab (the original's server page, `limit: 50`).
pub const MENTION_PAGE: usize = 50;

/// What a mention notice is for (`CHAT_NOTIFICATION_TYPE.MENTION_ME` / `MENTION_ALL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NoticeKind {
    /// The message mentions the account by name.
    Me,
    /// The message mentions `@All`.
    All,
}

/// A received message that mentions the account.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MentionNotice {
    pub conv: ConvId,
    pub server_id: MsgId,
    pub sender: UserId,
    /// When the message was sent (`sendDttm`): the list's order.
    pub ts: Timestamp,
    pub body: MessageBody,
    pub kind: NoticeKind,
    /// Seen as it arrived (live, in a chat nobody was reading) and not dismissed since.
    pub unread: bool,
}

zalo_redact::redacted_debug!(struct MentionNotice { conv, server_id, sender, ts, unread });

/// An own message somebody reacted to.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReactionNotice {
    pub conv: ConvId,
    pub server_id: MsgId,
    /// When the reacted message was sent.
    pub ts: Timestamp,
    pub body: MessageBody,
    /// Who reacted last, and with which icon (`lastSender`, `lastReactIcon`).
    pub reactor: UserId,
    pub icon: String,
    /// When the last reaction arrived (`reacts.lastUpdate`): the list's order.
    pub updated: Timestamp,
    pub unread: bool,
}

zalo_redact::redacted_debug!(struct ReactionNotice { conv, server_id, ts, reactor, updated, unread });

/// Whether `body` mentions the account (`me`) or `@All`, and which of them. The own uid wins
/// over `@All` (`_labelForFocusedMsg`: `mentions.find(uid === me)` first).
pub fn mention_kind(body: &MessageBody, me: &UserId) -> Option<NoticeKind> {
    let MessageBody::RichText(rich) = body else {
        return None;
    };
    let named = |m: &Mention| m.kind != MentionKind::All && m.uid == me.as_str();
    let all = |m: &Mention| m.kind == MentionKind::All || m.uid == Mention::ALL_UID;
    if rich.mentions.iter().any(named) {
        Some(NoticeKind::Me)
    } else if rich.mentions.iter().any(all) {
        Some(NoticeKind::All)
    } else {
        None
    }
}

/// The notices of the signed-in account.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoticeStore {
    /// Newest send time first.
    mentions: Vec<MentionNotice>,
    /// Newest reaction first.
    reactions: Vec<ReactionNotice>,
}

impl NoticeStore {
    pub fn mentions(&self) -> &[MentionNotice] {
        &self.mentions
    }

    pub fn reactions(&self) -> &[ReactionNotice] {
        &self.reactions
    }

    pub fn is_empty(&self) -> bool {
        self.mentions.is_empty() && self.reactions.is_empty()
    }

    /// Adds a mention (a no-op when its message is listed). Returns whether the list changed.
    pub fn add_mention(&mut self, item: MentionNotice) -> bool {
        if self
            .mentions
            .iter()
            .any(|m| m.conv == item.conv && m.server_id == item.server_id)
        {
            return false;
        }
        let at = self.mentions.partition_point(|m| m.ts >= item.ts);
        self.mentions.insert(at, item);
        self.mentions.truncate(MAX_MENTIONS);
        true
    }

    /// A reaction arrived on an own message (`_addToDataList`). `item.updated` is its time.
    pub fn add_reaction(&mut self, item: ReactionNotice) {
        if let Some(i) = self
            .reactions
            .iter()
            .position(|r| r.conv == item.conv && r.server_id == item.server_id)
        {
            let old = &self.reactions[i];
            if item.updated.0.saturating_sub(old.updated.0) >= BUMP_AFTER_MS {
                self.reactions.remove(i);
                self.reactions.insert(0, item);
            } else {
                let kept = old.updated;
                self.reactions[i] = ReactionNotice {
                    updated: kept,
                    ..item
                };
            }
        } else {
            let at = self
                .reactions
                .partition_point(|r| r.updated >= item.updated);
            self.reactions.insert(at, item);
        }
        self.reactions.truncate(MAX_REACTIONS);
    }

    /// The message lost all its reactions.
    pub fn clear_reactions_of(&mut self, conv: &ConvId, msg: &MsgId) -> bool {
        let before = self.reactions.len();
        self.reactions
            .retain(|r| !(&r.conv == conv && &r.server_id == msg));
        before != self.reactions.len()
    }

    /// Marks the mention read (clicked, or "Mark as read").
    pub fn dismiss_mention(&mut self, conv: &ConvId, msg: &MsgId) -> bool {
        self.mentions
            .iter_mut()
            .find(|m| &m.conv == conv && &m.server_id == msg && m.unread)
            .map(|m| m.unread = false)
            .is_some()
    }

    /// Marks the reaction row read.
    pub fn dismiss_reaction(&mut self, conv: &ConvId, msg: &MsgId) -> bool {
        self.reactions
            .iter_mut()
            .find(|r| &r.conv == conv && &r.server_id == msg && r.unread)
            .map(|r| r.unread = false)
            .is_some()
    }

    /// The chat was opened: its reactions are read (`_onClearUnreadReact`).
    pub fn read_conv(&mut self, conv: &ConvId) -> bool {
        let mut changed = false;
        for r in self
            .reactions
            .iter_mut()
            .filter(|r| &r.conv == conv && r.unread)
        {
            r.unread = false;
            changed = true;
        }
        changed
    }

    /// A message was recalled or deleted: its notices go (`DEL_MSG`).
    pub fn remove_msg(&mut self, conv: &ConvId, msg: &MsgId) -> bool {
        let before = self.mentions.len() + self.reactions.len();
        self.mentions
            .retain(|m| !(&m.conv == conv && &m.server_id == msg));
        self.reactions
            .retain(|r| !(&r.conv == conv && &r.server_id == msg));
        before != self.mentions.len() + self.reactions.len()
    }

    /// A conversation was deleted (`DEL_CONV`).
    pub fn remove_conv(&mut self, conv: &ConvId) -> bool {
        let before = self.mentions.len() + self.reactions.len();
        self.mentions.retain(|m| &m.conv != conv);
        self.reactions.retain(|r| &r.conv != conv);
        before != self.mentions.len() + self.reactions.len()
    }

    /// Adds what a cache held; what arrived since start-up stays.
    pub fn load(&mut self, saved: Saved) {
        for m in saved.mentions {
            self.add_mention(m);
        }
        for r in saved.reactions {
            if !self
                .reactions
                .iter()
                .any(|x| x.conv == r.conv && x.server_id == r.server_id)
            {
                let at = self.reactions.partition_point(|x| x.updated >= r.updated);
                self.reactions.insert(at, r);
            }
        }
        self.reactions.truncate(MAX_REACTIONS);
    }

    pub fn saved(&self) -> Saved {
        Saved {
            mentions: self.mentions.clone(),
            reactions: self.reactions.clone(),
        }
    }
}

/// The notices as the chat cache keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub mentions: Vec<MentionNotice>,
    #[serde(default)]
    pub reactions: Vec<ReactionNotice>,
}

impl Saved {
    pub fn is_empty(&self) -> bool {
        self.mentions.is_empty() && self.reactions.is_empty()
    }
}
