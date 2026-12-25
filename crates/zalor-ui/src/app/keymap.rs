//! The user's own keys over the defaults of [`crate::shortcuts::BINDINGS`], and the defaults
//! that differ on macOS.

use std::collections::BTreeMap;

use egui::{Context, Id, Key, KeyboardShortcut, Modifiers};
use serde::{Deserialize, Serialize};

use crate::shortcuts::{Action, BINDINGS, Binding, Scope};

/// Modifiers and one key, as stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "the four modifier keys")]
pub struct KeyChord {
    /// Ctrl, or Command on macOS.
    pub command: bool,
    /// The Control key of macOS (elsewhere the same key as `command`, and left false).
    #[serde(default)]
    pub mac_ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// [`Key::name`].
    pub key: String,
}

impl KeyChord {
    /// The chord of a key press.
    pub fn pressed(key: Key, modifiers: Modifiers, mac: bool) -> Self {
        Self {
            command: modifiers.command || modifiers.mac_cmd || !mac && modifiers.ctrl,
            mac_ctrl: mac && modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            key: key.name().to_owned(),
        }
    }

    pub fn shortcut(&self) -> Option<KeyboardShortcut> {
        let mut modifiers = Modifiers::NONE;
        for (on, m) in [
            (self.command, Modifiers::COMMAND),
            (self.mac_ctrl, Modifiers::CTRL),
            (self.alt, Modifiers::ALT),
            (self.shift, Modifiers::SHIFT),
        ] {
            if on {
                modifiers = modifiers.plus(m);
            }
        }
        Some(KeyboardShortcut::new(modifiers, Key::from_name(&self.key)?))
    }

    /// Whether the message box and every other text field use the chord: moving, selecting,
    /// deleting, undo and the clipboard, or (`mac`) a letter typed with Option. Ctrl+Space
    /// switches input methods.
    pub fn edits_text(&self, mac: bool) -> bool {
        use Key::{A, ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Backspace, C, Delete, End};
        use Key::{Enter, H, Home, Space, U, V, W, X, Y, Z};
        let Some(key) = Key::from_name(&self.key) else {
            return false;
        };
        let moves = matches!(
            key,
            ArrowLeft | ArrowRight | ArrowUp | ArrowDown | Home | End | Backspace | Delete
        );
        let function = (Key::F1 as u32..=Key::F20 as u32).contains(&(key as u32));
        if self.command || self.mac_ctrl {
            !self.alt && (moves || matches!(key, A | C | H | U | V | W | X | Y | Z | Enter | Space))
        } else {
            self.alt && (moves || mac && !function)
        }
    }

    /// Whether the chord can be a shortcut: a bare or shifted key is typing or moving about,
    /// but for the function keys.
    pub fn usable(&self) -> bool {
        self.command
            || self.mac_ctrl
            || self.alt
            || Key::from_name(&self.key)
                .is_some_and(|k| (Key::F1 as u32..=Key::F20 as u32).contains(&(k as u32)))
    }
}

/// The keys the user chose, by [`id`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Keys(pub BTreeMap<String, KeyChord>);

/// The stored name of an action whose key can be changed (`None`: its key is fixed).
pub fn id(action: Action) -> Option<&'static str> {
    Some(match action {
        Action::CommandPalette => "palette",
        Action::FocusSearch => "search",
        Action::CatchUp => "catch_up",
        Action::NewGroup => "new_group",
        Action::NextConversation => "next_chat",
        Action::PreviousConversation => "previous_chat",
        Action::OpenWindow => "open_window",
        Action::ToggleSidebar => "sidebar",
        Action::OpenSettings => "settings",
        Action::ShowShortcuts => "help",
        Action::LockApp => "lock",
        _ => return None,
    })
}

/// The defaults of this platform. On macOS Command+Tab switches applications, so the chats are
/// stepped through with Control+Tab (as in browsers) or Command+Option+arrows.
fn defaults(mac: bool) -> Vec<Binding> {
    let mut out = BINDINGS.to_vec();
    if mac {
        for b in &mut out {
            let m = &mut b.shortcut.modifiers;
            match (b.action, b.shortcut.logical_key) {
                (Action::NextConversation | Action::PreviousConversation, Key::Tab) => {
                    let shift = m.shift;
                    *m = Modifiers::CTRL;
                    m.shift = shift;
                }
                (Action::NextConversation, Key::PageDown) => {
                    b.shortcut =
                        KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::ALT, Key::ArrowDown);
                }
                (Action::PreviousConversation, Key::PageUp) => {
                    b.shortcut =
                        KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::ALT, Key::ArrowUp);
                }
                _ => {}
            }
        }
    }
    out
}

/// The bindings in force: an action with a chosen key has that one alone.
pub fn bindings(mac: bool, keys: &Keys) -> Vec<Binding> {
    let mut out: Vec<Binding> = Vec::with_capacity(BINDINGS.len());
    for b in defaults(mac) {
        let chosen = id(b.action)
            .and_then(|id| keys.0.get(id))
            // A settings file is not trusted to hold only what the card accepts.
            .filter(|c| c.usable() && !c.edits_text(mac))
            .and_then(KeyChord::shortcut);
        match chosen {
            Some(shortcut) if !out.iter().any(|o| o.action == b.action) => {
                out.push(Binding { shortcut, ..b });
            }
            Some(_) => {}
            None => out.push(b),
        }
    }
    out
}

