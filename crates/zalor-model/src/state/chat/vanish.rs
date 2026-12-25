//! Disappearing messages on [`State`] ([`crate::vanish`]): the setting, the line that tells a
//! change, the ttl of messages and the sweep that deletes the expired ones.
//!
//! Block sharing on [`State`] ([`crate::sharing`]).

use super::State;
use crate::domain::{DeliveryStatus, IncomingMessage, Message, MessageBody, Preview};
use crate::event::Command;
use crate::group_admin::Role;
use crate::ids::{ConvId, MsgId};
use crate::reactions::Reactions;
use crate::sharing::SharingEvent;
use crate::system_line::{encode, token};
use crate::vanish::{
    DURATIONS_MS, Denied, TtlChange, Vanish, VanishCommand, VanishEvent, VanishSnapshot, event_id,
    expired, parse_event_id,
};
use crate::window::MessageWindow;

/// An expired row: its row id and server id.
type Dead = (u64, Option<MsgId>);

/// A change that echoes one made a moment ago (ours, then the server's control) is one line.
const ECHO_MS: i64 = 15_000;

impl State {
    pub fn vanish(&self) -> &Vanish {
        &self.vanish
    }

    /// The ttl of `conv` in milliseconds, 0 for none.
    pub fn conv_ttl(&self, conv: &ConvId) -> i64 {
        self.vanish.conv_ttl(conv)
    }

    /// The ttl of `message`, 0 for none.
    pub fn message_ttl(&self, message: &Message) -> i64 {
        self.vanish
            .message_ttl(message.uid, message.server_id.as_ref())
    }

    /// Why the account cannot set the ttl of `conv` (`BkFw` `canSetTTL`); `None` when it can.
    /// "My Documents" and Official Accounts have no such row at all.
    pub fn ttl_denied(&self, conv: &ConvId) -> Option<Denied> {
        let c = self.conversations.get(conv)?;
        if !matches!(c.special, crate::domain::SpecialChat::None) {
            return Some(Denied::SendToMe);
        }
        if c.is_group() && self.my_role(conv) != Role::Owner {
            return Some(Denied::NotOwner);
        }
        None
    }

    /// Whether the conversation shows the "Disappearing messages" row (`cs`): not "My Documents"
    /// and not an Official Account.
    pub fn ttl_row_shown(&self, conv: &ConvId) -> bool {
        self.ttl_denied(conv) != Some(Denied::SendToMe)
    }

    /// Asks the server to set the ttl of `conv` (the picker's Confirm). `None` when it is not
    /// allowed, not one of the choices, or already so. The setting changes when the server's
    /// answer comes ([`VanishEvent::Changed`]).
    pub fn set_conv_ttl(&mut self, conv: &ConvId, ttl_ms: i64) -> Option<Command> {
        self.account()?;
        if self.ttl_denied(conv).is_some()
            || !DURATIONS_MS.contains(&ttl_ms)
            || self.vanish.conv_ttl(conv) == ttl_ms
        {
            return None;
        }
        Some(Command::Vanish(VanishCommand::Set {
            conv: conv.clone(),
            ttl_ms,
        }))
    }

    /// The introduction was shown ("Got it"); it does not come again.
    pub fn vanish_intro_done(&mut self) {
        self.vanish.intro_done();
    }

    pub(in crate::state) fn apply_vanish(&mut self, event: VanishEvent) {
        match event {
            VanishEvent::Loaded(list) => self.vanish.replace_convs(list),
            VanishEvent::Changed(change) => self.ttl_changed(change),
            VanishEvent::MessageTtls(list) => {
                for (id, ttl) in list {
                    self.vanish.set_by_server(id, ttl);
                }
            }
            VanishEvent::SetFailed { reason, .. } => self.set_outside_error(reason),
            VanishEvent::Unchecked { conv, ttl_ms } => self.ttl_unchecked(conv, ttl_ms),
        }
    }

    fn ttl_changed(&mut self, change: TtlChange) {
        // Communities do not support it (`subAct` 1): the conversation keeps what it had.
        if change.sub_act != 1 {
            self.vanish.set_conv(&change.conv, change.ttl_ms);
        }
        if self.my_id() == Some(&change.actor) && change.sub_act == 0 {
            self.vanish.changed(change.ttl_ms);
        }
        if !change.show_line || self.echoed(&change) {
            return;
        }
        let me = self.my_id() == Some(&change.actor);
        let name = if me {
            "You"
        } else {
            self.display_name(&change.actor)
        };
        let fallback = crate::vanish::english_line(name, change.ttl_ms);
        let who = if me {
            token("chats.you")
        } else {
            name.to_owned()
        };
        let time = token(&format!("dur:{}", change.ttl_ms));
        let key = match change.sub_act {
            1 => "vanish.community",
            2 if me => "vanish.zbiz",
            3 if me => "vanish.owner_changed_you",
            3 => "vanish.owner_changed_other",
            _ if change.ttl_ms > 0 => "vanish.line_set",
            _ => "vanish.line_stop",
        };
        let text = encode(&fallback, key, &[("who", &who), ("t", &time)]);
        let message = IncomingMessage {
            server_id: event_id(&change),
            local_id: None,
            sender: change.actor.clone(),
            ts: change.ts,
            body: MessageBody::Notice(text),
            reactions: Reactions::default(),
        };
        self.message_received(change.conv, message);
    }

