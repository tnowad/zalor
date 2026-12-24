//! The pages of the Settings dialog besides Account and About: general (language, appearance,
//! start-up), notifications, keyboard shortcuts, and sync and backup.
//!
//! Sections follow the official Settings: "General settings" (language, theme, startup),
//! "Notification settings" (turn on, sound, preview, incoming calls), "Hotkeys" and "Export & sync".
//! Every control edits an [`AppPrefs`] copy in place; the window reports the change to the app
//! and applies it (theme, language) on its next pass.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use chrono::{Local, TimeZone};
use egui::{Id, RichText, Ui};
use zalor_model::{ConvId, PrivacyKey, State};

use crate::app_prefs::{
    AppPrefs, LoginStorage, NotifyPrefs, SheetPaste, ThemeChoice, format_minute, parse_minute,
};
use crate::backup_ui::{BackupOutcome, BackupRequest, BackupStatus, Password};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::claim;
use crate::components::dropdown::Dropdown;
use crate::components::list_row::ListRow;
use crate::components::section::{self, card};
use crate::components::switch;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{loading, radio};
use crate::dialogs::{DialogAction, zoom_row};
use crate::i18n::{Lang, t, tf};
use crate::screenshot_keys::{self, ShotKeys};
use crate::shortcuts::{self, Action, BINDINGS, Scope};
use crate::theme;
use crate::tokens::{space, text};

/// What the pages remember between frames.
#[derive(Default)]
pub(crate) struct SettingsState {
    /// A Zalo PC backup the user picked.
    import_path: Option<PathBuf>,
    /// The key typed for it. Cleared as soon as the import starts.
    key: String,
    /// An archive the user picked to restore, until confirmed.
    restore_path: Option<PathBuf>,
    /// "Add to this account" was pressed and is being asked about.
    claiming: bool,
    /// The password for the next export, typed twice; empty for none.
    export_password: String,
    export_again: String,
    /// The password typed for the archive being restored.
    restore_password: String,
    /// A file dialog that is open.
    pending: Option<(Pick, Receiver<Option<PathBuf>>)>,
    /// The do-not-disturb fields as typed.
    dnd_start: Option<String>,
    dnd_end: Option<String>,
    /// The last screenshot chord picked was in use.
    shortcut_taken: bool,
    /// The Privacy page: whether the block list is open.
    pub(crate) privacy: crate::privacy_ui::PrivacyView,
    /// The Privacy page's "Account security" card.
    pub(crate) security: crate::account_security_ui::SecurityView,
    /// The Calls page: the device lists.
    pub(crate) calls: crate::call_devices_ui::PageState,
    /// The Data & storage page: the clean-up list and the question being asked.
    pub(crate) storage: crate::storage_ui::PageState,
    /// The Data & storage page's card for the data that names no owner.
    pub(crate) ownerless: crate::ownerless::Card,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    ZaloBackup,
    ExportTo,
    RestoreFrom,
}

/// The extension of zalor's own archives.
#[cfg(not(target_arch = "wasm32"))]
pub const ARCHIVE_EXTENSION: &str = "zalorbak";

impl SettingsState {
    /// Opens a native file dialog on its own thread; the answer arrives in [`Self::poll`].
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn pick(&mut self, ctx: &egui::Context, what: Pick) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-backup-dialog".into())
            .spawn(move || {
                let dialog = rfd::FileDialog::new();
                let path = match what {
                    Pick::ZaloBackup => dialog.set_title(t("backup.pick_zalo")).pick_file(),
                    Pick::RestoreFrom => dialog
                        .set_title(t("backup.pick_restore"))
                        .add_filter(t("backup.archive_filter"), &[ARCHIVE_EXTENSION])
                        .pick_file(),
                    Pick::ExportTo => dialog
                        .set_title(t("backup.pick_export"))
                        .set_file_name(format!(
                            "zalor-{}.{ARCHIVE_EXTENSION}",
                            Local::now().format("%Y%m%d")
                        ))
                        .add_filter(t("backup.archive_filter"), &[ARCHIVE_EXTENSION])
                        .save_file(),
                };
                let _ = tx.send(path);
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => self.pending = Some((what, rx)),
            Err(e) => log::warn!("cannot open the file dialog: {e}"),
        }
    }

    /// No native file dialog on the web: nothing to open.
    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    #[expect(
        clippy::unused_self,
        reason = "matches the native signature; no dialog on the web or Android"
    )]
    fn pick(&mut self, _ctx: &egui::Context, _what: Pick) {}

    /// Takes a finished file dialog's answer. Returns a request when the pick completes a job.
    fn poll(&mut self) -> Option<BackupRequest> {
        let (what, rx) = self.pending.as_ref()?;
        let what = *what;
        let answer = match rx.try_recv() {
            Ok(path) => path,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        self.pending = None;
        let path = answer?;
        match what {
            Pick::ZaloBackup => {
                self.import_path = Some(path);
                None
            }
            Pick::RestoreFrom => {
                self.restore_path = Some(path);
                None
            }
            Pick::ExportTo => {
                self.export_again.clear();
                Some(BackupRequest::Export {
                    path,
                    password: Password(std::mem::take(&mut self.export_password)),
                })
            }
        }
    }
}

// ---- helpers ---------------------------------------------------------------------------------

fn note(ui: &mut Ui, note: &str) {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(note)
            .size(text::CAPTION)
            .color(p.text_secondary),
    );
}

/// About what the language dropdown takes.
const LANGUAGE_WIDTH: f32 = 160.0;

// ---- general ---------------------------------------------------------------------------------

/// What pasting copied spreadsheet cells does.
fn sheet_paste_card(ui: &mut Ui, prefs: &mut AppPrefs) {
    card(ui, t("settings.sheet_paste"), |ui| {
        let options = [
            (SheetPaste::Ask, t("settings.sheet_paste_ask")),
            (SheetPaste::Photo, t("composer.sheet_photo")),
            (SheetPaste::Text, t("composer.sheet_text")),
        ];
        radio::show(ui, "sheet-paste", &options, &mut prefs.sheet_paste);
    });
}

/// The sticker suggestions switch.
fn sticker_card(ui: &mut Ui, prefs: &mut AppPrefs) {
    card(ui, t("settings.stickers"), |ui| {
        switch::setting(
            ui,
            &mut prefs.sticker_suggest,
            t("settings.sticker_suggest"),
            Some(t("settings.sticker_suggest_hint")),
            true,
        );
    });
}