/// The action that already answers to `chord`, where `action` would: it cannot have it too.
/// `screenshots` are the two chords changed on their own card.
pub fn taken_by(
    action: Action,
    chord: &KeyChord,
    keys: &Keys,
    mac: bool,
    screenshots: &crate::screenshot_keys::ShotKeys,
) -> Option<Action> {
    let shortcut = chord.shortcut()?;
    if shortcut == screenshots.capture.shortcut() {
        return Some(Action::Screenshot);
    }
    if shortcut == screenshots.hidden.shortcut() {
        return Some(Action::ScreenshotHidden);
    }
    bindings(mac, keys)
        .into_iter()
        .find(|b| {
            b.action != action
                && !matches!(b.action, Action::Screenshot | Action::ScreenshotHidden)
                && matches!(b.scope, Scope::Global | Scope::Composer)
                && b.shortcut == shortcut
        })
        .map(|b| b.action)
}

/// The action that has one of `action`'s keys under `keys`, which would then do two things.
pub fn clash(action: Action, keys: &Keys, mac: bool) -> Option<Action> {
    let all = bindings(mac, keys);
    all.iter()
        .filter(|b| b.action == action)
        .find_map(|mine| {
            all.iter().find(|o| {
                o.action != action
                    && matches!(o.scope, Scope::Global | Scope::Composer)
                    && o.shortcut == mine.shortcut
            })
        })
        .map(|o| o.action)
}

fn slot() -> Id {
    Id::unique("zalor-keys")
}

/// The keys in force, handed in by the app each frame.
pub fn set(ctx: &Context, keys: &Keys) {
    if *current(ctx) != *keys {
        ctx.data_mut(|d| d.insert_temp(slot(), std::sync::Arc::new(keys.clone())));
    }
}

pub fn current(ctx: &Context) -> std::sync::Arc<Keys> {
    ctx.data(|d| d.get_temp(slot())).unwrap_or_default()
}

/// [`bindings`] for `ctx`'s platform and keys.
pub fn live(ctx: &Context) -> Vec<Binding> {
    bindings(ctx.os().is_mac(), &current(ctx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(key: Key) -> KeyChord {
        KeyChord {
            command: true,
            mac_ctrl: false,
            alt: false,
            shift: false,
            key: key.name().to_owned(),
        }
    }

    fn clashes(all: &[Binding]) -> Vec<(Action, Action)> {
        let mut found = Vec::new();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                if a.shortcut == b.shortcut && a.action != b.action && a.scope == b.scope {
                    found.push((a.action, b.action));
                }
            }
        }
        found
    }

    #[test]
    fn the_defaults_of_both_platforms_do_not_clash_and_mac_leaves_command_tab_alone() {
        for mac in [false, true] {
            assert_eq!(clashes(&bindings(mac, &Keys::default())), []);
        }
        let command_tab = KeyboardShortcut::new(Modifiers::COMMAND, Key::Tab);
        assert!(
            bindings(true, &Keys::default())
                .iter()
                .all(|b| b.shortcut != command_tab)
        );
    }

    #[test]
    fn a_chosen_key_replaces_every_default_of_its_action() {
        let mut keys = Keys::default();
        keys.0.insert("next_chat".into(), chord(Key::J));
        let next: Vec<_> = bindings(false, &keys)
            .into_iter()
            .filter(|b| b.action == Action::NextConversation)
            .map(|b| b.shortcut)
            .collect();
        assert_eq!(next, [KeyboardShortcut::new(Modifiers::COMMAND, Key::J)]);
    }

    #[test]
    fn a_key_in_use_names_its_owner() {
        let shots = crate::screenshot_keys::ShotKeys::default();
        let taken = |key| {
            taken_by(
                Action::NewGroup,
                &chord(key),
                &Keys::default(),
                false,
                &shots,
            )
        };
        assert_eq!(taken(Key::F), Some(Action::FocusSearch));
        assert_eq!(taken(Key::B), Some(Action::Bold), "the message box's keys");
        assert_eq!(taken(Key::N), None, "its own");
        assert_eq!(taken(Key::J), None);
        let mut bare = chord(Key::J);
        bare.command = false;
        assert!(!bare.usable());
        bare.key = Key::F5.name().to_owned();
        assert!(bare.usable());
    }

    #[test]
    fn keys_that_edit_text_are_never_shortcuts() {
        for key in [Key::A, Key::Z, Key::ArrowLeft, Key::Backspace, Key::Space] {
            assert!(chord(key).edits_text(false), "{key:?}");
        }
        assert!(!chord(Key::J).edits_text(false));
        assert!(!chord(Key::Tab).edits_text(false));
        let mut option = chord(Key::E);
        (option.command, option.alt) = (false, true);
        assert!(option.edits_text(true) && !option.edits_text(false));
        // From a settings file: a bare letter would fire while typing.
        let mut keys = Keys::default();
        let mut bare = chord(Key::J);
        bare.command = false;
        keys.0.insert("new_group".into(), bare);
        keys.0.insert("search".into(), chord(Key::A));
        let shortcuts = |keys: &Keys| {
            bindings(false, keys)
                .iter()
                .map(|b| b.shortcut)
                .collect::<Vec<_>>()
        };
        assert_eq!(shortcuts(&keys), shortcuts(&Keys::default()));
    }
}