    /// The quiet line that says the time could not be checked.
    fn ttl_unchecked(&mut self, conv: ConvId, ttl_ms: i64) {
        let Some(me) = self.my_id().cloned() else {
            return;
        };
        let ts = self
            .windows
            .get(&conv)
            .and_then(|w| w.iter().next_back())
            .map_or(crate::ids::Timestamp(0), |m| m.ts);
        let (key, fallback) = if ttl_ms > 0 {
            (
                "vanish.unchecked_time",
                "The disappearing-message setting could not be checked. Sending with the last one known.",
            )
        } else {
            (
                "vanish.unchecked",
                "Disappearing-message settings could not be checked.",
            )
        };
        let time = token(&format!("dur:{ttl_ms}"));
        let message = IncomingMessage {
            server_id: MsgId::new(format!("ev:ttlcheck:{}", ts.millis())),
            local_id: None,
            sender: me,
            ts,
            body: MessageBody::Notice(encode(fallback, key, &[("t", &time)])),
            reactions: Reactions::default(),
        };
        self.message_received(conv, message);
    }

    /// Whether the log already has this change from a moment ago.
    fn echoed(&self, change: &TtlChange) -> bool {
        self.windows.get(&change.conv).is_some_and(|w| {
            w.iter().rev().take(8).any(|m| {
                m.server_id
                    .as_ref()
                    .and_then(parse_event_id)
                    .is_some_and(|(ttl, sub, actor)| {
                        ttl == change.ttl_ms
                            && sub == change.sub_act
                            && actor == change.actor
                            && (m.ts.millis() - change.ts.millis()).abs() <= ECHO_MS
                    })
            })
        })
    }

    /// Remembers the ttl a message was sent with (the conversation's at that moment).
    pub(in crate::state) fn stamp_ttl(&mut self, conv: &ConvId, uid: u64) {
        let ttl = self.vanish.conv_ttl(conv);
        self.vanish.set_by_uid(uid, ttl);
    }

    /// When [`Self::sweep_vanished`] next has something to delete, in milliseconds.
    pub fn next_vanish_ms(&self) -> Option<i64> {
        let found = self.next_found_expiry();
        if !self.vanish.any_message() {
            return found;
        }
        self.vanish
            .due()
            .keep(self.windows.values().map(MessageWindow::stamp));
        let loaded = self
            .windows
            .values()
            .filter_map(|w| self.window_due(w))
            .min();
        loaded.into_iter().chain(found).min()
    }

    /// When the first message of `window` disappears.
    fn window_due(&self, window: &MessageWindow) -> Option<i64> {
        self.vanish.due().of(window.stamp(), || {
            window
                .iter()
                .filter(|m| {
                    !matches!(
                        m.status,
                        DeliveryStatus::Pending | DeliveryStatus::Failed { .. }
                    )
                })
                .filter_map(|m| {
                    let ttl = self.message_ttl(m);
                    (ttl > 0).then(|| m.ts.millis().saturating_add(ttl))
                })
                .min()
        })
    }

    /// Deletes the messages whose time is up, from the log, the chat list's line and the stars,
    /// and tells the client which to drop from its own stores (`8Nax` `filterDBMessage`, which
    /// the original runs on every read; here it runs on a timer too, so an open chat shrinks
    /// as it counts down). Pending and failed sends are kept.
    pub fn sweep_vanished(&mut self, now_ms: i64) -> Vec<Command> {
        self.unlist_expired(now_ms);
        if !self.vanish.any_message() {
            return Vec::new();
        }
        let mut gone: Vec<(ConvId, Vec<Dead>)> = Vec::new();
        for (conv, window) in &self.windows {
            if self.window_due(window).is_none_or(|at| at > now_ms) {
                continue;
            }
            let dead: Vec<Dead> = window
                .iter()
                .filter(|m| {
                    !matches!(
                        m.status,
                        DeliveryStatus::Pending | DeliveryStatus::Failed { .. }
                    )
                })
                .filter(|m| expired(self.message_ttl(m), m.ts, now_ms))
                .map(|m| (m.uid, m.server_id.clone()))
                .collect();
            if !dead.is_empty() {
                gone.push((conv.clone(), dead));
            }
        }
        if gone.is_empty() {
            return Vec::new();
        }
        // The expired messages are to leave the chat cache too.
        self.mark_changed();
        self.expired_in
            .extend(gone.iter().map(|(conv, _)| conv.clone()));
        let mut commands = Vec::new();
        let mut relisted = false;
        for (conv, dead) in gone {
            let mut ids = Vec::new();
            if let Some(window) = self.windows.get_mut(&conv) {
                for (uid, _) in &dead {
                    window.remove(*uid);
                }
                let newest = window.iter().rev().find(|m| !m.body.is_notice()).cloned();
                if let Some(c) = self.conversations.get_mut(&conv) {
                    relisted |= c.last_message.is_some() != newest.is_some();
                    c.last_message = newest.map(|m| Preview {
                        sender: m.sender,
                        text: m.body.preview_text(),
                        ts: m.ts,
                    });
                    c.rev += 1;
                }
            }
            for (uid, server_id) in dead {
                self.vanish.forget(uid, server_id.as_ref());
                if let Some(id) = server_id {
                    self.drop_star(&conv, &id);
                    self.withdraw(&conv, &id);
                    self.log_history(crate::state::HistoryOp::Delete {
                        conv: conv.clone(),
                        msg: id.clone(),
                    });
                    ids.push(id);
                }
            }
            if !ids.is_empty() {
                commands.push(Command::Vanish(VanishCommand::Purge { conv, ids }));
            }
        }
        // Whether a contact's chat is listed follows whether it has a line.
        if relisted {
            self.resort();
        }
        commands
    }

