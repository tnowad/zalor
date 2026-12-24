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
            DeliveryStatus::Pending
                if message.local_id.is_some_and(|id| self.outbox_waiting(id)) =>
            {
                ReceiptLabel::Waiting
            }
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
    /// Queued: not on its way yet ([`crate::outbox`]).
    Waiting,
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
mod tests;
