//! Presence: who is typing, who has seen what, and when people were last active.
//!
//! Loaded as a child of [`crate::state`] (it reads the state's private fields) and re-exported
//! from the crate root. Times come from events and arguments; nothing here reads a clock.
//!
//! The numbers are the official PC client's (`docs/re/presence.md`): a typing indicator lasts 10 s
//! and a file-sending one 20 s unless refreshed, the own typing call is sent at most every 10 s,
//! and a user counts as active for 3 minutes after the last sign of life.

use std::collections::HashMap;

use super::State;
use crate::domain::{ConversationKind, DeliveryStatus, Message, SpecialChat};
use crate::event::Command;
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::window::MessageWindow;

/// How long a typing indicator stays without a refresh (bundle `typing: 1e4`).
pub const TYPING_TTL_MS: i64 = 10_000;
/// How long a file-sending indicator stays without a refresh (bundle `fsending: 2e4`).
pub const FILE_TTL_MS: i64 = 20_000;
/// A user is active this long after their last sign of life (bundle `user_active_time: 18e4`).
pub const ACTIVE_MS: i64 = 180_000;
/// The least time between own typing calls for one conversation (bundle `functionTyping`).
pub const TYPING_SEND_EVERY_MS: i64 = 10_000;
/// The least time between last-online lookups for one user (zalor's choice; the bundle debounces
/// by 1 s but only looks up users it considers inactive).
pub const LAST_ONLINE_REFRESH_MS: i64 = 60_000;

/// What someone is doing in a conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// Composing a message.
    Typing,
    SendingFile,
    SendingFolder,
}

impl Activity {
    fn ttl_ms(self) -> i64 {
        match self {
            Self::Typing => TYPING_TTL_MS,
            Self::SendingFile | Self::SendingFolder => FILE_TTL_MS,
        }
    }

    fn is_file(self) -> bool {
        self != Self::Typing
    }
}

/// Someone who is doing something in a conversation right now.
#[derive(Clone, PartialEq, Eq)]
pub struct Typer {
    pub user: UserId,
    pub activity: Activity,
    /// The `clientId` of the file send, to match its cancellation.
    pub client_id: Option<String>,
    pub expires: Timestamp,
    /// Typing on a computer.
    pub on_pc: bool,
}

zalo_redact::redacted_debug!(struct Typer { user, expires });

/// How active a user is, as the header and the avatar dot show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnlineStatus {
    /// Active within [`ACTIVE_MS`]: "Active now", and the green dot.
    Active,
    /// Last active at this time.
    LastSeen(Timestamp),
    /// Nothing known (or the user hides it).
    Unknown,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Presence {
    typing: HashMap<ConvId, Vec<Typer>>,
    /// Per conversation and member: the newest message they have read.
    seen: HashMap<ConvId, HashMap<UserId, MsgId>>,
    /// Last sign of life per user.
    online: HashMap<UserId, Timestamp>,
    last_typing_sent: HashMap<ConvId, Timestamp>,
    last_lookup: HashMap<UserId, Timestamp>,
    /// "Typing indicator from your friends" is off: nobody is shown typing.
    hide_typing: bool,
}

/// Where `id` sits in `window`, if it is loaded.
fn position(window: &MessageWindow, id: &MsgId) -> Option<(Timestamp, u64)> {
    window.by_server_id(id).map(|m| (m.ts, m.uid))
}

/// Server message ids grow with time, so unloaded ones can still be compared.
fn numeric(id: &MsgId) -> Option<u64> {
    id.as_str().parse().ok()
}

/// Whether a reader whose newest read message is `mark` has read `target`.
fn covers(window: &MessageWindow, mark: &MsgId, target: &Message) -> bool {
    if target.server_id.as_ref() == Some(mark) {
        return true;
    }
    let Some(target_id) = &target.server_id else {
        return false;
    };
    match position(window, mark) {
        Some(at) => at >= (target.ts, target.uid),
        None => matches!((numeric(mark), numeric(target_id)), (Some(m), Some(t)) if m >= t),
    }
}

