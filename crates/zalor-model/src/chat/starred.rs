//! Starred messages ("Star this message" / "Unstar this message", the Starred tab).
//!
//! **Local only.** The original Zalo PC client keeps stars in its own database and never tells the
//! server: `addStarMessages` writes `Core.StarMessage` rows (`msgId`, `userId` = conversation,
//! `staredDttm`) and a `staredDttm` field on the message row, `unstaredMessages` deletes them
//! (PC@12437180; no `star` endpoint exists in any bundle). So there is nothing to sync on login
//! and nothing arrives from other devices. zalor keeps a self-contained copy of each starred
//! message (the original keeps the message row forever, zalor's per-conversation window keeps
//! only the newest ones) and stores the list in the per-account chat cache, which the backup
//! feature already carries.

use crate::domain::{DeliveryStatus, Message, MessageBody};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};

/// Starred messages shown per page: `getStarMsg(30, ...)` (`StarMsgList.componentWillMount`,
/// PC@13467000); the next 30 load when the list is scrolled to its end (`_onScroll`).
pub const STAR_PAGE: usize = 30;

/// One starred message.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StarredMessage {
    pub conv: ConvId,
    pub server_id: MsgId,
    pub sender: UserId,
    /// Sent by the signed-in account.
    pub outgoing: bool,
    /// When the message was sent.
    pub ts: Timestamp,
    pub body: MessageBody,
    /// When it was starred (`staredDttm`): the list's order, newest first.
    pub starred_at: Timestamp,
    /// Copied out of an end-to-end encrypted chat. Kept with the copy, which stays when the
    /// chat's encryption is turned off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encrypted: bool,
}

zalo_redact::redacted_debug!(struct StarredMessage { conv, server_id, sender, outgoing, ts, starred_at });

/// Whether the context menu offers Star for `m`: `couldStarMessage` (PC@168352) needs a message
/// the server knows (`isSentMsgStatus`: sent, delivered or seen) that is not recalled
/// (`MSG_UNDO` / `MSG_DEL_EVERYONE`) and not a call line; a system line is no message either.
pub fn starrable(m: &Message) -> bool {
    m.server_id.is_some()
        && matches!(
            m.status,
            DeliveryStatus::Sent | DeliveryStatus::Delivered | DeliveryStatus::Seen
        )
        && !matches!(m.body, MessageBody::Recalled | MessageBody::Call(_))
        && !m.body.is_notice()
}

/// The starred messages of the signed-in account, newest star first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StarStore {
    items: Vec<StarredMessage>,
}

impl StarStore {
    pub fn items(&self) -> &[StarredMessage] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn is_starred(&self, conv: &ConvId, msg: &MsgId) -> bool {
        self.items
            .iter()
            .any(|s| &s.conv == conv && &s.server_id == msg)
    }

    /// Stars a message (a no-op when it already is). Returns whether the list changed.
    pub fn star(&mut self, item: StarredMessage) -> bool {
        if self.is_starred(&item.conv, &item.server_id) {
            return false;
        }
        // Newest star first; an equal time goes in front of the older entries.
        let at = self
            .items
            .partition_point(|s| s.starred_at > item.starred_at);
        self.items.insert(at, item);
        true
    }

    pub fn unstar(&mut self, conv: &ConvId, msg: &MsgId) -> bool {
        let before = self.items.len();
        self.items
            .retain(|s| !(&s.conv == conv && &s.server_id == msg));
        self.items.len() != before
    }

    /// Drops every star of a conversation (it was deleted: `_delConversationHandler`).
    pub fn remove_conv(&mut self, conv: &ConvId) -> bool {
        let before = self.items.len();
        self.items.retain(|s| &s.conv != conv);
        self.items.len() != before
    }

    /// Adds `items` (from a cache) in the right order, skipping repeats.
    pub fn load(&mut self, items: impl IntoIterator<Item = StarredMessage>) {
        for item in items {
            self.star(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reactions::Reactions;

    fn item(conv: &str, id: &str, at: i64) -> StarredMessage {
        StarredMessage {
            encrypted: false,
            conv: ConvId::new(conv),
            server_id: MsgId::new(id),
            sender: UserId::new("u"),
            outgoing: false,
            ts: Timestamp::from_millis(1),
            body: MessageBody::Text(id.to_owned()),
            starred_at: Timestamp::from_millis(at),
        }
    }

    fn message(body: MessageBody, status: DeliveryStatus, id: Option<&str>) -> Message {
        Message {
            uid: 1,
            local_id: None,
            server_id: id.map(MsgId::new),
            sender: UserId::new("u"),
            outgoing: false,
            ts: Timestamp::from_millis(1),
            body,
            status,
            reactions: Reactions::default(),
            rev: 0,
        }
    }

    #[test]
    fn newest_star_first() {
        let mut s = StarStore::default();
        assert!(s.star(item("a", "1", 10)));
        assert!(s.star(item("a", "2", 30)));
        assert!(s.star(item("b", "3", 20)));
        let ids: Vec<_> = s.items().iter().map(|i| i.server_id.as_str()).collect();
        assert_eq!(ids, ["2", "3", "1"]);
    }

    #[test]
    fn starring_twice_changes_nothing() {
        let mut s = StarStore::default();
        assert!(s.star(item("a", "1", 10)));
        assert!(!s.star(item("a", "1", 99)));
        assert_eq!(s.len(), 1);
        assert_eq!(s.items()[0].starred_at, Timestamp::from_millis(10));
    }

    #[test]
    fn same_id_in_two_conversations_is_two_stars() {
        let mut s = StarStore::default();
        s.star(item("a", "1", 10));
        s.star(item("b", "1", 11));
        assert_eq!(s.len(), 2);
        assert!(s.unstar(&ConvId::new("a"), &MsgId::new("1")));
        assert!(s.is_starred(&ConvId::new("b"), &MsgId::new("1")));
        assert!(!s.unstar(&ConvId::new("a"), &MsgId::new("1")));
    }

    #[test]
    fn deleting_a_conversation_drops_its_stars() {
        let mut s = StarStore::default();
        s.star(item("a", "1", 10));
        s.star(item("a", "2", 11));
        s.star(item("b", "3", 12));
        assert!(s.remove_conv(&ConvId::new("a")));
        assert_eq!(s.len(), 1);
        assert!(!s.remove_conv(&ConvId::new("a")));
    }

    #[test]
    fn load_orders_and_dedups() {
        let mut s = StarStore::default();
        s.load([item("a", "1", 5), item("a", "2", 9), item("a", "1", 7)]);
        let ids: Vec<_> = s.items().iter().map(|i| i.server_id.as_str()).collect();
        assert_eq!(ids, ["2", "1"]);
    }

    #[test]
    fn what_can_be_starred() {
        let text = || MessageBody::Text("hi".into());
        assert!(starrable(&message(text(), DeliveryStatus::Sent, Some("1"))));
        assert!(starrable(&message(text(), DeliveryStatus::Seen, Some("1"))));
        // Not on the server yet, or failed.
        assert!(!starrable(&message(text(), DeliveryStatus::Pending, None)));
        assert!(!starrable(&message(
            text(),
            DeliveryStatus::Failed { reason: "x".into() },
            None
        )));
        assert!(!starrable(&message(text(), DeliveryStatus::Sent, None)));
        // Recalled and system lines.
        assert!(!starrable(&message(
            MessageBody::Recalled,
            DeliveryStatus::Sent,
            Some("1")
        )));
        assert!(!starrable(&message(
            MessageBody::Notice("x".into()),
            DeliveryStatus::Sent,
            Some("1")
        )));
    }
}