/// The line under the login's storage: where it is, in the words of the device.
fn login_status(storage: LoginStorage, phone: bool) -> &'static str {
    t(match storage {
        LoginStorage::None => "settings.keyring_status_none",
        LoginStorage::Keyring if phone => "settings.phone_status_protected",
        LoginStorage::Keyring => "settings.keyring_status_keyring",
        LoginStorage::File | LoginStorage::FileKeyringUnavailable if phone => {
            "settings.phone_status_unprotected"
        }
        LoginStorage::File => "settings.keyring_status_file",
        LoginStorage::FileKeyringUnavailable => "settings.keyring_status_unavailable",
    })
}

pub(crate) fn general(
    ui: &mut Ui,
    prefs: &mut AppPrefs,
    state: &State,
    actions: &mut Vec<DialogAction>,
) {
    // Asked for at sign-in; again while the page is open if that failed.
    if !state.privacy().loaded() {
        actions.push(DialogAction::PrivacyLoad);
    }
    card(ui, t("settings.language"), |ui| {
        let label = t("settings.language_label");
        section::setting(ui, label, None, LANGUAGE_WIDTH, |ui| {
            let mut options = vec![(None, t("settings.language_system"))];
            options.extend(Lang::ALL.into_iter().map(|l| (Some(l), l.native_name())));
            Dropdown::new("zalor-language", label)
                .width(LANGUAGE_WIDTH)
                .show(ui, &options, &mut prefs.language);
        });
        note(ui, t("settings.language_note"));
    });
    card(ui, t("settings.appearance"), |ui| {
        zoom_row(ui);
        ui.label(t("settings.theme"));
        let options = ThemeChoice::ALL.map(|c| (c, t(c.label_key())));
        radio::show(ui, "theme", &options, &mut prefs.theme);
        note(ui, t("settings.theme_note"));
    });
    card(ui, t("settings.calls_media"), |ui| {
        switch::setting(
            ui,
            &mut prefs.pause_media_in_calls,
            t("settings.pause_media_calls"),
            Some(t("settings.pause_media_calls_hint")),
            true,
        );
    });
    sticker_card(ui, prefs);
    card(ui, t("settings.startup"), |ui| {
        switch::setting(
            ui,
            &mut prefs.autostart,
            t("settings.autostart"),
            Some(t("settings.autostart_hint")),
            true,
        );
        let autostart = prefs.autostart;
        switch::setting(
            ui,
            &mut prefs.start_minimized,
            t("settings.start_minimized"),
            None,
            autostart,
        );
        switch::setting(
            ui,
            &mut prefs.close_to_tray,
            t("settings.close_to_tray"),
            Some(t("settings.close_to_tray_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.status_on_taskbar,
            t("settings.status_on_taskbar"),
            None,
            true,
        );
    });
    card(ui, t("settings.security"), |ui| {
        // A phone always seals the login: there is no keyring to choose or to name.
        let phone = cfg!(target_os = "android");
        if !phone {
            switch::setting(
                ui,
                &mut prefs.keyring,
                t("settings.keyring"),
                Some(t("settings.keyring_hint")),
                true,
            );
        }
        note(ui, login_status(prefs.login_storage, phone));
        zalo_lock_row(ui, prefs, state);
        lock_with_screen_row(ui, prefs);
    });
    messages_card(ui, prefs, state, actions);
    // Only Linux has a desktop search to join (KRunner, GNOME Shell).
    if cfg!(target_os = "linux") {
        card(ui, t("settings.desktop"), |ui| {
            switch::setting(
                ui,
                &mut prefs.desktop_search,
                t("settings.desktop_search"),
                Some(t("settings.desktop_search_hint")),
                true,
            );
        });
    }
    sheet_paste_card(ui, prefs);
}

#[expect(clippy::too_many_lines, reason = "one card: a flat list of switches")]
fn messages_card(
    ui: &mut Ui,
    prefs: &mut AppPrefs,
    state: &State,
    actions: &mut Vec<DialogAction>,
) {
    card(ui, t("settings.messages"), |ui| {
        switch::setting(
            ui,
            &mut prefs.show_typing,
            t("settings.show_typing"),
            Some(t("settings.show_typing_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.react_button,
            t("settings.react_button"),
            None,
            true,
        );
        switch::setting(
            ui,
            &mut prefs.double_click_reply,
            t("settings.double_click_reply"),
            None,
            true,
        );
        switch::setting(
            ui,
            &mut prefs.suggest_mentions,
            t("settings.suggest_mentions"),
            Some(t("settings.suggest_mentions_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.enter_sends,
            t("settings.enter_sends"),
            Some(t("settings.enter_sends_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.play_voices_in_sequence,
            t("settings.voice_sequence"),
            None,
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.auto_voice_text,
            t("settings.auto_voice_text"),
            Some(t("settings.auto_voice_text_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.open_at_last_seen,
            t("settings.open_at_last_seen"),
            Some(t("settings.open_at_last_seen_hint")),
            true,
        );
        #[cfg(not(target_arch = "wasm32"))]
        switch::setting(
            ui,
            &mut prefs.chat.detect_qr,
            t("settings.detect_qr"),
            None,
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.undo_delete,
            t("settings.undo_delete"),
            Some(t("settings.undo_delete_hint")),
            true,
        );
        ui.label(t("settings.text_size"));
        let sizes: Vec<_> = (0u8..)
            .zip(crate::chat_prefs::TEXT_SIZES)
            .map(|(size, (key, _))| (size, t(key)))
            .collect();
        radio::show(ui, "text-size", &sizes, &mut prefs.chat.text_size);
        // Like the PC, not offered in the dark theme, which has no picture behind messages.
        let light = !ui.visuals().dark_mode;
        switch::setting(
            ui,
            &mut prefs.avatar_background,
            t("settings.avatar_background"),
            Some(t("settings.avatar_background_hint")),
            light,
        );
        // Stored on the account, not on this computer (`archived_chat_status`).
        let mut on = state.privacy().separate_tabs();
        if switch::setting(
            ui,
            &mut on,
            t("settings.separate_tabs"),
            Some(t("settings.separate_tabs_hint")),
            state.privacy().loaded(),
        )
        .changed()
        {
            actions.push(DialogAction::PrivacySet(
                PrivacyKey::ArchivedChatStatus,
                on.into(),
            ));
        }
    });
}

/// "Lock zalor with the screen": only Linux follows the desktop's lock (logind, the screen saver
/// service).
fn lock_with_screen_row(ui: &mut Ui, prefs: &mut AppPrefs) {
    if cfg!(target_os = "linux") {
        switch::setting(
            ui,
            &mut prefs.lock_with_screen,
            t("applock.with_screen"),
            Some(t("applock.with_screen_hint")),
            true,
        );
    }
}

/// "Zalo Lock" (`SET_SETTINGS_LOCK_ZALO`, `SET_SETTINGS_LOCK_CONTENT`): a row showing whether the
/// passcode is on; a click opens the dialog to set it, or to remove it while it is on.
fn zalo_lock_row(ui: &mut Ui, prefs: &AppPrefs, state: &State) {
    let Some(account) = state.account() else {
        return;
    };
    let on = prefs.app_lock.get(account.user_id.as_str()).is_some();
    ui.add_space(space::S);
    let row = ListRow::new(Id::NULL.with("zalor-app-lock-row"), t("applock.row"))
        .note(Some(t(if on { "applock.on" } else { "applock.off" })));
    if row.show(ui).clicked() {
        crate::app_lock_ui::request(ui.ctx(), crate::app_lock_ui::Request::Manage);
    }
    note(
        ui,
        &tf(
            "applock.row_hint",
            &[("key", crate::app_lock_ui::cmd_name(ui.ctx()))],
        ),
    );
}

// ---- notifications ---------------------------------------------------------------------------

/// The first card of the Notifications page.
fn notification_switches(
    ui: &mut Ui,
    prefs: &mut AppPrefs,
    state: &State,
    page: &mut SettingsState,
) {
    if state.user_mode().is_busy() {
        // Busy mode mutes message notifications and their sound (`STR_YOU_ARE_IN_BUSY_MODE`).
        ui.colored_label(theme::palette(ui).error, t("myprofile.busy_note"));
    }
    if Button::secondary(t("autoreply.manage")).show(ui).clicked() {
        crate::autoreply_ui::request(ui.ctx());
    }
    let NotifyPrefs {
        enabled,
        sound,
        preview,
        calls,
        muted_mentions,
        dnd,
        follow_system_dnd,
        direct,
        groups,
        preview_direct,
        preview_groups,
        reactions,
        birthdays,
    } = &mut prefs.notify;
    switch::setting(
        ui,
        enabled,
        t("settings.notify_enabled"),
        Some(t("settings.notify_enabled_hint")),
        true,
    );
    let on = *enabled;
    switch::setting(ui, direct, t("settings.notify_direct"), None, on);
    switch::setting(ui, groups, t("settings.notify_groups"), None, on);
    switch::setting(ui, sound, t("settings.notify_sound"), None, on);
    switch::setting(
        ui,
        preview,
        t("settings.notify_preview"),
        Some(t("settings.notify_preview_hint")),
        on,
    );
    let previews = on && *preview;
    switch::setting(
        ui,
        preview_direct,
        t("settings.notify_preview_direct"),
        None,
        previews && *direct,
    );
    switch::setting(
        ui,
        preview_groups,
        t("settings.notify_preview_groups"),
        None,
        previews && *groups,
    );
    switch::setting(ui, reactions, t("settings.notify_reactions"), None, on);
    switch::setting(ui, birthdays, t("settings.notify_birthdays"), None, on);
    switch::setting(
        ui,
        muted_mentions,
        t("settings.notify_muted_mentions"),
        Some(t("settings.notify_muted_mentions_hint")),
        on,
    );
    switch::setting(
        ui,
        calls,
        t("settings.notify_calls"),
        Some(t("settings.notify_calls_hint")),
        true,
    );
    ui.separator();
    switch::setting(
        ui,
        &mut dnd.enabled,
        t("settings.dnd"),
        Some(t("settings.dnd_hint")),
        on,
    );
    ui.add_enabled_ui(on && dnd.enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(t("settings.dnd_from"));
            let start = &mut dnd.start_minute;
            time_field(ui, "dnd-start", &mut page.dnd_start, start);
            ui.label(t("settings.dnd_to"));
            time_field(ui, "dnd-end", &mut page.dnd_end, &mut dnd.end_minute);
        });
    });
    switch::setting(
        ui,
        follow_system_dnd,
        t("settings.follow_system_dnd"),
        Some(t("settings.follow_system_dnd_hint")),
        on,
    );
    if cfg!(target_os = "android") {
        background_delivery_switch(ui);
    }
}

/// Android only: the foreground service that keeps messages arriving.
fn background_delivery_switch(ui: &mut Ui) {
    let mut on = crate::mobile_notify::background_delivery();
    switch::setting(
        ui,
        &mut on,
        t("settings.background_delivery"),
        Some(t("settings.background_delivery_hint")),
        true,
    );
    crate::mobile_notify::set_background_delivery(on);
}

pub(crate) fn notifications(
    ui: &mut Ui,
    prefs: &mut AppPrefs,
    state: &State,
    page: &mut SettingsState,
) {
    card(ui, t("settings.notifications"), |ui| {
        notification_switches(ui, prefs, state, page);
    });
    card(ui, t("settings.muted"), |ui| {
        let now = crate::time_fmt::now().millis();
        let muted: Vec<(String, i64)> = prefs
            .mutes
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(id, until)| (id.clone(), *until))
            .collect();
        if muted.is_empty() {
            note(ui, t("settings.muted_none"));
        }
        for (id, until) in muted {
            if state.is_hidden(&ConvId::new(&id)) {
                continue;
            }
            let name = state
                .conversation(&ConvId::new(&id))
                .map_or(id.as_str(), |c| c.name.as_str())
                .to_owned();
            let row = Id::NULL.with(("muted", &id));
            ListRow::new(row, &name)
                .subtitle(&mute_until_text(until))
                .show_with(ui, |ui| {
                    if Button::secondary(t("mute.turn_on")).show(ui).clicked() {
                        Arc::make_mut(&mut prefs.mutes).unmute(&id);
                    }
                });
        }
        note(ui, t("settings.muted_hint"));
    });
    card(ui, t("callmute.title"), |ui| {
        crate::muted_callers_ui::show(ui, prefs, state);
    });
}

/// "until 08:00 07/12" or "until turned on".
pub(crate) fn mute_until_text(until_ms: i64) -> String {
    if until_ms == crate::mute::FOREVER {
        return t("mute.until_turned_on").to_owned();
    }
    let when = Local
        .timestamp_millis_opt(until_ms)
        .single()
        .map(|d| d.format("%H:%M %d/%m").to_string())
        .unwrap_or_default();
    tf("mute.until", &[("when", &when)])
}

/// Room for `HH:MM`.
const TIME_WIDTH: f32 = 72.0;

/// A `HH:MM` text field bound to a minute of the day; a text that does not parse is left alone
/// until it does.
fn time_field(ui: &mut Ui, id: &str, text: &mut Option<String>, minute: &mut u16) {
    let buffer = text.get_or_insert_with(|| format_minute(*minute));
    let response = TextField::new(id, buffer)
        .style(FieldStyle::Filled)
        .width(TIME_WIDTH)
        .kind(crate::keyboard::Kind::Time)
        .show(ui);
    if response.changed()
        && let Some(parsed) = parse_minute(buffer)
    {
        *minute = parsed;
    }
    if response.lost_focus() {
        *text = None;
    }
}

// ---- shortcuts -------------------------------------------------------------------------------

/// Narrower than this, a shortcut's keys go under its name.
const SHORTCUTS_ONE_LINE: f32 = 320.0;

/// The list of shortcuts, grouped by where they work. Shown by the Shortcuts page and by the
/// help dialog (Ctrl+/).
pub(crate) fn shortcut_list(ui: &mut Ui) {
    let p = theme::palette(ui);
    let ctx = ui.ctx().clone();
    for scope in [
        Scope::Global,
        Scope::Composer,
        Scope::InChatSearch,
        Scope::Viewer,
    ] {
        let mut rows: Vec<(String, String)> = Vec::new();
        let mut seen = Vec::new();
        for binding in BINDINGS.iter().filter(|b| b.scope == scope) {
            let action = binding.action;
            if seen.contains(&action) {
                continue;
            }
            seen.push(action);
            // Ctrl+1 to Ctrl+9 are one line.
            let (label, keys) = match action {
                Action::GoTo(1) => (
                    t("shortcuts.go_to").to_owned(),
                    format!(
                        "{} - {}",
                        shortcuts::format(&ctx, &binding.shortcut),
                        shortcuts::keys_text(&ctx, Action::GoTo(9))
                    ),
                ),
                Action::GoTo(_) => continue,
                other => (
                    shortcuts::label(other).to_owned(),
                    shortcuts::keys_text(&ctx, other),
                ),
            };
            rows.push((label, keys));
        }
        if rows.is_empty() {
            continue;
        }
        section::title(ui, t(scope.label_key()));
        let stacked = ui.available_width() < SHORTCUTS_ONE_LINE;
        for (label, keys) in rows {
            if stacked {
                ui.add(egui::Label::new(label).wrap());
                ui.label(RichText::new(keys).monospace().color(p.text_secondary));
                continue;
            }
            // The keys first: a long name wraps short of them.
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    ui.label(RichText::new(keys).monospace().color(p.text_secondary));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                        ui.add(egui::Label::new(label).wrap());
                    });
                });
            });
        }
        ui.add_space(space::M);
    }
}

