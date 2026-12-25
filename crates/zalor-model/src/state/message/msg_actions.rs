//! Message actions of the open conversation: forward, delete for me, add members, the "new
//! messages" mark and search (`docs/re/message-actions.md`).

use crate::system_line::{encode, plural_s};
use std::ops::Range;

use super::State;
use crate::domain::{Conversation, MessageBody, Preview};
use crate::event::Command;
use crate::group_invite::{InviteReport, Refusal};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::search;
use crate::window::MessageWindow;

/// Where the "new messages" divider goes in a conversation that was opened with unread
/// messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) struct UnreadMark {
    /// Unread incoming messages when the conversation was opened.
    pub count: u32,
    /// The oldest of them (the divider sits above it), once enough history is loaded to know.
    pub first: Option<u64>,
}

/// Whether a message with this body can be forwarded (text, pictures, files, voice, stickers,
/// links, contacts and locations; not calls, polls, cards, notices or recalled messages).
pub fn forwardable(body: &MessageBody) -> bool {
    if matches!(body, MessageBody::Location(l) if l.live.is_some()) {
        return false;
    }
    matches!(
        body,
        MessageBody::Text(_)
            | MessageBody::RichText(_)
            | MessageBody::Attachment(_)
            | MessageBody::Sticker(_)
            | MessageBody::Link(_)
            | MessageBody::Contact(_)
            | MessageBody::Location(_)
    )
}

/// The row id of the oldest of the `count` newest incoming messages: where the divider goes.
/// `None` when there are none, or when more are unread than are loaded and older history may
/// still be missing.
pub(in crate::state) fn first_unread_in(window: &MessageWindow, count: u32) -> Option<u64> {
    if count == 0 {
        return None;
    }
    let incoming: Vec<u64> = window
        .iter()
        .rev()
        .filter(|m| !m.outgoing && !m.body.is_notice())
        .take(count as usize)
        .map(|m| m.uid)
        .collect();
    if incoming.len() < count as usize && window.has_older() {
        return None;
    }
    incoming.last().copied()
}

/// One message that matches a search, with where in its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    /// The message's row id.
    pub uid: u64,
    /// Byte ranges of the matches in [`search::searchable_text`].
    pub ranges: Vec<Range<usize>>,
}

/// Who has read an own message in a group and who has only received it ("Seen by" dialog).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReceiptRoster {
    /// Members who have read it.
    pub seen: Vec<UserId>,
    /// The other members: they have received it (or at least it was delivered to the group).
    pub received: Vec<UserId>,
    /// The member list of the group is loaded; without it `received` cannot be known.
    pub members_known: bool,
}

impl ReceiptRoster {
    /// Everyone: the readers first, then the others.
    pub fn all(&self) -> impl Iterator<Item = &UserId> {
        self.seen.iter().chain(&self.received)
    }
}

impl State {
    /// The members of `conv` split by whether they have read `message` (never the account).
    pub fn receipt_roster(&self, conv: &ConvId, message: &crate::domain::Message) -> ReceiptRoster {
        let seen: Vec<UserId> = self
            .seen_readers(conv, message)
            .into_iter()
            .cloned()
            .collect();
        // A 1-1 chat has one other member: the peer.
        if let Some(peer) = self.peer_of(conv) {
            return ReceiptRoster {
                received: if seen.is_empty() {
                    vec![peer.clone()]
                } else {
                    Vec::new()
                },
                seen,
                members_known: true,
            };
        }
        let Some(members) = self.composer().members(conv) else {
            return ReceiptRoster {
                seen,
                ..ReceiptRoster::default()
            };
        };
        let received = members
            .members
            .iter()
            .filter(|u| self.my_id() != Some(*u) && !seen.contains(u))
            .cloned()
            .collect();
        ReceiptRoster {
            seen,
            received,
            members_known: true,
        }
    }

    /// The command to forward message `uid` of `conv` to `targets` with an optional `note`.
    /// `None` when the message is not on the server yet or cannot be forwarded, or there is
    /// nobody to forward to.
    pub fn forward(
        &mut self,
        conv: &ConvId,
        uid: u64,
        targets: &[ConvId],
        note: &str,
    ) -> Option<Command> {
        self.account()?;
        let m = self.windows.get(conv)?.by_uid(uid)?;
        let msg = m.server_id.clone()?;
        if !forwardable(&m.body) || self.sharing_blocked(conv) {
            return None;
        }
        let mut seen = Vec::new();
        for t in targets {
            if self.conversations.contains_key(t) && !seen.contains(t) {
                seen.push(t.clone());
            }
        }
        if seen.is_empty() {
            return None;
        }
        for target in &seen {
            self.count_use(target, self.clock);
        }
        let note = note.trim();
        Some(Command::Forward {
            conv: conv.clone(),
            msg,
            targets: seen,
            note: (!note.is_empty()).then(|| note.to_owned()),
            drop_caption: false,
        })
    }

