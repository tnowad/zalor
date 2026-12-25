//! Settings > Shortcuts: the keys the user may change ([`crate::keymap`]). A key already in use
//! is refused and its owner named.

use egui::{Event, Key, Ui};

use crate::app_prefs::AppPrefs;
use crate::components::button::Button;
use crate::components::section::{self, card};
use crate::i18n::{t, tf};
use crate::keymap::{self, KeyChord};
use crate::shortcuts::{self, Action};
use crate::theme;

/// The actions listed, in order.
const CHANGEABLE: &[Action] = &[
    Action::CommandPalette,
    Action::FocusSearch,
    Action::CatchUp,
    Action::NewGroup,
    Action::NextConversation,
    Action::PreviousConversation,
    Action::OpenWindow,
    Action::ToggleSidebar,
    Action::OpenSettings,
    Action::ShowShortcuts,
    Action::LockApp,
];

/// Why the last key pressed was not taken.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Refused {
    Bare,
    Editing,
    Taken(Action),
}

#[derive(Default)]
pub struct KeysState {
    /// The action whose new key is waited for.
    waiting: Option<Action>,
    refused: Option<(Action, Refused)>,
}

/// The key pressed this frame while a new one is waited for. The press is consumed, so it does
/// nothing else.
fn pressed(ui: &Ui) -> Option<(Key, egui::Modifiers)> {
    ui.input_mut(|i| {
        let found = i.events.iter().find_map(|e| match e {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => Some((*key, *modifiers)),
            _ => None,
        });
        i.events.retain(|e| !matches!(e, Event::Key { .. }));
        found
    })
}

impl KeysState {
    fn take(&mut self, ui: &Ui, prefs: &mut AppPrefs) {
        let Some(action) = self.waiting else {
            return;
        };
        let Some((key, modifiers)) = pressed(ui) else {
            return;
        };
        if key == Key::Escape && modifiers.is_none() {
            self.waiting = None;
            self.refused = None;
            return;
        }
        let mac = ui.ctx().os().is_mac();
        let chord = KeyChord::pressed(key, modifiers, mac);
        let refused = if chord.edits_text(mac) {
            Some(Refused::Editing)
        } else if chord.usable() {
            keymap::taken_by(
                action,
                &chord,
                &prefs.access.keys,
                mac,
                &prefs.screenshot_keys,
            )
            .map(Refused::Taken)
        } else {
            Some(Refused::Bare)
        };
        self.refused = refused.map(|why| (action, why));
        if self.refused.is_none()
            && let Some(id) = keymap::id(action)
        {
            prefs.access.keys.0.insert(id.to_owned(), chord);
            keymap::set(ui.ctx(), &prefs.access.keys);
            self.waiting = None;
        }
    }

    /// The card. While it waits for a key the global shortcuts are off ([`shortcuts::hold`]).
    pub fn show(&mut self, ui: &mut Ui, prefs: &mut AppPrefs) {
        self.take(ui, prefs);
        if self.waiting.is_some() {
            shortcuts::hold(ui.ctx());
        }
        card(ui, t("settings.change_shortcuts"), |ui| {
            for &action in CHANGEABLE {
                let Some(id) = keymap::id(action) else {
                    continue;
                };
                let waiting = self.waiting == Some(action);
                let keys = shortcuts::keys_text(ui.ctx(), action);
                let hint = if waiting {
                    t("settings.shortcut_press")
                } else {
                    &keys
                };
                let label = shortcuts::label(action);
                section::setting(ui, label, Some(hint), 200.0, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let change = if waiting {
                            t("common.cancel")
                        } else {
                            t("settings.shortcut_change")
                        };
                        let response = Button::secondary(change).show(ui);
                        // Said by name: every row's button reads the same.
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                format!("{change}: {label}"),
                            )
                        });
                        if response.clicked() {
                            self.waiting = (!waiting).then_some(action);
                            self.refused = None;
                        }
                        if prefs.access.keys.0.contains_key(id)
                            && Button::text(t("settings.shortcut_default"))
                                .show(ui)
                                .clicked()
                        {
                            // Not while another action has taken the default key.
                            let mut keys = prefs.access.keys.clone();
                            keys.0.remove(id);
                            let mac = ui.ctx().os().is_mac();
                            if let Some(other) = keymap::clash(action, &keys, mac) {
                                self.refused = Some((action, Refused::Taken(other)));
                            } else {
                                prefs.access.keys = keys;
                                self.refused = None;
                            }
                        }
                    });
                });
                if let Some((_, refused)) = self.refused.filter(|(a, _)| *a == action) {
                    let why = match refused {
                        Refused::Bare => t("settings.shortcut_bare").to_owned(),
                        Refused::Editing => t("settings.shortcut_editing").to_owned(),
                        Refused::Taken(other) => tf(
                            "settings.shortcut_conflict",
                            &[("action", shortcuts::label(other))],
                        ),
                    };
                    let said = ui.colored_label(theme::palette(ui).error, why);
                    said.scroll_to_me(None);
                }
            }
            if !prefs.access.keys.0.is_empty()
                && Button::secondary(t("settings.shortcut_reset_all"))
                    .show(ui)
                    .clicked()
            {
                prefs.access.keys.0.clear();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, state: &mut KeysState, prefs: &mut AppPrefs, keys: &[Key]) {
        let events = keys
            .iter()
            .map(|&key| Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                // What the window system reports with the command key held.
                modifiers: egui::Modifiers {
                    ctrl: !ctx.os().is_mac(),
                    mac_cmd: ctx.os().is_mac(),
                    command: true,
                    ..egui::Modifiers::NONE
                },
            })
            .collect();
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| state.show(ui, prefs))
            .textures_delta
            .clear();
    }

    #[test]
    fn a_free_key_is_taken_and_one_in_use_is_refused_with_its_owner() {
        for os in [
            egui::os::OperatingSystem::Nix,
            egui::os::OperatingSystem::Mac,
        ] {
            a_free_key_on(os);
        }
    }

    fn a_free_key_on(os: egui::os::OperatingSystem) {
        let ctx = egui::Context::default();
        ctx.set_os(os);
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut prefs = AppPrefs::default();
        let mut state = KeysState {
            waiting: Some(Action::NewGroup),
            refused: None,
        };
        frame(&ctx, &mut state, &mut prefs, &[Key::F]);
        assert_eq!(
            state.refused,
            Some((Action::NewGroup, Refused::Taken(Action::FocusSearch)))
        );
        assert!(prefs.access.keys.0.is_empty());
        frame(&ctx, &mut state, &mut prefs, &[Key::J]);
        assert_eq!(state.waiting, None);
        assert_eq!(prefs.access.keys.0["new_group"].key, "J");
        let text = shortcuts::keys_text(&ctx, Action::NewGroup);
        let written: &[&str] = if os.is_mac() {
            &["⌘J", "Cmd+J"]
        } else {
            &["Ctrl+J"]
        };
        assert!(written.contains(&text.as_str()), "{os:?}: {text}");
    }

    #[test]
    fn a_default_key_given_away_is_not_taken_back_on_top() {
        let mut keys = keymap::Keys::default();
        let of = |key: Key| KeyChord::pressed(key, egui::Modifiers::COMMAND, false);
        keys.0.insert("search".into(), of(Key::J));
        keys.0.insert("new_group".into(), of(Key::F));
        keys.0.remove("search");
        assert_eq!(
            keymap::clash(Action::FocusSearch, &keys, false),
            Some(Action::NewGroup)
        );
        keys.0.remove("new_group");
        assert_eq!(keymap::clash(Action::FocusSearch, &keys, false), None);
    }
}
