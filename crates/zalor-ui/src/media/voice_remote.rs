//! The voice message that goes on while no frame is drawn (Android behind another app).
//!
//! The player lives in the frames of the UI. What it plays is offered here after each of them,
//! and the media notification works on the [`Remote`] until the frames are back.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use zalor_audio::{Pcm, Remote};
use zalor_model::{AttachmentKind, ConvId, MessageBody, MsgId, State, UserId};

/// The voice message the player held at the last frame.
#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "four separate things about the message"
)]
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
    /// The chat has a voice message after this one.
    pub has_next: bool,
    /// The setting to play voice messages in turn.
    pub in_sequence: bool,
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

    /// The voice message after this one in its chat, for while no frame is drawn. With
    /// `unheard`, the first one that was not played since the start. One kept on another site
    /// waits for a press on its card, and is passed over.
    pub fn next(
        &self,
        state: &State,
        now_ms: i64,
        unheard: bool,
    ) -> Option<(Option<MsgId>, String)> {
        if self.check || state.is_hidden(&self.conv) {
            return None;
        }
        let heard = HEARD.lock().unwrap_or_else(PoisonError::into_inner);
        let mut voices = state
            .messages(&self.conv)?
            .iter()
            .filter_map(|m| match &m.body {
                MessageBody::Attachment(a) if a.kind == AttachmentKind::Voice => {
                    a.url.as_ref().map(|url| (m, url))
                }
                _ => None,
            });
        voices.find(|(_, url)| **url == self.url)?;
        voices
            .find(|(m, url)| {
                zalor_model::links::is_zalo_media(url)
                    && !(state.moved().contains_key(url.as_str())
                        || zalor_model::vanish::expired(state.message_ttl(m), m.ts, now_ms)
                        || (unheard && heard.contains(url.as_str())))
            })
            .map(|(m, url)| (m.server_id.clone(), url.clone()))
    }
}

/// A voice message that was started while no frame was drawn, for the player to take up.
#[derive(Debug)]
pub struct HandBack {
    pub account: UserId,
    pub conv: ConvId,
    pub url: String,
    pub pcm: Arc<Pcm>,
    pub audio: Remote,
}

static HANDED: Mutex<Option<HandBack>> = Mutex::new(None);
/// The voice messages played since the start.
static HEARD: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
/// The system's "next" was pressed while frames are drawn.
static NEXT: AtomicBool = AtomicBool::new(false);

pub fn hand_back(voice: HandBack) {
    mark_heard(&voice.url);
    *HANDED.lock().unwrap_or_else(PoisonError::into_inner) = Some(voice);
}

#[cfg(test)]
thread_local! {
    /// How often this thread asked for one of the signals above: tests of other windows take
    /// the signals themselves, so only who asks can be told apart.
    static TAKEN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn taken() -> u32 {
    TAKEN.get()
}

fn asked() {
    #[cfg(test)]
    TAKEN.set(TAKEN.get() + 1);
}

pub(crate) fn take_hand_back() -> Option<HandBack> {
    asked();
    HANDED.lock().unwrap_or_else(PoisonError::into_inner).take()
}

pub(crate) fn mark_heard(url: &str) {
    let mut heard = HEARD.lock().unwrap_or_else(PoisonError::into_inner);
    if !heard.contains(url) {
        heard.insert(url.to_owned());
    }
}

/// Asks the player for the next voice message at its next frame.
pub fn ask_next() {
    NEXT.store(true, Ordering::SeqCst);
}

pub(crate) fn take_next() -> bool {
    asked();
    NEXT.swap(false, Ordering::SeqCst)
}

/// Signing out: nothing of the account that leaves stays.
pub(crate) fn forget() {
    offer(None);
    HANDED.lock().unwrap_or_else(PoisonError::into_inner).take();
    HEARD.lock().unwrap_or_else(PoisonError::into_inner).clear();
    take_next();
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
    asked();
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
            has_next: false,
            in_sequence: false,
        };
        (state, offered)
    }

    #[test]
    fn what_comes_next_is_the_voice_after_it_that_was_not_played() {
        let (mut state, mut offered) = with_a_voice();
        let voice = |id: u32, url: &str| IncomingMessage {
            server_id: MsgId::new(id.to_string()),
            local_id: None,
            sender: UserId::new("2"),
            ts: Timestamp(i64::from(id) * 1000),
            body: MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Voice,
                url: Some(url.into()),
                ..Attachment::default()
            }),
            reactions: Reactions::default(),
        };
        let first = "https://voice.zdn.vn/a";
        let (second, third) = ("https://voice.zdn.vn/b", "https://voice.zdn.vn/c");
        state.apply(ClientEvent::HistoryLoaded {
            conv: offered.conv.clone(),
            messages: vec![
                voice(10, first),
                voice(11, "https://elsewhere.test/x"),
                voice(12, second),
                voice(13, third),
            ],
            has_older: false,
        });
        offered.url = first.into();
        let next = |o: &Offered, unheard| o.next(&state, 20_000, unheard).map(|n| n.1);
        assert_eq!(
            next(&offered, true).as_deref(),
            Some(second),
            "not elsewhere"
        );
        mark_heard(second);
        assert_eq!(next(&offered, true).as_deref(), Some(third));
        assert_eq!(next(&offered, false).as_deref(), Some(second));
        offered.url = third.into();
        assert_eq!(next(&offered, false), None);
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