/// Whether `new` is a later message than `old` (or `old` cannot be compared).
fn is_later(window: Option<&MessageWindow>, new: &MsgId, old: &MsgId) -> bool {
    if new == old {
        return false;
    }
    if let Some(w) = window
        && let (Some(a), Some(b)) = (position(w, new), position(w, old))
    {
        return a > b;
    }
    match (numeric(new), numeric(old)) {
        (Some(a), Some(b)) => a > b,
        _ => true,
    }
}

impl State {
    // ---- typing ------------------------------------------------------------------------------

    /// Who is doing something in `conv` at `now`, in the order they started.
    pub fn typers(&self, conv: &ConvId, now: Timestamp) -> Vec<&Typer> {
        if self.presence.hide_typing {
            return Vec::new();
        }
        self.presence
            .typing
            .get(conv)
            .into_iter()
            .flatten()
            .filter(|t| t.expires > now)
            .collect()
    }

    /// The "Typing indicator from your friends" setting (PC's `z_tptm`, on by default). Off
    /// only hides what others do; the own typing call is still sent, as in the official client.
    pub fn set_typing_shown(&mut self, shown: bool) {
        self.presence.hide_typing = !shown;
    }

    /// Drops indicators that ran out. Returns whether any did.
    pub fn expire_presence(&mut self, now: Timestamp) -> bool {
        let mut changed = false;
        self.presence.typing.retain(|_, typers| {
            let before = typers.len();
            typers.retain(|t| t.expires > now);
            changed |= typers.len() != before;
            !typers.is_empty()
        });
        changed
    }

    /// When the next indicator runs out, so the UI can repaint exactly then.
    pub fn next_presence_deadline(&self) -> Option<Timestamp> {
        self.presence
            .typing
            .values()
            .flatten()
            .map(|t| t.expires)
            .min()
    }

    pub(super) fn typing_started(
        &mut self,
        conv: &ConvId,
        user: UserId,
        activity: Activity,
        client_id: Option<String>,
        at: Timestamp,
        on_pc: bool,
    ) {
        if self.my_id() == Some(&user) {
            // The official client drops typing from its own account (another device).
            return;
        }
        self.touch_online(&user, at);
        let typer = Typer {
            user,
            activity,
            client_id,
            expires: Timestamp(at.millis() + activity.ttl_ms()),
            on_pc,
        };
        let typers = self.presence.typing.entry(conv.clone()).or_default();
        match typers.iter_mut().find(|t| t.user == typer.user) {
            Some(existing) => *existing = typer,
            None => typers.push(typer),
        }
    }

    pub(super) fn typing_stopped(&mut self, conv: &ConvId, user: &UserId, client_id: Option<&str>) {
        if let Some(typers) = self.presence.typing.get_mut(conv) {
            // Only a file send is cancelled; typing ends by timeout or by the message.
            typers.retain(|t| {
                !(&t.user == user
                    && t.activity.is_file()
                    && (client_id.is_none()
                        || t.client_id.is_none()
                        || t.client_id.as_deref() == client_id))
            });
            if typers.is_empty() {
                self.presence.typing.remove(conv);
            }
        }
    }

    /// The user wrote a message, so they are no longer typing it.
    pub(super) fn message_from(&mut self, conv: &ConvId, sender: &UserId, ts: Timestamp) {
        if let Some(typers) = self.presence.typing.get_mut(conv) {
            typers.retain(|t| &t.user != sender);
            if typers.is_empty() {
                self.presence.typing.remove(conv);
            }
        }
        self.touch_online(sender, ts);
    }

    /// The composer changed: the command that tells the others we are typing, at most every
    /// [`TYPING_SEND_EVERY_MS`] per conversation, and only for a conversation that exists.
    pub fn typing_input(&mut self, conv: &ConvId, now: Timestamp) -> Option<Command> {
        self.conversations.get(conv)?;
        if let Some(last) = self.presence.last_typing_sent.get(conv)
            && now.millis() - last.millis() < TYPING_SEND_EVERY_MS
            && now >= *last
        {
            return None;
        }
        self.presence.last_typing_sent.insert(conv.clone(), now);
        Some(Command::SendTyping { conv: conv.clone() })
    }

