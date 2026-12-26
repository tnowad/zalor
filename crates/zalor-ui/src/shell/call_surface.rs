//! What a phone's call surfaces (the ringing and ongoing notifications, the call screen over
//! the lock screen, the missed-call notification, picture in picture) may show and do. The
//! rules are here rather than in the Android app so that they are tested on the desktop.

use std::time::{Duration, Instant};

/// Who a call surface names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub name: String,
    /// Whether the chat may be shown by its picture and offered to open or call back: not
    /// behind the app lock and not for a hidden chat.
    pub reachable: bool,
}

/// `name` as a call surface may show it. A hidden chat, and every chat while the app is
/// locked, is "Zalo".
#[must_use]
pub fn caller(name: &str, hidden: bool, locked: bool) -> Caller {
    let reachable = !hidden && !locked;
    Caller {
        name: if reachable && !name.is_empty() {
            name.to_owned()
        } else {
            "Zalo".to_owned()
        },
        reachable,
    }
}

/// A button of a call notification or of picture in picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Mute,
    Camera,
    HangUp,
    Speaker,
}

impl Button {
    /// The number `Pip.java` and `CallNotify.java` give it.
    #[must_use]
    pub fn from_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Mute),
            1 => Some(Self::Camera),
            2 => Some(Self::HangUp),
            3 => Some(Self::Speaker),
            _ => None,
        }
    }
}

/// Whether a camera that is `on` may be switched: behind the app lock it is only ever turned
/// off. The microphone, the loudspeaker and hanging up are the call's own controls, which work
/// behind the lock as the call does.
#[must_use]
pub fn may_switch_camera(on: bool, locked: bool) -> bool {
    on || !locked
}

/// Whether a running call may float over other apps: a locked app closes the small window and
/// a hidden chat never has one.
#[must_use]
pub fn may_float(hidden: bool, locked: bool) -> bool {
    !hidden && !locked
}

/// How long "Call back" may wait for the app to be ready (started, signed in, unlocked).
pub const CALL_BACK_WAIT: Duration = Duration::from_secs(60);

/// What to do now about a "Call back" that was tapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallBack {
    Wait,
    /// Too old, or of a chat that must not be opened this way.
    Drop,
    Call,
}

/// The app as far as "Call back" minds it.
#[derive(Clone, Copy, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts")]
pub struct Ready {
    pub foreground: bool,
    pub locked: bool,
    /// Signed in, with the chat loaded and the hidden chats known.
    pub chat_known: bool,
    pub hidden: bool,
}

/// Decides about a "Call back" tapped at `asked`. It never calls later than
/// [`CALL_BACK_WAIT`] after the tap, so an unlock hours on dials nobody.
#[must_use]
pub fn call_back(asked: Instant, now: Instant, ready: Ready) -> CallBack {
    if now.saturating_duration_since(asked) > CALL_BACK_WAIT {
        CallBack::Drop
    } else if !ready.foreground || ready.locked || !ready.chat_known {
        CallBack::Wait
    } else if ready.hidden {
        CallBack::Drop
    } else {
        CallBack::Call
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_chat_and_a_locked_app_name_nobody_and_offer_nothing() {
        assert_eq!(
            caller("Lan", false, false),
            Caller {
                name: "Lan".into(),
                reachable: true
            }
        );
        for (hidden, locked) in [(true, false), (false, true), (true, true)] {
            let shown = caller("Lan", hidden, locked);
            assert_eq!((shown.name.as_str(), shown.reachable), ("Zalo", false));
        }
        assert_eq!(caller("", false, false).name, "Zalo");
    }

    #[test]
    fn the_buttons_keep_their_numbers() {
        let all = [
            Button::Mute,
            Button::Camera,
            Button::HangUp,
            Button::Speaker,
        ];
        for (code, button) in (0..).zip(all) {
            assert_eq!(Button::from_code(code), Some(button));
        }
        assert_eq!(Button::from_code(4), None);
        assert_eq!(Button::from_code(-1), None);
    }

    #[test]
    fn behind_the_lock_a_camera_only_goes_off() {
        assert!(may_switch_camera(true, true));
        assert!(!may_switch_camera(false, true));
        assert!(may_switch_camera(false, false));
    }

    #[test]
    fn only_an_unlocked_app_and_a_chat_in_the_open_float() {
        assert!(may_float(false, false));
        assert!(!may_float(true, false));
        assert!(!may_float(false, true));
    }

    #[test]
    fn call_back_waits_for_the_app_but_not_for_long() {
        let asked = Instant::now();
        let ready = Ready {
            foreground: true,
            locked: false,
            chat_known: true,
            hidden: false,
        };
        assert_eq!(call_back(asked, asked, ready), CallBack::Call);
        for waiting in [
            Ready {
                foreground: false,
                ..ready
            },
            Ready {
                locked: true,
                ..ready
            },
            // Before the hidden chats are known every chat reads as hidden: not yet a "no".
            Ready {
                chat_known: false,
                hidden: true,
                ..ready
            },
        ] {
            assert_eq!(call_back(asked, asked, waiting), CallBack::Wait);
        }
        let hidden = Ready {
            hidden: true,
            ..ready
        };
        assert_eq!(call_back(asked, asked, hidden), CallBack::Drop);
        let late = asked + CALL_BACK_WAIT + Duration::from_secs(1);
        assert_eq!(call_back(asked, late, ready), CallBack::Drop);
    }
}