    /// Loads `conv`'s history without opening it: the first page, or else the next older one.
    pub fn load_history_of(&mut self, conv: &ConvId) -> Option<Command> {
        if !self.conversations.contains_key(conv) {
            return None;
        }
        let window = self.windows.entry(conv.clone()).or_default();
        if window.requested {
            return self.request_older(conv);
        }
        window.requested = true;
        window.loading_older = true;
        Some(Command::LoadHistory {
            conv: conv.clone(),
            before: None,
            limit: super::HISTORY_PAGE,
        })
    }

    /// "Send from My Documents": forwards the picked messages of the My Cloud chat to `conv`,
    /// oldest first, at most [`crate::my_docs::MAX_SEND`].
    pub fn send_from_my_docs(&mut self, conv: &ConvId, picks: &[MsgId]) -> Option<Command> {
        self.account()?;
        let cloud = crate::my_docs::cloud_conv(self)?;
        if !self.conversations.contains_key(conv) {
            return None;
        }
        let mut msgs: Vec<(Timestamp, MsgId)> = self
            .windows
            .get(&cloud)?
            .iter()
            .filter(|m| forwardable(&m.body))
            .filter_map(|m| Some((m.ts, m.server_id.clone()?)))
            .filter(|(_, id)| picks.contains(id))
            .collect();
        msgs.sort_by_key(|(ts, _)| *ts);
        msgs.truncate(crate::my_docs::MAX_SEND);
        (!msgs.is_empty()).then(|| Command::ForwardMany {
            conv: cloud,
            msgs: msgs.into_iter().map(|(_, id)| id).collect(),
            targets: vec![conv.clone()],
            note: None,
            drop_caption: false,
        })
    }

    /// The command to delete message `uid` of `conv` for this account only. The message leaves
    /// the log when the server confirms ([`crate::ClientEvent::MessageDeleted`]).
    pub fn delete_for_me(&mut self, conv: &ConvId, uid: u64) -> Option<Command> {
        self.account()?;
        let m = self.windows.get(conv)?.by_uid(uid)?;
        Some(Command::DeleteMessage {
            conv: conv.clone(),
            msg: m.server_id.clone()?,
            only_me: true,
        })
    }

    /// Whether the account, as an admin of group `conv`, may delete message `uid` of another
    /// member for everyone at `now_ms` ([`crate::recall::admin_deletable`]).
    pub fn can_delete_for_all(&self, conv: &ConvId, uid: u64, now_ms: i64) -> bool {
        self.windows
            .get(conv)
            .and_then(|w| w.by_uid(uid))
            .is_some_and(|m| {
                crate::recall::admin_deletable(
                    m,
                    self.my_role(conv),
                    self.role_of(conv, &m.sender),
                    now_ms,
                )
            })
    }

    /// The command for that deletion; `None` when it is not allowed. The message turns into a
    /// recalled one when the server confirms ([`crate::ClientEvent::MessageRecalled`]).
    pub fn delete_for_all(&mut self, conv: &ConvId, uid: u64, now_ms: i64) -> Option<Command> {
        self.account()?;
        if !self.can_delete_for_all(conv, uid, now_ms) {
            return None;
        }
        Some(Command::DeleteMessage {
            conv: conv.clone(),
            msg: self.windows.get(conv)?.by_uid(uid)?.server_id.clone()?,
            only_me: false,
        })
    }

    /// The command to add `users` to group `conv`. People who are already members are left
    /// out when the member list is loaded. `None` for a 1-1 chat or nobody to add.
    pub fn add_members(&mut self, conv: &ConvId, users: &[UserId]) -> Option<Command> {
        self.account()?;
        if !self
            .conversations
            .get(conv)
            .is_some_and(Conversation::is_group)
        {
            return None;
        }
        let known = self.composer().members(conv);
        let mut fresh: Vec<UserId> = Vec::new();
        for u in users {
            let member = known.is_some_and(|k| k.members.contains(u));
            if !member && !fresh.contains(u) && self.my_id() != Some(u) {
                fresh.push(u.clone());
            }
        }
        (!fresh.is_empty()).then(|| Command::AddMembers {
            conv: conv.clone(),
            users: fresh,
        })
    }

    pub(in crate::state) fn message_deleted(&mut self, conv: &ConvId, msg: &MsgId) {
        self.withdraw(conv, msg);
        self.log_history(crate::state::HistoryOp::Delete {
            conv: conv.clone(),
            msg: msg.clone(),
        });
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_server(msg) else {
            return;
        };
        window.remove(uid);
        // The chat list's line follows the newest message left.
        let newest = window.iter().rev().find(|m| !m.body.is_notice()).cloned();
        let mut relisted = false;
        if let Some(c) = self.conversations.get_mut(conv) {
            relisted = c.last_message.is_some() != newest.is_some();
            c.last_message = newest.map(|m| Preview {
                sender: m.sender,
                text: m.body.preview_text(),
                ts: m.ts,
            });
            c.rev += 1;
        }
        // Whether a contact's chat is listed follows whether it has a line.
        if relisted {
            self.resort();
        }
    }

