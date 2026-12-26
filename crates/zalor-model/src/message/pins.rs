//! Pinned messages: the board under a conversation's header.
//!
//! Zalo keeps a per-conversation list of pinned messages (the newest first). The model holds
//! what the client last reported for each conversation, asks for it once when the conversation
//! is opened, and applies realtime changes.

use crate::event::{ClientEvent, Command};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::state::State;

/// The prefix of the ids of pins that are not messages ([`topic_pin_id`]).
const TOPIC_PIN: &str = "topic:";

/// The id of a pinned poll or note (`kind` is Zalo's topic type, `topic` its board id). It
/// takes the place of a message id, which these do not have.
pub fn topic_pin_id(kind: i64, topic: &str, poll: Option<i64>) -> MsgId {
    let poll = poll.map(|p| p.to_string()).unwrap_or_default();
    MsgId::new(format!("{TOPIC_PIN}{kind}:{topic}:{poll}"))
}

/// The topic type and (for a poll) the poll id of a pin that is not a message; `None` for a
/// pinned message.
pub fn topic_pin(msg: &MsgId) -> Option<(i64, Option<i64>)> {
    let mut parts = msg.as_str().strip_prefix(TOPIC_PIN)?.split(':');
    let kind = parts.next()?.parse().ok()?;
    Some((kind, parts.nth(1).and_then(|p| p.parse().ok())))
}

/// A pinned message, as the pin list describes it. The message itself may not be loaded.
/// Pinned polls and notes are listed too, under a [`topic_pin_id`].
#[derive(Clone, PartialEq, Eq)]
pub struct PinnedMessage {
    /// The message's server id.
    pub msg: MsgId,
    pub sender: UserId,
    /// The sender's name as the pin carries it (may be empty).
    pub sender_name: String,
    /// One line describing the message: its text, or `[Photo]`, `[Sticker]`, ...
    pub preview: String,
    /// When the message was sent (`Timestamp(0)` when the pin does not say).
    pub ts: Timestamp,
    /// When it was pinned (`Timestamp(0)` when unknown).
    pub pinned_at: Timestamp,
    /// Who pinned it, when known.
    pub pinned_by: Option<UserId>,
    /// The picture of a pinned photo, GIF or video, when the pin carries one.
    pub picture: Option<PinPicture>,
}

zalo_redact::redacted_debug!(struct PinnedMessage { msg, sender, ts, pinned_at, pinned_by });

/// The addresses of a pinned message's picture.
#[derive(Clone, PartialEq, Eq)]
pub struct PinPicture {
    /// The small picture.
    pub thumb: String,
    /// What the picture viewer opens: the largest picture the pin names. `None` for a video,
    /// whose pin only has its poster.
    pub full: Option<String>,
}

zalo_redact::redacted_debug!(
    struct PinPicture {}
);

/// The pinned messages of one conversation, newest pin first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinBoard {
    pub(crate) items: Vec<PinnedMessage>,
    /// The list was asked for (it is asked for once per conversation and session).
    pub(crate) requested: bool,
    /// The client answered (possibly with an empty list).
    pub(crate) loaded: bool,
    /// A pin or unpin is in flight for these messages.
    pub(crate) busy: Vec<MsgId>,
    /// Bumped on every change.
    pub(crate) rev: u64,
}

impl PinBoard {
    /// Pinned messages, newest pin first.
    pub fn items(&self) -> &[PinnedMessage] {
        &self.items
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn is_pinned(&self, msg: &MsgId) -> bool {
        self.items.iter().any(|p| &p.msg == msg)
    }

    /// A pin or unpin of `msg` waits for the server.
    pub fn is_busy(&self, msg: &MsgId) -> bool {
        self.busy.contains(msg)
    }

    fn touch(&mut self) {
        self.rev += 1;
    }
}

impl State {
    /// The pinned messages of `conv`, if the client reported them.
    pub fn pins(&self, conv: &ConvId) -> Option<&PinBoard> {
        self.pins.get(conv)
    }

    /// Whether `msg` of `conv` is pinned (as far as the model knows).
    pub fn is_pinned(&self, conv: &ConvId, msg: &MsgId) -> bool {
        self.pins.get(conv).is_some_and(|b| b.is_pinned(msg))
    }

    /// The command that loads `conv`'s pinned messages, the first time it is opened.
    pub(crate) fn request_pins(&mut self, conv: &ConvId) -> Option<Command> {
        let board = self.pins.entry(conv.clone()).or_default();
        if board.requested {
            return None;
        }
        board.requested = true;
        Some(Command::LoadPins { conv: conv.clone() })
    }

