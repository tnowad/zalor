//! The two screenshot shortcuts, which can be changed as in Zalo PC's "Screenshot shortcut"
//! (modifiers and one key each; a chord already in use is refused, `STR_SHORTCUT_OTHER_KEY`).
//! Every other shortcut is fixed, as there.

use egui::{Context, Id, Key, KeyboardShortcut, Modifiers};
use serde::{Deserialize, Serialize};

use crate::shortcuts::{Action, Scope};

/// Modifiers and one letter or digit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chord {
    /// Ctrl (Command on macOS).
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// `A` to `Z` or `0` to `9`.
    pub key: char,
}

impl Chord {
    pub fn shortcut(self) -> KeyboardShortcut {
        let mut modifiers = Modifiers::NONE;
        for (on, m) in [
            (self.ctrl, Modifiers::COMMAND),
            (self.alt, Modifiers::ALT),
            (self.shift, Modifiers::SHIFT),
        ] {
            if on {
                modifiers = modifiers.plus(m);
            }
        }
        let key = Key::from_name(&self.key.to_string()).unwrap_or(Key::S);
        KeyboardShortcut::new(modifiers, key)
    }
}

/// Both chords. Zalo PC: Ctrl+Alt+S captures with Zalo shown, Ctrl+Alt+A with it hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShotKeys {
    pub capture: Chord,
    pub hidden: Chord,
}

impl Default for ShotKeys {
    fn default() -> Self {
        let chord = |key| Chord {
            ctrl: true,
            alt: true,
            shift: false,
            key,
        };
        Self {
            capture: chord('S'),
            hidden: chord('A'),
        }
    }
}

/// Whether `chord` can be used: it needs Ctrl or Alt (a bare or shifted letter is typing), and
/// must be free of every other shortcut and of `other`, the second screenshot chord.
pub fn usable(chord: Chord, other: Chord) -> bool {
    usable_with(chord, other, &crate::keymap::Keys::default())
}

/// [`usable`] with the keys the user chose.
pub fn usable_with(chord: Chord, other: Chord, keys: &crate::keymap::Keys) -> bool {
    let shortcut = chord.shortcut();
    (chord.ctrl || chord.alt)
        && chord != other
        && !crate::keymap::bindings(false, keys).iter().any(|b| {
            !matches!(b.action, Action::Screenshot | Action::ScreenshotHidden)
                && matches!(b.scope, Scope::Global | Scope::Composer)
                && b.shortcut == shortcut
        })
}

fn id() -> Id {
    Id::unique("zalor-screenshot-keys")
}

/// The chords in force, handed in by the app each frame.
pub fn set(ctx: &Context, keys: ShotKeys) {
    ctx.data_mut(|d| d.insert_temp(id(), keys));
}

pub fn current(ctx: &Context) -> ShotKeys {
    ctx.data(|d| d.get_temp(id())).unwrap_or_default()
}

/// Consumes a screenshot chord pressed this frame: `(capture, capture with the window hidden)`.
pub fn poll(ctx: &Context) -> (bool, bool) {
    let keys = current(ctx);
    let (capture, hidden) = (keys.capture.shortcut(), keys.hidden.shortcut());
    ctx.input_mut(|i| {
        // egui lets a press with extra Shift or Alt match: the chord with more modifiers first.
        let count = |s: KeyboardShortcut| u8::from(s.modifiers.alt) + u8::from(s.modifiers.shift);
        if count(hidden) > count(capture) {
            let h = i.consume_shortcut(&hidden);
            (i.consume_shortcut(&capture), h)
        } else {
            let c = i.consume_shortcut(&capture);
            (c, i.consume_shortcut(&hidden))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::BINDINGS;

    #[test]
    fn the_defaults_are_the_listed_bindings_and_clashes_are_refused() {
        let keys = ShotKeys::default();
        for (action, chord) in [
            (Action::Screenshot, keys.capture),
            (Action::ScreenshotHidden, keys.hidden),
        ] {
            let listed = BINDINGS.iter().find(|b| b.action == action).unwrap();
            assert_eq!(listed.shortcut, chord.shortcut());
        }
        assert!(usable(keys.capture, keys.hidden));
        assert!(!usable(keys.capture, keys.capture), "the other chord");
        let ctrl_f = Chord {
            ctrl: true,
            alt: false,
            shift: false,
            key: 'F',
        };
        assert!(!usable(ctrl_f, keys.hidden), "search");
        let shift_q = Chord {
            ctrl: false,
            alt: false,
            shift: true,
            key: 'Q',
        };
        assert!(!usable(shift_q, keys.hidden), "typing");
    }
}