    pub(in crate::state) fn forwarded(&mut self, sent: &[ConvId], failed: &[(ConvId, String)]) {
        if let Some((_, reason)) = failed.first() {
            let lost = failed.len();
            self.set_error(encode(
                &format!(
                    "Could not forward to {lost} conversation{}: {reason}",
                    plural_s(lost)
                ),
                if lost == 1 {
                    "err.forward_one"
                } else {
                    "err.forward_many"
                },
                &[("n", &lost.to_string()), ("e", reason)],
            ));
        }
        if !sent.is_empty() {
            let n = sent.len();
            self.info = Some(encode(
                &format!("Forwarded to {n} conversation{}", plural_s(n)),
                if n == 1 {
                    "info.forwarded_one"
                } else {
                    "info.forwarded_many"
                },
                &[("n", &n.to_string())],
            ));
        }
    }

    /// `users` are now in group `conv`: its roster and member count follow.
    pub(in crate::state) fn members_joined(&mut self, conv: &ConvId, users: &[UserId]) {
        if users.is_empty() {
            return;
        }
        self.composer.add_members(conv, users);
        if let Some(c) = self.conversations.get_mut(conv)
            && let crate::domain::ConversationKind::Group { member_count } = &mut c.kind
        {
            *member_count += u32::try_from(users.len()).unwrap_or(u32::MAX);
            c.rev += 1;
        }
    }

    pub(in crate::state) fn members_added(
        &mut self,
        conv: &ConvId,
        added: &[UserId],
        refused: &[Refusal],
    ) {
        self.members_joined(conv, added);
        let n = added.len();
        if refused.is_empty() {
            self.info = Some(encode(
                &format!("Added {n} member{}", plural_s(n)),
                if n == 1 {
                    "info.added_member"
                } else {
                    "info.added_members"
                },
                &[("n", &n.to_string())],
            ));
        } else {
            self.invites.report = Some(InviteReport::of_people(conv.clone(), n, refused));
        }
    }

    // ---- the "new messages" divider ----------------------------------------------------------

    /// Remembers how many messages were unread when `conv` was opened.
    pub(in crate::state) fn note_unread_on_open(&mut self, conv: &ConvId, count: u32) {
        self.unread_marks.retain(|c, _| c == conv);
        if count > 0 {
            let first = self
                .windows
                .get(conv)
                .and_then(|w| first_unread_in(w, count));
            self.unread_marks
                .insert(conv.clone(), UnreadMark { count, first });
        }
    }

    /// Looks for the divider's place again after history arrived.
    pub(in crate::state) fn resolve_unread_mark(&mut self, conv: &ConvId) {
        let Some(mark) = self.unread_marks.get(conv).copied() else {
            return;
        };
        if mark.first.is_none()
            && let Some(first) = self
                .windows
                .get(conv)
                .and_then(|w| first_unread_in(w, mark.count))
        {
            self.unread_marks.insert(
                conv.clone(),
                UnreadMark {
                    first: Some(first),
                    ..mark
                },
            );
        }
    }

    /// The row id of the first message that was unread when `conv` was opened: the "new
    /// messages" divider goes above it. `None` when it had none, or the conversation is not the
    /// open one.
    pub fn first_unread(&self, conv: &ConvId) -> Option<u64> {
        if self.active() != Some(conv) {
            return None;
        }
        self.unread_marks.get(conv)?.first
    }

    /// How many messages were unread when `conv` was opened (for the divider's label).
    pub fn unread_at_open(&self, conv: &ConvId) -> u32 {
        self.unread_marks.get(conv).map_or(0, |m| m.count)
    }

    // ---- search ------------------------------------------------------------------------------

    /// The loaded messages of `conv` that contain `query` (ignoring case and accents), oldest
    /// first, with where the matches are.
    pub fn search(&self, conv: &ConvId, query: &str) -> Vec<SearchHit> {
        self.search_filtered(conv, query, &crate::search_filter::Filter::default())
    }

    /// [`State::search`] narrowed by sender and sent date (the in-chat filter chips).
    pub fn search_filtered(
        &self,
        conv: &ConvId,
        query: &str,
        filter: &crate::search_filter::Filter,
    ) -> Vec<SearchHit> {
        let Some(window) = self.windows.get(conv) else {
            return Vec::new();
        };
        window
            .iter()
            .filter(|m| filter.allows(&m.sender, m.ts) && filter.allows_mentions(&m.body))
            .filter_map(|m| {
                let text = search::searchable_text(&m.body)?;
                let ranges = search::find_matches(&text, query);
                (!ranges.is_empty()).then_some(SearchHit { uid: m.uid, ranges })
            })
            .collect()
    }
}
impl Command {
    /// A forward that sends photos and videos without their captions when `drop` (the forward
    /// dialog's "Show caption" switched off). Other commands are unchanged.
    #[must_use]
    pub fn drop_caption(mut self, drop: bool) -> Self {
        if let Self::Forward { drop_caption, .. } | Self::ForwardMany { drop_caption, .. } =
            &mut self
        {
            *drop_caption = drop;
        }
        self
    }
}
