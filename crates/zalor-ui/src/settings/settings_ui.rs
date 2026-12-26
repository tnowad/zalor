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
use crate::look::Density;
use crate::screenshot_keys::{self, ShotKeys};
use crate::shortcuts::{self, Action, Scope};
use crate::theme;
use crate::tokens::{space, text};

/// What the pages remember between frames.
#[derive(Default)]
pub(crate) struct SettingsState {
    /// "Move to another device".
    pub(crate) moving: crate::move_ui::Page,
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
    /// Put the message history into the export.
    export_history: bool,
    /// The password typed for the archive being restored.
    restore_password: String,
    /// A file dialog that is open.
    pending: Option<(Pick, Receiver<Option<PathBuf>>)>,
    /// The do-not-disturb fields as typed.
    dnd_start: Option<String>,
    dnd_end: Option<String>,
    /// The shortcuts being changed.
    keys: crate::settings::keys_ui::KeysState,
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
    /// The Help page.
    pub(crate) help: crate::diagnostics::page::HelpState,
    /// What is typed in the settings' own search.
    pub(crate) query: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    ZaloBackup,
    ExportTo,
    RestoreFrom,
}

/// The extension of zalor's own archives.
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
                    history: self.export_history,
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
            .size(crate::theme::scaled(text::CAPTION))
            .color(p.text_secondary),
    );
}

/// About what the language dropdown takes.
const LANGUAGE_WIDTH: f32 = 160.0;

// ---- general ---------------------------------------------------------------------------------

/// A phone's: whether message notifications show on its lock screen.
fn lock_screen_row(ui: &mut Ui) {
    let Some(device) = crate::platform::device::device() else {
        return;
    };
    let mut shown = device.on_lock_screen();
    let was = shown;
    switch::setting(
        ui,
        &mut shown,
        t("settings.notify_lock_screen"),
        Some(t("settings.notify_lock_screen_hint")),
        true,
    );
    if shown != was {
        device.set_on_lock_screen(shown);
    }
}

/// Shown only while the phone does not let an incoming call take the whole screen.
fn full_screen_calls(ui: &mut Ui) {
    let Some(calls) = crate::calls::full_screen_calls() else {
        return;
    };
    if (calls.allowed)() {
        return;
    }
    crate::components::note::error(ui, t("settings.full_screen_calls_off"));
    if Button::secondary(t("call.open_settings"))
        .show(ui)
        .clicked()
    {
        (calls.open_settings)();
    }
}

/// A phone's own call handling, where it has one.
fn system_calls(ui: &mut Ui) {
    let Some(handling) = crate::calls::system_call_handling() else {
        return;
    };
    let Some(mut on) = (handling.enabled)() else {
        return;
    };
    let was = on;
    switch::setting(
        ui,
        &mut on,
        t("settings.system_calls"),
        Some(t("settings.system_calls_hint")),
        true,
    );
    if on != was {
        (handling.set)(on);
    }
}

/// Android: the way back, should the chat in a bubble not work on a phone.
fn bubble_switch(ui: &mut Ui, simple: &mut bool, on: bool) {
    if cfg!(target_os = "android") {
        switch::setting(
            ui,
            simple,
            t("settings.notify_simple_bubble"),
            Some(t("settings.notify_simple_bubble_hint")),
            on,
        );
    }
}