pub(crate) fn shortcuts_page(ui: &mut Ui, prefs: &mut AppPrefs, page: &mut SettingsState) {
    screenshot_card(ui, prefs, &mut page.shortcut_taken);
    card(ui, t("settings.shortcuts"), |ui| {
        shortcut_list(ui);
        note(ui, t("settings.shortcuts_note"));
    });
}

/// The two screenshot chords (`STR_SHORTCUT_SCREENSHOT`).
fn screenshot_card(ui: &mut Ui, prefs: &mut AppPrefs, taken: &mut bool) {
    card(ui, t("settings.screenshot_keys"), |ui| {
        let now = prefs.screenshot_keys;
        let mut next = now;
        for (id, label, chord) in [
            ("shot", t("shortcuts.screenshot"), &mut next.capture),
            (
                "shot-hidden",
                t("shortcuts.screenshot_hidden"),
                &mut next.hidden,
            ),
        ] {
            ui.label(label);
            ui.horizontal_wrapped(|ui| {
                // The context's system, not the build's: tests draw the macOS names anywhere.
                let command = if ui.ctx().os().is_mac() {
                    "⌘"
                } else {
                    "Ctrl"
                };
                for (name, on) in [
                    (command, &mut chord.ctrl),
                    ("Alt", &mut chord.alt),
                    ("Shift", &mut chord.shift),
                ] {
                    let box_id = Id::NULL.with((id, name));
                    if Checkbox::new(box_id, *on, name).show(ui).clicked() {
                        *on = !*on;
                    }
                }
                let keys: Vec<_> = ('A'..='Z')
                    .chain('0'..='9')
                    .map(|key| (key, key.to_string()))
                    .collect();
                Dropdown::new(id, label).show(ui, &keys, &mut chord.key);
            });
        }
        if next != now {
            *taken = !(screenshot_keys::usable(next.capture, next.hidden)
                && screenshot_keys::usable(next.hidden, next.capture));
            if !*taken {
                prefs.screenshot_keys = next;
            }
        }
        if *taken {
            ui.colored_label(theme::palette(ui).error, t("settings.shortcut_taken"));
        }
        if prefs.screenshot_keys != ShotKeys::default()
            && Button::secondary(t("settings.shortcut_reset"))
                .show(ui)
                .clicked()
        {
            prefs.screenshot_keys = ShotKeys::default();
            *taken = false;
        }
    });
}