    /// The ttl a snapshot keeps: the conversations' and that of the messages it holds.
    pub(in crate::state) fn vanish_snapshot(&self) -> VanishSnapshot {
        let mut snapshot = self.vanish.snapshot();
        let mut have: std::collections::HashSet<MsgId> =
            snapshot.messages.iter().map(|(id, _)| id.clone()).collect();
        for window in self.windows.values() {
            for m in window.iter() {
                let ttl = self.message_ttl(m);
                if let Some(id) = &m.server_id
                    && ttl > 0
                    && have.insert(id.clone())
                {
                    snapshot.messages.push((id.clone(), ttl));
                }
            }
        }
        snapshot.messages.sort();
        snapshot
    }

    pub(in crate::state) fn restore_vanish(&mut self, snapshot: VanishSnapshot) {
        self.vanish.restore(snapshot);
    }
}

impl State {
    /// Whether `conv` has block sharing on: its messages are not forwarded or copied and its
    /// photos and videos are not saved.
    pub fn sharing_blocked(&self, conv: &ConvId) -> bool {
        self.sharing_blocked.contains(conv)
    }

    /// Whether it is known in which chats sharing is blocked: `Some(true)` once the list was
    /// read, `Some(false)` when that failed, `None` while nothing has answered. Until it is
    /// `Some(true)`, [`Self::sharing_blocked`] says `false` of chats that may block it.
    pub fn sharing_read(&self) -> Option<bool> {
        self.sharing_read
    }

    /// Asks for the list again, unless it was read.
    pub fn request_sharing(&mut self) -> Option<Command> {
        self.account()?;
        if self.sharing_read == Some(true) {
            return None;
        }
        self.sharing_read = None;
        Some(Command::Vanish(VanishCommand::LoadSharing))
    }

    pub(in crate::state) fn apply_sharing(&mut self, event: SharingEvent) {
        match event {
            SharingEvent::Loaded(list) => {
                self.sharing_blocked = list.into_iter().collect();
                self.sharing_read = Some(true);
            }
            SharingEvent::Failed => {
                // A list read earlier stays the best that is known.
                self.sharing_read.get_or_insert(false);
            }
            SharingEvent::Changed { conv, blocked } => {
                if blocked {
                    self.sharing_blocked.insert(conv);
                } else {
                    self.sharing_blocked.remove(&conv);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Account, ClientEvent, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId,
        Reactions, Timestamp, UserId,
    };

    #[test]
    fn block_sharing_stops_forwarding_until_it_is_off() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let (a, b) = (ConvId::new("a"), ConvId::new("b"));
        s.apply(ClientEvent::ConversationsLoaded(
            [&a, &b]
                .into_iter()
                .map(|c| {
                    Conversation::new(
                        c.clone(),
                        ConversationKind::Direct {
                            peer: UserId::new("bob"),
                        },
                        "Bob",
                    )
                })
                .collect(),
        ));
        s.apply(ClientEvent::MessageReceived {
            conv: a.clone(),
            message: IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("bob"),
                ts: Timestamp::from_millis(1),
                body: MessageBody::Text("hi".into()),
                reactions: Reactions::default(),
            },
        });
        let uid = s
            .messages(&a)
            .and_then(|w| w.by_server_id(&MsgId::new("m1")))
            .map(|m| m.uid)
            .unwrap();
        s.apply(ClientEvent::Sharing(SharingEvent::Loaded(vec![a.clone()])));
        assert!(s.sharing_blocked(&a) && !s.sharing_blocked(&b));
        assert!(!s.can_forward_all(&a, &[uid]));
        assert!(s.forward(&a, uid, std::slice::from_ref(&b), "").is_none());
        s.apply(ClientEvent::Sharing(SharingEvent::Changed {
            conv: a.clone(),
            blocked: false,
        }));
        assert!(s.forward(&a, uid, std::slice::from_ref(&b), "").is_some());
    }
}