/// The first card of the Notifications page.
fn notification_switches(
    ui: &mut Ui,
    prefs: &mut AppPrefs,
    state: &State,
    page: &mut SettingsState,
) {
    if state.user_mode().is_busy() {
        // Busy mode mutes message notifications and their sound (`STR_YOU_ARE_IN_BUSY_MODE`).
        crate::components::note::error(ui, t("myprofile.busy_note"));
    }
    lock_screen_row(ui);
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
        simple_bubble,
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
    // Indented: these two are parts of the switch above, which turns them off too.
    let previews = on && *preview;
    ui.indent("notify-previews", |ui| {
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
    });
    switch::setting(ui, reactions, t("settings.notify_reactions"), None, on);
    switch::setting(ui, birthdays, t("settings.notify_birthdays"), None, on);
    bubble_switch(ui, simple_bubble, on);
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
    full_screen_calls(ui);
    system_calls(ui);
    crate::chat_heads::settings_rows(ui);
    ui.separator();
    switch::setting(
        ui,
        &mut dnd.enabled,
        t("settings.dnd"),
        Some(t("settings.dnd_hint")),
        on,
    );
    ui.add_enabled_ui(on && dnd.enabled, |ui| {
        quiet_hours(ui, dnd, page);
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
        car_switch(ui);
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
    let mut at_boot = crate::mobile_notify::start_at_boot();
    switch::setting(
        ui,
        &mut at_boot,
        t("settings.start_at_boot"),
        Some(t("settings.start_at_boot_hint")),
        on,
    );
    crate::mobile_notify::set_start_at_boot(at_boot);
    crate::battery_ui::show(ui, on);
}

/// Android only: whether message notifications are offered to Android Auto.
fn car_switch(ui: &mut Ui) {
    let mut on = crate::mobile_notify::show_in_car();
    switch::setting(
        ui,
        &mut on,
        t("settings.notify_car"),
        Some(t("settings.notify_car_hint")),
        true,
    );
    crate::mobile_notify::set_show_in_car(on);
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
    if crate::home_view::options().is_some() {
        card(ui, t("home.section"), crate::home_view::settings_rows);
    }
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
        .map(|d| crate::locale_fmt::clock_day(&d))
        .unwrap_or_default();
    tf("mute.until", &[("when", &when)])
}

/// The quiet hours' two times.
fn quiet_hours(ui: &mut Ui, dnd: &mut crate::app_prefs::DoNotDisturb, page: &mut SettingsState) {
    ui.horizontal_wrapped(|ui| {
        ui.label(t("settings.dnd_from"));
        let start = &mut dnd.start_minute;
        time_field(
            ui,
            ("dnd-start", "a11y.time_from"),
            &mut page.dnd_start,
            start,
        );
        ui.label(t("settings.dnd_to"));
        time_field(
            ui,
            ("dnd-end", "a11y.time_to"),
            &mut page.dnd_end,
            &mut dnd.end_minute,
        );
    });
}

/// Room for `HH:MM`.
const TIME_WIDTH: f32 = 72.0;

/// A `HH:MM` text field bound to a minute of the day; a text that does not parse is left alone
/// until it does.
fn time_field(
    ui: &mut Ui,
    (id, name): (&str, &'static str),
    text: &mut Option<String>,
    minute: &mut u16,
) {
    let buffer = text.get_or_insert_with(|| format_minute(*minute));
    let response = TextField::new(id, buffer)
        .name(t(name))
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
        let android = cfg!(target_os = "android");
        for binding in shortcuts::listed(&crate::keymap::live(&ctx), scope, android) {
            let action = binding.action;
            // Ctrl+1 to Ctrl+9 are one line.
            let (label, keys) = match action {
                Action::GoTo(_) => (
                    t("shortcuts.go_to").to_owned(),
                    format!(
                        "{} - {}",
                        shortcuts::format(&ctx, &binding.shortcut),
                        shortcuts::keys_text(&ctx, Action::GoTo(9))
                    ),
                ),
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
    page.keys.show(ui, prefs);
    if crate::qr_scan::SCREEN {
        screenshot_card(ui, prefs, &mut page.shortcut_taken);
    }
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
            let keys = &prefs.access.keys;
            *taken = !(screenshot_keys::usable_with(next.capture, next.hidden, keys)
                && screenshot_keys::usable_with(next.hidden, next.capture, keys));
            if !*taken {
                prefs.screenshot_keys = next;
            }
        }
        if *taken {
            crate::components::note::error(ui, t("settings.shortcut_taken"));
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
                    crate::components::note::muted(ui, t("backup.no_file"));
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
        let label = t("backup.with_history");
        let id = ui.scope_id().with("export-history");
        let hint = Some(t("backup.with_history_hint"));
        if Checkbox::new(id, page.export_history, label)
            .show_row(ui, hint)
            .clicked()
        {
            page.export_history = !page.export_history;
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
            ui.add_space(space::XS);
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
    // Easily taken for the backup above: the export to files a person can read. Below the
    // outcome, which stays beside its buttons.
    #[cfg(not(target_arch = "wasm32"))]
    {
        note(ui, t("backup.not_export"));
        if Button::text(t("backup.to_export")).show(ui).clicked() {
            actions.push(DialogAction::ShowPage(crate::dialogs::Page::Storage));
        }
    }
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
            cut,
        } => {
            let mut said = tf(
                "backup.done_imported",
                &[
                    ("messages", &messages.to_string()),
                    ("conversations", &conversations.to_string()),
                ],
            );
            if *cut {
                said.push('\n');
                said.push_str(t("backup.import_cut"));
            }
            (said, if *cut { p.error } else { p.text })
        }
        BackupOutcome::Exported => (t("backup.done_exported").to_owned(), p.text),
        BackupOutcome::ExportedRecent => (t("backup.done_exported_recent").to_owned(), p.text),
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
        BackupOutcome::TooLarge { size, limit } => {
            let size = crate::locale_fmt::size(*size);
            let limit = crate::locale_fmt::size(*limit);
            let said = tf("backup.err_memory", &[("size", &size), ("limit", &limit)]);
            (said, p.error)
        }
        BackupOutcome::Failed(detail) => (tf("backup.err_failed", &[("detail", detail)]), p.error),
    }
}

mod general;
pub(crate) use general::{general, login_status};
#[cfg(test)]
mod tests;