// ---- backup ----------------------------------------------------------------------------------

/// The Zalo PC import and zalor's own export and restore.
#[expect(clippy::too_many_lines, reason = "the page, card by card")]
pub(crate) fn backup(
    ui: &mut Ui,
    status: &BackupStatus,
    page: &mut SettingsState,
    actions: &mut Vec<DialogAction>,
) {
    let p = theme::palette(ui);
    if let Some(request) = page.poll() {
        actions.push(DialogAction::Backup(request));
    }
    if page.pending.is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    let idle = !status.busy;

    card(ui, t("backup.import_title"), |ui| {
        note(ui, t("backup.import_hint"));
        ui.horizontal_wrapped(|ui| {
            if Button::secondary(t("backup.choose_file"))
                .enabled(idle)
                .show(ui)
                .clicked()
            {
                page.pick(ui.ctx(), Pick::ZaloBackup);
            }
            match &page.import_path {
                Some(path) => {
                    ui.label(
                        path.file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                    );
                }
                None => {
                    ui.weak(t("backup.no_file"));
                }
            }
        });
        ui.label(t("backup.key"));
        TextField::new("backup-key", &mut page.key)
            .password()
            .hint(t("backup.key_hint"))
            .style(FieldStyle::Filled)
            .width(FIELD_WIDTH)
            .enabled(idle)
            .show(ui);
        let ready = idle && page.import_path.is_some() && !page.key.trim().is_empty();
        if Button::primary(t("backup.import"))
            .enabled(ready)
            .show(ui)
            .clicked()
            && let Some(path) = page.import_path.clone()
        {
            let key = std::mem::take(&mut page.key);
            actions.push(DialogAction::Backup(BackupRequest::ImportZalo {
                path,
                key: key.trim().to_owned(),
            }));
        }
        note(ui, t("backup.import_scope"));
    });

    if status.unowned_history
        && claim::card(
            ui,
            &mut page.claiming,
            idle,
            claim::Words {
                title: t("backup.unowned_title"),
                hint: t("backup.unowned_hint"),
                confirm: t("backup.unowned_confirm"),
            },
        )
    {
        actions.push(DialogAction::Backup(BackupRequest::ClaimHistory));
    }

    card(ui, t("backup.own_title"), |ui| {
        note(ui, t("backup.own_hint"));
        password_field(
            ui,
            "export",
            &mut page.export_password,
            t("backup.password"),
        );
        if !page.export_password.is_empty() {
            let again = t("backup.password_again");
            password_field(ui, "export-again", &mut page.export_again, again);
            note(ui, t("backup.password_warning"));
        }
        let matching = page.export_password.is_empty() || page.export_password == page.export_again;
        ui.horizontal_wrapped(|ui| {
            if Button::secondary(t("backup.export"))
                .enabled(idle && matching)
                .show(ui)
                .clicked()
            {
                page.pick(ui.ctx(), Pick::ExportTo);
            }
            if Button::secondary(t("backup.restore"))
                .enabled(idle)
                .show(ui)
                .clicked()
            {
                page.pick(ui.ctx(), Pick::RestoreFrom);
            }
        });
        if let Some(path) = page.restore_path.clone() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(tf(
                    "backup.restore_confirm",
                    &[(
                        "file",
                        &path
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                    )],
                ))
                .color(p.warn),
            );
            let hint = t("backup.password_if_any");
            password_field(ui, "restore", &mut page.restore_password, hint);
            ui.horizontal_wrapped(|ui| {
                if Button::danger(t("backup.restore_now"))
                    .enabled(idle)
                    .show(ui)
                    .clicked()
                {
                    page.restore_path = None;
                    let password = Password(std::mem::take(&mut page.restore_password));
                    actions.push(DialogAction::Backup(BackupRequest::Restore {
                        path,
                        password,
                    }));
                }
                if Button::secondary(t("common.cancel")).show(ui).clicked() {
                    page.restore_path = None;
                    page.restore_password.clear();
                }
            });
        }
    });

    progress(ui, status);
}