    /// Pins (`pin`) or unpins the message `uid` of `conv`. The board changes when the client
    /// confirms it (`PinAdded` / `PinRemoved`). `None` when signed out, the message is unknown
    /// or not on the server yet, it already is in the asked state, a change is in flight, or the
    /// group reserves pins to its owner and admins (`setTopicOnly`) and the account is neither.
    pub fn set_pinned(&mut self, conv: &ConvId, uid: u64, pin: bool) -> Option<Command> {
        self.account()?;
        let msg = self.messages(conv)?.by_uid(uid)?.server_id.clone()?;
        self.set_pinned_id(conv, &msg, pin)
    }

    /// [`State::set_pinned`] by server id (the banner's unpin, for a message that may not be
    /// loaded).
    pub fn set_pinned_id(&mut self, conv: &ConvId, msg: &MsgId, pin: bool) -> Option<Command> {
        self.account()?;
        if !self.may(conv, crate::group_admin::Action::PinMessage) {
            return None;
        }
        let board = self.pins.entry(conv.clone()).or_default();
        if board.is_pinned(msg) == pin || board.is_busy(msg) {
            return None;
        }
        board.busy.push(msg.clone());
        board.touch();
        Some(if pin {
            Command::Pin {
                conv: conv.clone(),
                msg: msg.clone(),
            }
        } else {
            Command::Unpin {
                conv: conv.clone(),
                msg: msg.clone(),
            }
        })
    }

    /// Moves a group's pinned message above the other pins. `None` when not signed in, `conv`
    /// is not a group, `msg` is not pinned or already first, a change is in flight, or the
    /// account may not pin.
    pub fn pin_to_top(&mut self, conv: &ConvId, msg: &MsgId) -> Option<Command> {
        self.account()?;
        if !self
            .conversation(conv)
            .is_some_and(crate::Conversation::is_group)
            || !self.may(conv, crate::group_admin::Action::PinMessage)
        {
            return None;
        }
        let board = self.pins.get_mut(conv)?;
        if !board.is_pinned(msg) || board.is_busy(msg) || board.items[0].msg == *msg {
            return None;
        }
        board.busy.push(msg.clone());
        board.touch();
        Some(Command::PinToTop {
            conv: conv.clone(),
            msg: msg.clone(),
        })
    }

    /// The reaction and pin events of [`State::apply`].
    pub(crate) fn apply_social(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::ReactionChanged {
                conv,
                msg,
                user,
                emoji,
                action,
            } => self.reaction_changed(&conv, &msg, &user, emoji, action.as_deref()),
            ClientEvent::ReactionFailed {
                conv,
                msg,
                emoji,
                reason,
            } => self.reaction_failed(&conv, &msg, emoji.as_deref(), &reason),
            ClientEvent::PinsLoaded { conv, pins } => self.pins_loaded(conv, pins),
            ClientEvent::PinAdded { conv, pin } => self.pin_added(conv, pin),
            ClientEvent::PinRemoved { conv, msg } => self.pin_removed(conv, &msg),
            ClientEvent::PinFailed { conv, msg, reason } => self.pin_failed(&conv, &msg, reason),
            _ => {}
        }
    }

    pub(crate) fn pins_loaded(&mut self, conv: ConvId, items: Vec<PinnedMessage>) {
        let board = self.pins.entry(conv).or_default();
        board.requested = true;
        board.loaded = true;
        board.items = items;
        board.touch();
    }

    pub(crate) fn pin_added(&mut self, conv: ConvId, pin: PinnedMessage) {
        let board = self.pins.entry(conv).or_default();
        board.busy.retain(|m| m != &pin.msg);
        board.items.retain(|p| p.msg != pin.msg);
        board.items.insert(0, pin);
        board.touch();
    }

    pub(crate) fn pin_removed(&mut self, conv: ConvId, msg: &MsgId) {
        let board = self.pins.entry(conv).or_default();
        board.busy.retain(|m| m != msg);
        board.items.retain(|p| &p.msg != msg);
        board.touch();
    }

    /// A pin or unpin failed: the board stays as it was; the reason is shown as the error.
    pub(crate) fn pin_failed(&mut self, conv: &ConvId, msg: &MsgId, reason: String) {
        if let Some(board) = self.pins.get_mut(conv) {
            board.busy.retain(|m| m != msg);
            board.touch();
        }
        self.set_outside_error(reason);
    }
}
