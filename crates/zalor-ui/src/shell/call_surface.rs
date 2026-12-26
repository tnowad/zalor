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

/// Where a call's name would show on the phone itself, past [`caller`]'s rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// The ringing notification, which is also the heads-up over another app.
    Notification,
    /// The call screen, which opens over the lock screen.
    Screen,
}

/// The phone and the two settings that decide whether a call is named on it.
#[derive(Clone, Copy, Debug)]
pub struct Phone {
    /// The lock screen is up.
    pub locked: bool,
    /// zalor has a passcode (the app lock).
    pub passcode: bool,
    /// "Show on the lock screen" is on.
    pub shown_on_lock_screen: bool,
}

/// Whether `surface` may name the caller and show their picture. A locked phone does so only
/// with "Show on the lock screen" on and no passcode. With a passcode the call screen never
/// does; the heads-up on an unlocked phone still does.
#[must_use]
pub fn named(surface: Surface, phone: Phone) -> bool {
    let on_locked = phone.shown_on_lock_screen && !phone.passcode;
    (!phone.locked || on_locked) && (surface == Surface::Notification || !phone.passcode)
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

/// What the system's hold asks of the call.
#[derive(Debug, PartialEq, Eq)]
pub enum Hold {
    /// Hold or resume it; where it cannot be held, the caller mutes it and says so.
    Call(bool),
    /// Take back the mute that stood in for a hold.
    Unmute,
    Nothing,
}

/// The system holds the call (a phone call came) or gives it back. `muted_for_hold` is whether
/// a mute stands in for the hold; a mute the user chose is left alone.
pub fn system_hold(on: bool, held: bool, muted: bool, muted_for_hold: &mut bool) -> Hold {
    if on {
        if held {
            Hold::Nothing
        } else {
            Hold::Call(true)
        }
    } else if std::mem::take(muted_for_hold) && muted {
        Hold::Unmute
    } else if held {
        Hold::Call(false)
    } else {
        Hold::Nothing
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
    fn a_locked_phone_names_the_caller_only_if_the_settings_let_it() {
        let phone = |locked, passcode, shown_on_lock_screen| Phone {
            locked,
            passcode,
            shown_on_lock_screen,
        };
        for surface in [Surface::Notification, Surface::Screen] {
            assert!(named(surface, phone(true, false, true)));
            assert!(!named(surface, phone(true, false, false)));
            assert!(!named(surface, phone(true, true, true)));
            // The setting is about the lock screen only.
            assert!(named(surface, phone(false, false, false)));
        }
        // With a passcode the screen names nobody even on an unlocked phone.
        assert!(!named(Surface::Screen, phone(false, true, true)));
        assert!(named(Surface::Notification, phone(false, true, true)));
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

    #[test]
    fn a_system_hold_takes_back_only_what_it_did() {
        let mut ours = false;
        assert_eq!(system_hold(true, false, false, &mut ours), Hold::Call(true));
        assert_eq!(system_hold(true, true, false, &mut ours), Hold::Nothing);
        assert_eq!(
            system_hold(false, true, false, &mut ours),
            Hold::Call(false)
        );
        // The user's own mute stays.
        assert_eq!(system_hold(false, false, true, &mut ours), Hold::Nothing);
        ours = true;
        assert_eq!(system_hold(false, false, true, &mut ours), Hold::Unmute);
        assert!(!ours);
    }
}