/// The width of the backup page's fields, where there is room.
const FIELD_WIDTH: f32 = 260.0;

fn password_field(ui: &mut Ui, id: &str, value: &mut String, hint: &str) {
    TextField::new(id, value)
        .password()
        .hint(hint)
        .style(FieldStyle::Filled)
        .width(FIELD_WIDTH)
        .show(ui);
}

/// The running job's progress, or how the last one ended.
fn progress(ui: &mut Ui, status: &BackupStatus) {
    let p = theme::palette(ui);
    if status.busy {
        loading::show(ui, Some(status.step.map_or("", t)));
        if let Some(fraction) = status.fraction {
            ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).show_percentage());
        }
        // The job reports from its own thread: keep looking.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(150));
    } else if let Some(outcome) = &status.outcome {
        let (text, color) = outcome_text(outcome, p);
        ui.colored_label(color, text);
    }
}

fn outcome_text(outcome: &BackupOutcome, p: &theme::Palette) -> (String, egui::Color32) {
    match outcome {
        BackupOutcome::Imported {
            messages,
            conversations,
        } => (
            tf(
                "backup.done_imported",
                &[
                    ("messages", &messages.to_string()),
                    ("conversations", &conversations.to_string()),
                ],
            ),
            p.text,
        ),
        BackupOutcome::Exported => (t("backup.done_exported").to_owned(), p.text),
        BackupOutcome::Deleted => (t("backup.done_deleted").to_owned(), p.text),
        BackupOutcome::Restored(left_out) => {
            let mut said = t("backup.done_restored").to_owned();
            if left_out.other_accounts > 0 {
                let n = left_out.other_accounts.to_string();
                said.push(' ');
                said.push_str(&tf("backup.left_out_accounts", &[("n", &n)]));
            }
            if left_out.history_aside {
                said.push(' ');
                said.push_str(t("backup.left_out_history"));
            }
            if left_out.account_settings {
                said.push(' ');
                said.push_str(t("backup.left_out_settings"));
            }
            (said, p.text)
        }
        BackupOutcome::WrongPassword => (t("backup.err_password").to_owned(), p.error),
        BackupOutcome::WrongKeyOrFile => (t("backup.err_key").to_owned(), p.error),
        BackupOutcome::NothingFound => (t("backup.err_nothing").to_owned(), p.warn),
        BackupOutcome::Failed(detail) => (tf("backup.err_failed", &[("detail", detail)]), p.error),
    }
}

#[cfg(test)]
mod tests {
    use egui::epaint::ClippedShape;
    use egui::{Event, Pos2, Rect, vec2};

    use super::*;
    use crate::dialogs::{self, Dialog, DialogContext, Page};
    use crate::i18n::{Lang, with_lang};

