//! The voice message that goes on while no frame is drawn (Android behind another app).
//!
//! The player lives in the frames of the UI. What it plays is offered here after each of them,
//! and the media notification works on the [`Remote`] until the frames are back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use zalor_audio::Remote;
use zalor_model::{ConvId, MessageBody, MsgId, State, UserId};

/// The voice message the player held at the last frame.
#[derive(Clone, Debug)]
pub struct Offered {
    pub audio: Remote,
    /// Its number on the media hub.
    pub id: u64,
    /// The app was locked then: nothing may be made to sound.
    pub locked: bool,
    /// The device check's own clip: of no account and no chat.
    pub check: bool,
    /// Whose it is.
    pub account: UserId,
    pub conv: ConvId,
    pub message: Option<MsgId>,
    pub url: String,
}

impl Offered {
    /// Whether it may still be heard: asked of the model for as long as no frame is drawn, and
    /// before it goes on again. Not behind the lock, after signing out, from a chat that is
    /// hidden, or once the message was recalled, deleted or has disappeared.
    pub fn may_sound(&self, state: &State, now_ms: i64) -> bool {
        !self.locked
            && (self.check
                || (state.account().is_some_and(|a| a.user_id == self.account)
                    && !state.is_hidden(&self.conv)
                    && state.messages(&self.conv).is_some_and(|log| {
                        log.iter().any(|m| {
                            m.server_id == self.message
                                && matches!(&m.body, MessageBody::Attachment(a)
                            if a.url.as_deref() == Some(&self.url))
                                && !zalor_model::vanish::expired(state.message_ttl(m), m.ts, now_ms)
                        })
                    })))
    }
}

static OFFERED: Mutex<Option<Offered>> = Mutex::new(None);
/// Whether it was worked on from outside since the last frame.
static LEFT: AtomicBool = AtomicBool::new(false);

/// What can go on without frames, if anything.
pub fn offered() -> Option<Offered> {
    OFFERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

pub(crate) fn offer(now: Option<Offered>) {
    *OFFERED.lock().unwrap_or_else(PoisonError::into_inner) = now;
}

/// Says that the frames stopped: what ends from now on starts nothing after it.
pub fn left_alone() {
    LEFT.store(true, Ordering::SeqCst);
}

/// Whether [`left_alone`] was said since the last call.
pub(crate) fn take_left() -> bool {
    LEFT.swap(false, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use zalor_model::{
        Account, Attachment, AttachmentKind, ClientEvent, IncomingMessage, ListEvent, Reactions,
        Timestamp,
    };

    use super::*;

    fn me() -> UserId {
        UserId::new("me")
    }

    fn with_a_voice() -> (State, Offered) {
        let conv = ConvId::new("u:2");
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: me(),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let attachment = Attachment {
            kind: AttachmentKind::Voice,
            url: Some("v".into()),
            ..Attachment::default()
        };
        state.apply(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: vec![IncomingMessage {
                server_id: MsgId::new("7"),
                local_id: None,
                sender: UserId::new("2"),
                ts: Timestamp(1000),
                body: MessageBody::Attachment(attachment),
                reactions: Reactions::default(),
            }],
            has_older: false,
        });
        let mut player = zalor_audio::Player::new(Box::new(zalor_audio::FakeOutput::default()));
        player.load(zalor_audio::Pcm {
            rate: 1000,
            channels: 1,
            samples: vec![0.0; 10],
        });
        let offered = Offered {
            audio: player.remote().expect("loaded"),
            id: 1,
            locked: false,
            check: false,
            account: me(),
            conv,
            message: Some(MsgId::new("7")),
            url: "v".into(),
        };
        (state, offered)
    }

    #[test]
    fn nothing_that_is_gone_or_hidden_sounds() {
        let (state, offered) = with_a_voice();
        assert!(offered.may_sound(&state, 2000));
        let locked = Offered {
            locked: true,
            ..offered.clone()
        };
        assert!(!locked.may_sound(&state, 2000));
        assert!(!offered.may_sound(&State::new(), 2000), "signed out");

        let (mut state, offered) = with_a_voice();
        state.apply(ClientEvent::List(ListEvent::HiddenSet(vec![
            offered.conv.clone(),
        ])));
        assert!(!offered.may_sound(&state, 2000), "hidden");

        let (mut state, offered) = with_a_voice();
        state.apply(ClientEvent::MessageDeleted {
            conv: offered.conv.clone(),
            msg: MsgId::new("7"),
        });
        assert!(!offered.may_sound(&state, 2000), "deleted");

        let (mut state, offered) = with_a_voice();
        state.apply(ClientEvent::MessageRecalled {
            conv: offered.conv.clone(),
            msg: MsgId::new("7"),
        });
        assert!(!offered.may_sound(&state, 2000), "recalled");
    }
}