    // ---- seen --------------------------------------------------------------------------------

    pub(super) fn seen_recorded(&mut self, conv: &ConvId, msg: &MsgId, users: &[UserId]) {
        let me = self.my_id().cloned();
        let window = self.windows.get(conv);
        let marks = self.presence.seen.entry(conv.clone()).or_default();
        let mut changed = false;
        for user in users.iter().filter(|u| Some(*u) != me.as_ref()) {
            match marks.get(user) {
                Some(old) if !is_later(window, msg, old) => {}
                _ => {
                    marks.insert(user.clone(), msg.clone());
                    changed = true;
                }
            }
        }
        if changed {
            self.redraw_last_outgoing(conv);
        }
    }

    /// The label of the newest own message depends on the seen marks, but the log caches rows by
    /// the message's revision: bump it.
    fn redraw_last_outgoing(&mut self, conv: &ConvId) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let newest = window.iter().rev().find(|m| m.outgoing).map(|m| m.uid);
        if let Some(uid) = newest {
            window.update(uid, |_| {});
        }
    }

    /// The members (never the account) who have read `message`, sorted by id.
    pub fn seen_by(&self, conv: &ConvId, message: &Message) -> Vec<&UserId> {
        let (Some(marks), Some(window)) = (self.presence.seen.get(conv), self.windows.get(conv))
        else {
            return Vec::new();
        };
        if !message.outgoing {
            return Vec::new();
        }
        let mut users: Vec<&UserId> = marks
            .iter()
            .filter(|(_, mark)| covers(window, mark, message))
            .map(|(user, _)| user)
            .collect();
        users.sort();
        users
    }

    /// The conversation that holds the message with row id `uid`.
    pub fn conversation_of_message(&self, uid: u64) -> Option<&ConvId> {
        self.windows
            .iter()
            .find(|(_, w)| w.by_uid(uid).is_some())
            .map(|(conv, _)| conv)
    }

    /// The members who have read `message` as the status line shows them: [`Self::seen_by`],
    /// and for a 1-1 chat whose message the server marked read (a receipt without a member
    /// list) the peer, who is the only one who can have read it.
    pub fn seen_readers(&self, conv: &ConvId, message: &Message) -> Vec<&UserId> {
        let readers = self.seen_by(conv, message);
        if readers.is_empty()
            && message.outgoing
            && message.status == DeliveryStatus::Seen
            && let Some(peer) = self.peer_of(conv)
        {
            return vec![peer];
        }
        readers
    }

    /// Whether `conv` may show seen status: always in a 1-1 chat, and in a group of at most
    /// [`MAX_GROUP_SEEN_MEMBERS`] members (`canShowSeenForGroup`, `max_member_group_show_seen`
    /// in the official client; its Community groups, which have no seen status, are the larger
    /// ones).
    pub fn seen_status_allowed(&self, conv: &ConvId) -> bool {
        match self.conversations.get(conv).map(|c| &c.kind) {
            Some(ConversationKind::Group { member_count }) => {
                *member_count <= MAX_GROUP_SEEN_MEMBERS
            }
            _ => true,
        }
    }

    /// The status of an own message: "Sending", "Sent", "Received", "Failed" or, once somebody
    /// read it, `Seen` (shown as the readers' avatars). `None` when nothing is shown: a read
    /// message of a group too large for seen status.
    pub fn receipt_label(&self, conv: &ConvId, message: &Message) -> Option<ReceiptLabel> {
        Some(match &message.status {
            DeliveryStatus::Pending => ReceiptLabel::Sending,
            DeliveryStatus::Failed { .. } => ReceiptLabel::Failed,
            status => {
                let read =
                    *status == DeliveryStatus::Seen || !self.seen_readers(conv, message).is_empty();
                match (read, status) {
                    (true, _) if !self.seen_status_allowed(conv) => return None,
                    (true, _) => ReceiptLabel::Seen,
                    (false, DeliveryStatus::Delivered) => ReceiptLabel::Received,
                    (false, _) => ReceiptLabel::Sent,
                }
            }
        })
    }

    // ---- online status -----------------------------------------------------------------------

    fn touch_online(&mut self, user: &UserId, at: Timestamp) {
        if self.my_id() == Some(user) {
            return;
        }
        let entry = self.presence.online.entry(user.clone()).or_default();
        *entry = (*entry).max(at);
    }

    pub(super) fn last_online_loaded(&mut self, users: &[(UserId, Timestamp)]) {
        for (user, at) in users {
            if at.millis() > 0 {
                self.touch_online(user, *at);
            }
        }
    }

    /// When `user` was last seen active, if known.
    pub fn last_active(&self, user: &UserId) -> Option<Timestamp> {
        self.presence.online.get(user).copied()
    }

    pub fn online_status(&self, user: &UserId, now: Timestamp) -> OnlineStatus {
        match self.last_active(user) {
            None => OnlineStatus::Unknown,
            // The official client shows nothing for a time far in the future (clock skew).
            Some(at) if at.millis() - now.millis() > ACTIVE_MS => OnlineStatus::Unknown,
            Some(at) if now.millis() - at.millis() <= ACTIVE_MS => OnlineStatus::Active,
            Some(at) => OnlineStatus::LastSeen(at),
        }
    }

    /// The peer of a 1-1 conversation.
    pub fn peer_of(&self, conv: &ConvId) -> Option<&UserId> {
        match &self.conversations.get(conv)?.kind {
            ConversationKind::Direct { peer } => Some(peer),
            ConversationKind::Group { .. } => None,
        }
    }

    /// The peer whose online state `conv` shows: the peer of a 1-1 chat, but nobody for the
    /// special chats (Official Accounts, My Cloud), where the official client shows no online
    /// dot and no last-seen line.
    pub fn presence_peer(&self, conv: &ConvId) -> Option<&UserId> {
        let c = self.conversations.get(conv)?;
        match (&c.kind, c.special) {
            (ConversationKind::Direct { peer }, SpecialChat::None) => Some(peer),
            _ => None,
        }
    }

    /// Asks for the last-online time of `conv`'s peer when it is not known to be fresh: the user
    /// is not known to be active and no lookup ran within [`LAST_ONLINE_REFRESH_MS`]. Never for
    /// a special chat ([`Self::presence_peer`]).
    pub fn refresh_last_online(&mut self, conv: &ConvId, now: Timestamp) -> Option<Command> {
        let peer = self.presence_peer(conv)?.clone();
        if self.online_status(&peer, now) == OnlineStatus::Active {
            return None;
        }
        if let Some(last) = self.presence.last_lookup.get(&peer)
            && now.millis() - last.millis() < LAST_ONLINE_REFRESH_MS
            && now >= *last
        {
            return None;
        }
        self.presence.last_lookup.insert(peer.clone(), now);
        Some(Command::LoadLastOnline { user: peer })
    }
}