    /// Runs the Settings dialog frame by frame without a window.
    struct Harness {
        ctx: egui::Context,
        time: f64,
        dialog: Option<Dialog>,
        prefs: AppPrefs,
        status: BackupStatus,
        storage: crate::StorageStatus,
        page: SettingsState,
        state: State,
        actions: Vec<DialogAction>,
    }

    impl Harness {
        fn new(page: Page) -> Self {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            Self {
                ctx,
                time: 0.0,
                dialog: Some(Dialog::Settings(page)),
                prefs: AppPrefs::default(),
                status: BackupStatus::default(),
                storage: crate::StorageStatus::default(),
                page: SettingsState::default(),
                state: State::new(),
                actions: Vec::new(),
            }
        }

        fn frame(&mut self, events: Vec<Event>) -> Vec<ClippedShape> {
            self.time += 0.05;
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 900.0))),
                time: Some(self.time),
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let mut output = ctx.run_ui(input, |ui| {
                let mut extra = DialogContext {
                    prefs: &mut self.prefs,
                    backup: &self.status,
                    storage: &self.storage,
                    page: &mut self.page,
                };
                let actions = dialogs::show(ui.ctx(), &mut self.dialog, &self.state, &mut extra);
                self.actions.extend(actions);
            });
            output.textures_delta.clear();
            output.shapes
        }

        /// Two frames: a modal sizes itself on its first.
        fn settle(&mut self) -> Vec<ClippedShape> {
            for _ in 0..4 {
                self.frame(Vec::new());
            }
            self.frame(Vec::new())
        }

        /// Turns the wheel over the page until its end is in view.
        fn scroll_to_end(&mut self) {
            self.frame(vec![Event::PointerMoved(Pos2::new(600.0, 450.0))]);
            for _ in 0..30 {
                self.frame(vec![Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -400.0),
                    source: egui::MouseWheelSource::Unknown,
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }

        /// Clicks the painted text `label`. Returns the shapes of the frame after.
        fn click(&mut self, label: &str) -> Vec<ClippedShape> {
            let shapes = self.settle();
            let pos = text_center(&shapes, label)
                .unwrap_or_else(|| panic!("{label:?} is not painted: {:?}", texts(&shapes)));
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.settle()
        }
    }

    fn walk<T>(
        shape: &egui::Shape,
        f: &mut impl FnMut(&egui::epaint::TextShape) -> Option<T>,
    ) -> Option<T> {
        match shape {
            egui::Shape::Text(t) => f(t),
            egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, f)),
            _ => None,
        }
    }

    fn texts(shapes: &[ClippedShape]) -> Vec<String> {
        let mut out = Vec::new();
        for s in shapes {
            let _: Option<()> = walk(&s.shape, &mut |t| {
                out.push(t.galley.text().to_owned());
                None
            });
        }
        out
    }

    fn text_center(shapes: &[ClippedShape], want: &str) -> Option<Pos2> {
        shapes.iter().find_map(|s| {
            walk(&s.shape, &mut |t| {
                (t.galley.text() == want).then(|| t.pos + t.galley.rect.center().to_vec2())
            })
        })
    }

    fn painted(shapes: &[ClippedShape], want: &str) -> bool {
        texts(shapes).iter().any(|t| t == want)
    }

    #[test]
    fn every_page_draws_in_both_languages() {
        let pages = [
            (Page::General, "Appearance", "Giao diện"),
            (
                Page::Notifications,
                "Notify new messages",
                "Báo tin nhắn mới",
            ),
            (Page::Shortcuts, "Keyboard shortcuts", "Phím tắt"),
            (Page::Calls, "Speaker/Headphone", "Loa/Tai nghe"),
            (
                Page::Storage,
                "Save file in folder",
                "File được lưu tại thư mục",
            ),
            (
                Page::Sync,
                "Import a Zalo PC backup",
                "Nhập bản sao lưu từ Zalo PC",
            ),
            (Page::About, "About zalor", "Giới thiệu zalor"),
        ];
        for (page, en, vi) in pages {
            let mut h = Harness::new(page);
            let shapes = with_lang(Lang::En, || {
                h.frame(Vec::new());
                h.frame(Vec::new())
            });
            assert!(painted(&shapes, en), "{page:?} (en): {:?}", texts(&shapes));
            let shapes = with_lang(Lang::Vi, || {
                h.frame(Vec::new());
                h.frame(Vec::new())
            });
            assert!(painted(&shapes, vi), "{page:?} (vi): {:?}", texts(&shapes));
        }
    }

    fn report() -> zalor_model::storage::StorageReport {
        use zalor_model::storage::{ConvKind, ConvUsage, StorageReport};
        StorageReport {
            at_ms: 1_700_000_000_000,
            chat_data: 3 * 1024 * 1024,
            saved_files: 1024,
            cache: 2 * 1024 * 1024,
            system: 4096,
            other_accounts: 5 * 1024,
            other_account_count: 1,
            conversations: vec![ConvUsage {
                conv: zalor_model::ConvId::new("g:7"),
                kind: Some(ConvKind::Group),
                files: 3 * 1024 * 1024,
                ..ConvUsage::default()
            }],
            ..StorageReport::default()
        }
    }

    fn storage_jobs(h: &Harness) -> Vec<crate::StorageJob> {
        h.actions
            .iter()
            .filter_map(|a| match a {
                DialogAction::Storage(job) => Some(job.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_storage_page_asks_for_a_scan_once() {
        let mut h = Harness::new(Page::Storage);
        with_lang(Lang::En, || {
            h.settle();
            h.settle();
        });
        assert_eq!(storage_jobs(&h), [crate::StorageJob::Scan]);
    }

    #[test]
    fn the_storage_page_shows_the_parts_and_clears_the_cache_after_asking() {
        let mut h = Harness::new(Page::Storage);
        h.storage.report = Some(report());
        with_lang(Lang::En, || {
            let shapes = h.settle();
            assert!(painted(&shapes, "Media messages"), "{:?}", texts(&shapes));
            h.scroll_to_end();
            let shapes = h.settle();
            for text in ["Cache", "System data", "Other account(s)", "5.0 KB"] {
                assert!(painted(&shapes, text), "{text}: {:?}", texts(&shapes));
            }
            assert!(storage_jobs(&h).is_empty(), "a report is there: no scan");
            // The button only asks.
            let shapes = h.click("Clear cache");
            assert!(
                painted(&shapes, "Do you want to clear cache?"),
                "{:?}",
                texts(&shapes)
            );
            assert!(storage_jobs(&h).is_empty());
            h.click("Cancel");
            assert!(storage_jobs(&h).is_empty());
            h.click("Clear cache");
            h.click("Clear");
            assert_eq!(storage_jobs(&h), [crate::StorageJob::ClearCache]);
        });
    }

    #[test]
    fn the_storage_page_cleans_up_ticked_conversations() {
        let mut h = Harness::new(Page::Storage);
        h.storage.report = Some(report());
        with_lang(Lang::En, || {
            let shapes = h.click("Review and clean up");
            assert!(painted(&shapes, "1 conversations"), "{:?}", texts(&shapes));
            // Nothing ticked: deleting is off.
            h.click("Delete data");
            assert!(storage_jobs(&h).is_empty());
            h.click("Select all");
            let shapes = h.click("Delete data (3.0 MB)");
            assert!(
                painted(&shapes, "Note: Messages will not be deleted"),
                "{:?}",
                texts(&shapes)
            );
            h.click("Delete");
            assert_eq!(
                storage_jobs(&h),
                [crate::StorageJob::ClearConversations {
                    convs: vec![zalor_model::ConvId::new("g:7")],
                    types: zalor_model::storage::MediaType::ALL.to_vec(),
                }]
            );
        });
    }

    #[test]
    fn the_auto_download_switch_and_allowed_extensions_edit_the_preferences() {
        let mut h = Harness::new(Page::Storage);
        h.storage.report = Some(report());
        h.prefs.files.trust("appimage");
        with_lang(Lang::En, || {
            assert!(h.prefs.files.auto_download);
            h.click("Download files and voice messages when they arrive");
            assert!(!h.prefs.files.auto_download);
            h.click(".appimage  ×");
            assert!(h.prefs.files.trusted_extensions.is_empty());
        });
    }

    #[test]
    fn the_nav_lists_the_sections() {
        let mut h = Harness::new(Page::General);
        let shapes = with_lang(Lang::En, || {
            h.frame(Vec::new());
            h.frame(Vec::new())
        });
        for tab in [
            "General",
            "Notifications",
            "Shortcuts",
            "Data & storage",
            "Sync & backup",
            "About",
        ] {
            assert!(painted(&shapes, tab), "{tab}: {:?}", texts(&shapes));
        }
    }

    #[test]
    fn the_general_switches_edit_the_preferences() {
        let mut h = Harness::new(Page::General);
        with_lang(Lang::En, || {
            assert!(!h.prefs.autostart);
            h.click("Start zalor when I log in");
            assert!(h.prefs.autostart);
            h.click("Start zalor when I log in");
            assert!(!h.prefs.autostart);

            // Start minimised needs start-at-login first.
            h.click("Start minimised to the tray");
            assert!(!h.prefs.start_minimized);
            h.click("Start zalor when I log in");
            h.click("Start minimised to the tray");
            assert!(h.prefs.autostart && h.prefs.start_minimized);

            assert_eq!(h.prefs.theme, ThemeChoice::System);
            h.click("Dark");
            assert_eq!(h.prefs.theme, ThemeChoice::Dark);
            h.click("Light");
            assert_eq!(h.prefs.theme, ThemeChoice::Light);
        });
    }

    #[test]
    fn the_language_picker_changes_the_language_preference() {
        let mut h = Harness::new(Page::General);
        with_lang(Lang::En, || {
            assert_eq!(h.prefs.language, None);
            h.click("System default");
            h.click("Tiếng Việt");
            assert_eq!(h.prefs.language, Some(Lang::Vi));
        });
    }

    #[test]
    fn the_notification_switches_edit_the_preferences() {
        let mut h = Harness::new(Page::Notifications);
        with_lang(Lang::En, || {
            assert!(h.prefs.notify.sound && h.prefs.notify.preview);
            h.click("Play a sound");
            assert!(!h.prefs.notify.sound);
            h.click("Show message previews");
            assert!(!h.prefs.notify.preview);
            h.click("Incoming call notifications");
            assert!(!h.prefs.notify.calls);
            h.click("Do not disturb");
            assert!(h.prefs.notify.dnd.enabled);
            // Everything below the master switch greys out with it.
            h.click("Notify new messages");
            assert!(!h.prefs.notify.enabled);
            h.click("Play a sound");
            assert!(!h.prefs.notify.sound, "a disabled switch must not toggle");
        });
    }

    #[test]
    fn muted_conversations_are_listed_and_can_be_turned_on() {
        let mut h = Harness::new(Page::Notifications);
        let now = crate::time_fmt::now().millis();
        Arc::make_mut(&mut h.prefs.mutes).mute("someone", now + 3_600_000);
        Arc::make_mut(&mut h.prefs.mutes).mute("expired", now - 1);
        with_lang(Lang::En, || {
            h.settle();
            h.scroll_to_end();
            let shapes = h.settle();
            assert!(painted(&shapes, "someone"), "{:?}", texts(&shapes));
            assert!(!painted(&shapes, "expired"));
            h.click("Turn notifications on");
        });
        assert!(!h.prefs.mutes.is_muted("someone", now));
    }

    #[test]
    fn the_shortcuts_page_lists_the_registry() {
        let mut h = Harness::new(Page::Shortcuts);
        // Key names differ on macOS (checked in `shortcuts`).
        h.ctx.set_os(egui::os::OperatingSystem::Nix);
        let shapes = with_lang(Lang::En, || {
            h.frame(Vec::new());
            h.frame(Vec::new())
        });
        let all = texts(&shapes);
        for want in [
            "Search conversations",
            "Create a group",
            "Ctrl+F",
            "Ctrl+Shift+B",
        ] {
            assert!(all.iter().any(|t| t == want), "{want}: {all:?}");
        }
    }

    /// Everything in the registry is listed, in its group, with its keys.
    #[test]
    fn the_shortcut_list_covers_the_registry() {
        let ctx = egui::Context::default();
        ctx.set_os(egui::os::OperatingSystem::Nix);
        crate::fonts::install(&ctx);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 2000.0))),
                ..Default::default()
            },
            |ui| {
                with_lang(Lang::En, || shortcut_list(ui));
            },
        );
        output.textures_delta.clear();
        let all = texts(&output.shapes);
        for want in [
            "Anywhere",
            "In the message box",
            "In the picture viewer",
            "Bold",
            "Ctrl+B",
            "Italic",
            "Ctrl+Shift+B",
            "Ctrl+,",
            "Ctrl+/",
            "Go to conversation 1-9",
            "Ctrl+1 - Ctrl+9",
            "Next picture",
        ] {
            assert!(all.iter().any(|t| t == want), "{want}: {all:?}");
        }
    }

    #[test]
    fn the_shortcut_help_dialog_draws() {
        let mut h = Harness::new(Page::General);
        h.dialog = Some(Dialog::Shortcuts);
        let shapes = with_lang(Lang::Vi, || {
            h.frame(Vec::new());
            h.frame(Vec::new())
        });
        assert!(painted(&shapes, "Phím tắt"), "{:?}", texts(&shapes));
        assert!(painted(&shapes, "Tìm kiếm hội thoại"));
    }

    #[test]
    fn backup_buttons_wait_for_a_file_and_a_key() {
        let mut h = Harness::new(Page::Sync);
        with_lang(Lang::En, || {
            // No file, no key: Import does nothing.
            h.click("Import messages");
            assert!(h.actions.is_empty());
            h.page.import_path = Some(PathBuf::from("/tmp/zalo.zdb"));
            h.click("Import messages");
            assert!(h.actions.is_empty(), "still no key");
            h.page.key = " secret ".into();
            h.click("Import messages");
        });
        assert_eq!(
            h.actions,
            [DialogAction::Backup(BackupRequest::ImportZalo {
                path: PathBuf::from("/tmp/zalo.zdb"),
                key: "secret".into(),
            })]
        );
        // The key is not kept after it was used.
        assert!(h.page.key.is_empty());
    }

    #[test]
    fn restoring_asks_first() {
        let mut h = Harness::new(Page::Sync);
        h.page.restore_path = Some(PathBuf::from("/tmp/mine.zalorbak"));
        with_lang(Lang::En, || {
            let shapes = h.settle();
            assert!(
                texts(&shapes)
                    .iter()
                    .any(|t| t.starts_with("Restore from mine.zalorbak?")),
                "{:?}",
                texts(&shapes)
            );
            assert!(h.actions.is_empty());
            h.click("Restore");
        });
        assert_eq!(
            h.actions,
            [DialogAction::Backup(BackupRequest::Restore {
                path: PathBuf::from("/tmp/mine.zalorbak"),
                password: Password::default(),
            })]
        );
        assert!(h.page.restore_path.is_none());
    }

    #[test]
    fn a_running_job_shows_progress_and_locks_the_buttons() {
        let mut h = Harness::new(Page::Sync);
        h.page.import_path = Some(PathBuf::from("/tmp/zalo.zdb"));
        h.page.key = "k".into();
        h.status = BackupStatus {
            busy: true,
            fraction: Some(0.5),
            step: Some("backup.step_read"),
            outcome: None,
            unowned_history: false,
        };
        with_lang(Lang::En, || {
            let shapes = h.settle();
            assert!(
                painted(&shapes, "Reading messages…"),
                "{:?}",
                texts(&shapes)
            );
            h.click("Import messages");
            h.click("Export…");
        });
        assert!(h.actions.is_empty());
        assert!(h.page.pending.is_none(), "no file dialog while busy");
    }

    #[test]
    fn imported_history_without_an_owner_is_claimed_only_after_asking() {
        let mut h = Harness::new(Page::Sync);
        with_lang(Lang::En, || {
            let shapes = h.settle();
            assert!(!painted(&shapes, "Add to this account"));
            h.status.unowned_history = true;
            h.click("Add to this account");
            let shapes = h.settle();
            assert!(h.actions.is_empty(), "asked first");
            assert!(painted(&shapes, "Yes, it is mine"), "{:?}", texts(&shapes));
            h.click("Yes, it is mine");
        });
        assert_eq!(
            h.actions,
            [DialogAction::Backup(BackupRequest::ClaimHistory)]
        );
    }

    #[test]
    fn the_offer_to_claim_imported_history_fits_a_finger() {
        let status = BackupStatus {
            unowned_history: true,
            ..BackupStatus::default()
        };
        for claiming in [false, true] {
            let mut page = SettingsState {
                claiming,
                ..SettingsState::default()
            };
            crate::responsive_tests::fits_a_finger("unowned history", |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .show(ui, |ui| backup(ui, &status, &mut page, &mut Vec::new()));
                });
            });
        }
    }

    #[test]
    fn outcomes_are_worded_in_the_current_language() {
        let mut h = Harness::new(Page::Sync);
        let cases = [
            (
                BackupOutcome::Imported {
                    messages: 401,
                    conversations: 2,
                },
                "Imported 401 messages in 2 conversations.",
                "Đã nhập 401 tin nhắn trong 2 cuộc trò chuyện.",
            ),
            (
                BackupOutcome::Exported,
                "Backup saved.",
                "Đã lưu bản sao lưu.",
            ),
            (
                BackupOutcome::WrongKeyOrFile,
                "That is not a Zalo PC backup, or the key is wrong.",
                "Đây không phải bản sao lưu Zalo PC, hoặc khóa không đúng.",
            ),
        ];
        for (outcome, en, vi) in cases {
            h.status.outcome = Some(outcome);
            let shapes = with_lang(Lang::En, || h.settle());
            assert!(painted(&shapes, en), "{:?}", texts(&shapes));
            let shapes = with_lang(Lang::Vi, || h.settle());
            assert!(painted(&shapes, vi), "{:?}", texts(&shapes));
        }
        h.status.outcome = Some(BackupOutcome::Restored(crate::backup_ui::LeftOut {
            other_accounts: 2,
            history_aside: true,
            account_settings: true,
        }));
        for (lang, words) in [
            (Lang::En, "2 other account(s)"),
            (Lang::Vi, "2 tài khoản khác"),
        ] {
            let shapes = with_lang(lang, || h.settle());
            assert!(
                texts(&shapes).iter().any(|t| t.contains(words)),
                "{:?}",
                texts(&shapes)
            );
        }
    }
}
