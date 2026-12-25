//! The cards of Settings for [`crate::desktop_prefs`].

use egui::{RichText, Ui};

use crate::app_prefs::AppPrefs;
use crate::components::button::Button;
use crate::components::dropdown::Dropdown;
use crate::components::section::{self, card};
use crate::components::switch;
use crate::desktop_prefs::{DesktopInfo, ShortcutStatus, SoundChoice, UpdateStatus};
use crate::i18n::{t, tf};
use crate::theme;
use crate::tokens::text;

/// About what the sound dropdowns take.
const SOUND_WIDTH: f32 = 130.0;

fn note(ui: &mut Ui, line: &str) {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(line)
            .size(crate::theme::scaled(text::CAPTION))
            .color(p.text_secondary),
    );
}

/// "Sounds": one choice per kind of notification.
pub(crate) fn sounds(ui: &mut Ui, prefs: &mut AppPrefs) {
    let on = prefs.notify.enabled && prefs.notify.sound;
    let sounds = &mut prefs.desktop.sounds;
    card(ui, t("desktop.sounds"), |ui| {
        ui.add_enabled_ui(on, |ui| {
            for (id, label, value) in [
                (
                    "zalor-sound-direct",
                    t("desktop.sound_direct"),
                    &mut sounds.direct,
                ),
                (
                    "zalor-sound-groups",
                    t("desktop.sound_groups"),
                    &mut sounds.groups,
                ),
                (
                    "zalor-sound-mentions",
                    t("desktop.sound_mentions"),
                    &mut sounds.mentions,
                ),
                (
                    "zalor-sound-reactions",
                    t("desktop.sound_reactions"),
                    &mut sounds.reactions,
                ),
                (
                    "zalor-sound-reminders",
                    t("desktop.sound_reminders"),
                    &mut sounds.reminders,
                ),
            ] {
                section::setting(ui, label, None, SOUND_WIDTH, |ui| {
                    let options = SoundChoice::ALL.map(|c| (c, t(c.label_key())));
                    Dropdown::new(id, label)
                        .width(SOUND_WIDTH)
                        .show(ui, &options, value);
                });
            }
        });
    });
}

/// "Global shortcuts", where the desktop can have them.
pub(crate) fn shortcuts(ui: &mut Ui, prefs: &mut AppPrefs, info: &DesktopInfo) {
    let Some(status) = &info.shortcuts else {
        return;
    };
    card(ui, t("desktop.shortcuts"), |ui| {
        switch::setting(
            ui,
            &mut prefs.desktop.global_shortcuts,
            t("desktop.shortcuts_on"),
            Some(t("desktop.shortcuts_hint")),
            true,
        );
        if !prefs.desktop.global_shortcuts {
            return;
        }
        match status {
            ShortcutStatus::Off => {}
            ShortcutStatus::Starting => note(ui, t("desktop.shortcuts_starting")),
            ShortcutStatus::On(lines) => {
                for line in lines {
                    note(ui, line);
                }
            }
            ShortcutStatus::Unavailable => note(ui, t("desktop.shortcuts_unavailable")),
        }
    });
}

/// "New versions" on the About page. Returns whether "Check for updates" was pressed.
pub(crate) fn updates(ui: &mut Ui, prefs: &mut AppPrefs, info: &DesktopInfo) -> bool {
    let Some(status) = &info.update else {
        return false;
    };
    let mut check = false;
    card(ui, t("desktop.updates"), |ui| {
        let checking = *status == UpdateStatus::Checking;
        if Button::secondary(t("desktop.check_updates"))
            .enabled(!checking)
            .show(ui)
            .clicked()
        {
            check = true;
        }
        match status {
            UpdateStatus::Idle => {}
            UpdateStatus::Checking => note(ui, t("desktop.update_checking")),
            UpdateStatus::UpToDate => note(ui, t("desktop.up_to_date")),
            UpdateStatus::Failed => note(ui, t("desktop.update_failed")),
            UpdateStatus::Newer { version, url } => {
                ui.label(tf("desktop.update_newer", &[("v", version)]));
                if Button::primary(t("desktop.open_release"))
                    .show(ui)
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
        }
        switch::setting(
            ui,
            &mut prefs.desktop.check_updates,
            t("desktop.check_auto"),
            Some(t("desktop.check_auto_hint")),
            true,
        );
    });
    check
}