/// The groups with more members than this show no seen status (`max_member_group_show_seen`).
pub const MAX_GROUP_SEEN_MEMBERS: u32 = 20;

/// What the status under an own message says (`bubble-message-status`: clock "Sending", check
/// "Sent", double check "Received", warning "Failed"; a read message shows avatars instead).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptLabel {
    Sending,
    Sent,
    /// Delivered ("Received" in the official client).
    Received,
    /// Somebody has read it.
    Seen,
    /// The send failed.
    Failed,
}

#[cfg(test)]
mod tests {
    use crate::{
        Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, IncomingMessage,
        MessageBody, MsgId, State, Timestamp, UserId,
    };

    use super::*;

    fn uid(s: &str) -> UserId {
        UserId::new(s)
    }

    fn conv(s: &str) -> ConvId {
        ConvId::new(s)
    }

    fn t(ms: i64) -> Timestamp {
        Timestamp(ms)
    }

    /// Signed in as `me`, with a 1-1 chat `u:alice` and a group `g:team`.
    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: uid("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                conv("u:alice"),
                ConversationKind::Direct { peer: uid("alice") },
                "Alice",
            ),
            Conversation::new(
                conv("g:team"),
                ConversationKind::Group { member_count: 4 },
                "Team",
            ),
        ]));
        s
    }

    fn msg(id: &str, sender: &str, ts: i64) -> IncomingMessage {
        IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: uid(sender),
            ts: t(ts),
            body: MessageBody::Text("x".into()),
            reactions: crate::Reactions::default(),
        }
    }

    fn receive(s: &mut State, c: &str, id: &str, sender: &str, ts: i64) {
        s.apply(ClientEvent::MessageReceived {
            conv: conv(c),
            message: msg(id, sender, ts),
        });
    }

    fn typing(s: &mut State, c: &str, user: &str, activity: Activity, at: i64) {
        s.apply(ClientEvent::Typing {
            conv: conv(c),
            user: uid(user),
            activity,
            client_id: None,
            at: t(at),
            on_pc: false,
        });
    }

    #[test]
    fn typing_expires_after_ten_seconds_and_is_refreshed() {
        let mut s = state();
        typing(&mut s, "g:team", "bob", Activity::Typing, 1_000);
        typing(&mut s, "g:team", "cat", Activity::Typing, 4_000);
        let names = |s: &State, now| -> Vec<String> {
            s.typers(&conv("g:team"), t(now))
                .iter()
                .map(|x| x.user.to_string())
                .collect()
        };
        assert_eq!(names(&s, 5_000), ["bob", "cat"]);
        assert_eq!(s.next_presence_deadline(), Some(t(11_000)));
        // bob's expires at 11 s, cat's at 14 s.
        assert_eq!(names(&s, 11_000), ["cat"]);
        // A repeat from bob replaces his entry instead of adding a second one.
        typing(&mut s, "g:team", "bob", Activity::Typing, 12_000);
        assert_eq!(names(&s, 13_000), ["bob", "cat"]);
        assert!(s.expire_presence(t(14_000)));
        assert_eq!(names(&s, 14_000), ["bob"]);
        assert!(!s.expire_presence(t(14_000)));
        assert!(s.expire_presence(t(22_000)));
        assert_eq!(s.next_presence_deadline(), None);
    }

    #[test]
    fn file_sending_lasts_twenty_seconds_and_cancels_by_client_id() {
        let mut s = state();
        s.apply(ClientEvent::Typing {
            conv: conv("u:alice"),
            user: uid("alice"),
            activity: Activity::SendingFile,
            client_id: Some("c1".into()),
            at: t(0),
            on_pc: false,
        });
        assert_eq!(s.typers(&conv("u:alice"), t(19_999)).len(), 1);
        assert!(s.typers(&conv("u:alice"), t(20_000)).is_empty());
        // Another send's cancellation does not end this one.
        s.apply(ClientEvent::TypingStopped {
            conv: conv("u:alice"),
            user: uid("alice"),
            client_id: Some("other".into()),
        });
        assert_eq!(s.typers(&conv("u:alice"), t(1)).len(), 1);
        s.apply(ClientEvent::TypingStopped {
            conv: conv("u:alice"),
            user: uid("alice"),
            client_id: Some("c1".into()),
        });
        assert!(s.typers(&conv("u:alice"), t(1)).is_empty());
    }

    #[test]
    fn a_hidden_typing_indicator_shows_nobody() {
        let mut s = state();
        typing(&mut s, "u:alice", "alice", Activity::Typing, 0);
        s.set_typing_shown(false);
        assert!(s.typers(&conv("u:alice"), t(1)).is_empty());
        s.set_typing_shown(true);
        assert_eq!(s.typers(&conv("u:alice"), t(1)).len(), 1);
    }

    #[test]
    fn typing_ends_with_the_message_and_own_typing_is_ignored() {
        let mut s = state();
        typing(&mut s, "u:alice", "alice", Activity::Typing, 0);
        typing(&mut s, "u:alice", "me", Activity::Typing, 0);
        assert_eq!(s.typers(&conv("u:alice"), t(1)).len(), 1);
        receive(&mut s, "u:alice", "10", "alice", 500);
        assert!(s.typers(&conv("u:alice"), t(501)).is_empty());
    }

    #[test]
    fn own_typing_is_throttled_per_conversation() {
        let mut s = state();
        let cmd = Command::SendTyping {
            conv: conv("u:alice"),
        };
        assert_eq!(
            s.typing_input(&conv("u:alice"), t(1_000)),
            Some(cmd.clone())
        );
        assert_eq!(s.typing_input(&conv("u:alice"), t(5_000)), None);
        assert_eq!(s.typing_input(&conv("u:alice"), t(10_999)), None);
        // Another conversation has its own clock.
        assert!(s.typing_input(&conv("g:team"), t(5_000)).is_some());
        assert_eq!(
            s.typing_input(&conv("u:alice"), t(11_000)),
            Some(cmd.clone())
        );
        // A clock that went back does not block forever.
        assert_eq!(s.typing_input(&conv("u:alice"), t(0)), Some(cmd));
        // No such conversation: nothing to send.
        assert_eq!(s.typing_input(&conv("u:nobody"), t(0)), None);
    }

    fn group_with_own_message(s: &mut State) {
        receive(s, "g:team", "100", "bob", 1_000);
        receive(s, "g:team", "110", "me", 2_000);
        receive(s, "g:team", "120", "me", 3_000);
    }

    fn seen(s: &mut State, c: &str, msg: &str, users: &[&str]) {
        s.apply(ClientEvent::SeenBy {
            conv: conv(c),
            msg: MsgId::new(msg),
            users: users.iter().map(|u| uid(u)).collect(),
        });
    }

    fn seen_by(s: &State, c: &str, id: &str) -> Vec<String> {
        let m = s
            .messages(&conv(c))
            .unwrap()
            .by_server_id(&MsgId::new(id))
            .unwrap();
        s.seen_by(&conv(c), m)
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn seen_marks_aggregate_per_member_up_to_a_message() {
        let mut s = state();
        group_with_own_message(&mut s);
        seen(&mut s, "g:team", "110", &["bob", "cat"]);
        assert_eq!(seen_by(&s, "g:team", "110"), ["bob", "cat"]);
        assert!(seen_by(&s, "g:team", "120").is_empty());
        // Reading a later message covers the earlier ones too.
        seen(&mut s, "g:team", "120", &["cat", "dan"]);
        assert_eq!(seen_by(&s, "g:team", "110"), ["bob", "cat", "dan"]);
        assert_eq!(seen_by(&s, "g:team", "120"), ["cat", "dan"]);
        // A late receipt for an older message never moves a mark back.
        seen(&mut s, "g:team", "110", &["cat"]);
        assert_eq!(seen_by(&s, "g:team", "120"), ["cat", "dan"]);
        // The account itself (another device) is not a reader.
        seen(&mut s, "g:team", "120", &["me"]);
        assert_eq!(seen_by(&s, "g:team", "120"), ["cat", "dan"]);
        // Incoming messages have no readers.
        assert!(seen_by(&s, "g:team", "100").is_empty());
    }

    #[test]
    fn a_mark_for_an_unloaded_message_compares_by_id() {
        let mut s = state();
        group_with_own_message(&mut s);
        seen(&mut s, "g:team", "999", &["bob"]);
        assert_eq!(seen_by(&s, "g:team", "120"), ["bob"]);
        seen(&mut s, "g:team", "50", &["cat"]);
        assert_eq!(seen_by(&s, "g:team", "110"), ["bob"]);
    }

    #[test]
    fn a_seen_mark_bumps_the_revision_of_the_newest_own_message() {
        let mut s = state();
        group_with_own_message(&mut s);
        let rev = |s: &State, id: &str| {
            s.messages(&conv("g:team"))
                .unwrap()
                .by_server_id(&MsgId::new(id))
                .unwrap()
                .rev
        };
        let (old, newest) = (rev(&s, "110"), rev(&s, "120"));
        seen(&mut s, "g:team", "110", &["bob"]);
        assert_eq!(rev(&s, "110"), old);
        assert_eq!(rev(&s, "120"), newest + 1);
        // No change, no bump.
        seen(&mut s, "g:team", "110", &["bob"]);
        assert_eq!(rev(&s, "120"), newest + 1);
    }

    #[test]
    fn receipt_labels() {
        let mut s = state();
        receive(&mut s, "u:alice", "1", "me", 100);
        receive(&mut s, "g:team", "2", "me", 100);
        let label = |s: &State, c: &str, id: &str| {
            let m = s
                .messages(&conv(c))
                .unwrap()
                .by_server_id(&MsgId::new(id))
                .unwrap();
            s.receipt_label(&conv(c), m)
        };
        assert_eq!(label(&s, "u:alice", "1"), Some(ReceiptLabel::Sent));
        s.apply(ClientEvent::Receipt {
            conv: conv("u:alice"),
            msg: MsgId::new("1"),
            seen: false,
        });
        assert_eq!(label(&s, "u:alice", "1"), Some(ReceiptLabel::Received));
        s.apply(ClientEvent::Receipt {
            conv: conv("u:alice"),
            msg: MsgId::new("1"),
            seen: true,
        });
        assert_eq!(label(&s, "u:alice", "1"), Some(ReceiptLabel::Seen));
        seen(&mut s, "g:team", "2", &["bob", "cat"]);
        assert_eq!(label(&s, "g:team", "2"), Some(ReceiptLabel::Seen));
    }

    #[test]
    fn one_to_one_status_for_a_receipt_without_readers() {
        let mut s = state();
        receive(&mut s, "u:alice", "1", "me", 100);
        s.apply(ClientEvent::Receipt {
            conv: conv("u:alice"),
            msg: MsgId::new("1"),
            seen: true,
        });
        let m = s
            .messages(&conv("u:alice"))
            .unwrap()
            .by_server_id(&MsgId::new("1"))
            .unwrap();
        // No member list came with the receipt: the reader is the peer.
        assert_eq!(s.seen_readers(&conv("u:alice"), m), [&uid("alice")]);
        let roster = s.receipt_roster(&conv("u:alice"), m);
        assert_eq!((roster.seen, roster.received), (vec![uid("alice")], vec![]));
    }

    #[test]
    fn groups_over_the_limit_show_no_seen_status() {
        let mut s = state();
        receive(&mut s, "g:team", "2", "me", 100);
        let big = Conversation::new(
            conv("g:big"),
            ConversationKind::Group {
                member_count: MAX_GROUP_SEEN_MEMBERS + 1,
            },
            "Big",
        );
        let edge = Conversation::new(
            conv("g:edge"),
            ConversationKind::Group {
                member_count: MAX_GROUP_SEEN_MEMBERS,
            },
            "Edge",
        );
        s.apply(ClientEvent::ConversationsLoaded(vec![big, edge]));
        for c in ["g:big", "g:edge"] {
            receive(&mut s, c, "5", "me", 100);
            seen(&mut s, c, "5", &["bob"]);
        }
        let label = |s: &State, c: &str| {
            let m = s
                .messages(&conv(c))
                .unwrap()
                .by_server_id(&MsgId::new("5"))
                .unwrap();
            s.receipt_label(&conv(c), m)
        };
        assert_eq!(label(&s, "g:edge"), Some(ReceiptLabel::Seen));
        // Over the limit a read message shows nothing (the sent and received ones still do).
        assert_eq!(label(&s, "g:big"), None);
        s.apply(ClientEvent::Receipt {
            conv: conv("g:big"),
            msg: MsgId::new("5"),
            seen: false,
        });
        assert_eq!(label(&s, "g:big"), None);
    }

    #[test]
    fn pending_and_failed_labels() {
        let mut s = state();
        receive(&mut s, "u:alice", "1", "me", 100);
        let mut m = s
            .messages(&conv("u:alice"))
            .unwrap()
            .by_server_id(&MsgId::new("1"))
            .unwrap()
            .clone();
        m.status = DeliveryStatus::Pending;
        assert_eq!(
            s.receipt_label(&conv("u:alice"), &m),
            Some(ReceiptLabel::Sending)
        );
        m.status = DeliveryStatus::Failed { reason: "x".into() };
        assert_eq!(
            s.receipt_label(&conv("u:alice"), &m),
            Some(ReceiptLabel::Failed)
        );
    }

    #[test]
    fn online_status_active_for_three_minutes_then_last_seen() {
        let mut s = state();
        let alice = uid("alice");
        assert_eq!(s.online_status(&alice, t(0)), OnlineStatus::Unknown);
        s.apply(ClientEvent::LastOnline {
            users: vec![(alice.clone(), t(1_000_000))],
        });
        assert_eq!(s.online_status(&alice, t(1_000_000)), OnlineStatus::Active);
        assert_eq!(
            s.online_status(&alice, t(1_000_000 + ACTIVE_MS)),
            OnlineStatus::Active
        );
        assert_eq!(
            s.online_status(&alice, t(1_000_001 + ACTIVE_MS)),
            OnlineStatus::LastSeen(t(1_000_000))
        );
        // Older values never move it back; a far-future one is not trusted.
        s.apply(ClientEvent::LastOnline {
            users: vec![(alice.clone(), t(5))],
        });
        assert_eq!(s.last_active(&alice), Some(t(1_000_000)));
        assert_eq!(s.online_status(&alice, t(0)), OnlineStatus::Unknown);
        // Activity (a message, typing) counts as a sign of life.
        receive(&mut s, "u:alice", "1", "alice", 2_000_000);
        assert_eq!(s.last_active(&alice), Some(t(2_000_000)));
        typing(&mut s, "u:alice", "alice", Activity::Typing, 2_500_000);
        assert_eq!(s.last_active(&alice), Some(t(2_500_000)));
        // The account's own activity is not tracked.
        s.apply(ClientEvent::LastOnline {
            users: vec![(uid("me"), t(9))],
        });
        assert_eq!(s.last_active(&uid("me")), None);
    }

    #[test]
    fn last_online_lookup_is_skipped_when_active_or_recent() {
        let mut s = state();
        let ask = |s: &mut State, now| s.refresh_last_online(&conv("u:alice"), t(now));
        let cmd = Command::LoadLastOnline { user: uid("alice") };
        assert_eq!(ask(&mut s, 1_000), Some(cmd.clone()));
        assert_eq!(ask(&mut s, 2_000), None);
        assert_eq!(ask(&mut s, 61_000), Some(cmd));
        s.apply(ClientEvent::LastOnline {
            users: vec![(uid("alice"), t(100_000))],
        });
        // Known to be active: nothing to ask.
        assert_eq!(ask(&mut s, 200_000), None);
        // Groups have no peer.
        assert_eq!(s.refresh_last_online(&conv("g:team"), t(0)), None);
    }

    /// Official Accounts and My Cloud show no online dot or last-seen line (as the official
    /// client), so no lookup is ever made for them, even when their user is known to be active.
    #[test]
    fn special_chats_have_no_presence_and_no_lookup() {
        let mut s = state();
        let mut oa = Conversation::new(
            conv("u:oa"),
            ConversationKind::Direct { peer: uid("oa") },
            "Zalo",
        );
        oa.special = SpecialChat::Official { verified: true };
        let mut cloud = Conversation::new(
            conv("u:cloud"),
            ConversationKind::Direct { peer: uid("cloud") },
            "My Cloud",
        );
        cloud.special = SpecialChat::MyCloud;
        s.apply(ClientEvent::ConversationsLoaded(vec![oa, cloud]));
        s.apply(ClientEvent::LastOnline {
            users: vec![(uid("oa"), t(100_000)), (uid("cloud"), t(100_000))],
        });
        for c in ["u:oa", "u:cloud"] {
            assert_eq!(s.presence_peer(&conv(c)), None, "{c}");
            assert_eq!(s.refresh_last_online(&conv(c), t(0)), None, "{c}");
            assert_eq!(s.refresh_last_online(&conv(c), t(10_000_000)), None, "{c}");
        }
        assert_eq!(s.presence_peer(&conv("u:alice")), Some(&uid("alice")));
    }
}
