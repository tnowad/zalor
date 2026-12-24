//! Turning a voice call into a video call: ask, the other side accepts or declines, both with a
//! time limit, and no camera before the user has agreed (`docs/re/calls.md` §10.11).
//!
//! The rules only. Zalo Android sends this as socket commands 412 / 421; what the PC session
//! zalor uses would send or receive is not known (12056 has no known parameters), so nothing here
//! is put on the wire and the app does not offer it yet. A transport maps [`Message`] to the wire
//! and feeds what arrives to [`Upgrade::receive`].

use std::time::{Duration, Instant};

/// How long we wait for the other side's answer (Android: 30 s).
pub const ASK_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the other side's question stays up (Android: 60 s).
pub const PROMPT_TIMEOUT: Duration = Duration::from_mins(1);

/// What goes to, or comes from, the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    /// Android 412.
    Ask,
    /// Android 421, reason 10.
    Accept,
    /// Android 421, reason 11.
    Decline,
}

/// What happens to the call here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Send(Message),
    /// Show "switch to video?"; answer with [`Upgrade::answer`].
    Prompt,
    /// Take the question down unanswered.
    PromptGone,
    /// Both agreed: the camera may be turned on now, and not before.
    Video,
    /// The other side said no.
    Refused,
    /// The other side did not answer in time.
    NoAnswer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Voice,
    Asking(Instant),
    Asked(Instant),
    Video,
}

/// The switch of one voice call.
#[derive(Debug, Default)]
pub struct Upgrade {
    state: State,
}

impl Upgrade {
    /// The user wants video. Nothing when a question is already open or the call has video.
    pub fn ask(&mut self, now: Instant) -> Vec<Outcome> {
        match self.state {
            State::Voice => {
                self.state = State::Asking(now + ASK_TIMEOUT);
                vec![Outcome::Send(Message::Ask)]
            }
            // They asked first: asking back is agreeing.
            State::Asked(_) => self.answer(true),
            State::Asking(_) | State::Video => Vec::new(),
        }
    }

    /// The user answered the question.
    pub fn answer(&mut self, accept: bool) -> Vec<Outcome> {
        if !matches!(self.state, State::Asked(_)) {
            return Vec::new();
        }
        if accept {
            self.state = State::Video;
            vec![Outcome::Send(Message::Accept), Outcome::Video]
        } else {
            self.state = State::Voice;
            vec![Outcome::Send(Message::Decline)]
        }
    }

    pub fn receive(&mut self, message: Message, now: Instant) -> Vec<Outcome> {
        match (self.state, message) {
            (State::Voice, Message::Ask) => {
                self.state = State::Asked(now + PROMPT_TIMEOUT);
                vec![Outcome::Prompt]
            }
            // Both asked at once: both users agreed already.
            (State::Asking(_), Message::Ask) => {
                self.state = State::Video;
                vec![Outcome::Send(Message::Accept), Outcome::Video]
            }
            // Their earlier answer was lost; say yes again.
            (State::Video, Message::Ask) => vec![Outcome::Send(Message::Accept)],
            (State::Asking(_), Message::Accept) => {
                self.state = State::Video;
                vec![Outcome::Video]
            }
            (State::Asking(_), Message::Decline) => {
                self.state = State::Voice;
                vec![Outcome::Refused]
            }
            // An answer to a question that is closed (timed out here) turns nothing on; a
            // repeated question keeps the first one's time limit.
            _ => Vec::new(),
        }
    }

    pub fn poll_timeout(&self) -> Option<Instant> {
        match self.state {
            State::Asking(t) | State::Asked(t) => Some(t),
            State::Voice | State::Video => None,
        }
    }

    pub fn handle_timeout(&mut self, now: Instant) -> Vec<Outcome> {
        match self.state {
            State::Asking(t) if now >= t => {
                self.state = State::Voice;
                vec![Outcome::NoAnswer]
            }
            State::Asked(t) if now >= t => {
                self.state = State::Voice;
                vec![Outcome::Send(Message::Decline), Outcome::PromptGone]
            }
            _ => Vec::new(),
        }
    }
}
