//! Automatic backups: what the Settings card shows and asks, and the card.
//!
//! The work is the app's (`zalor_backend::backup::auto`), which installs an [`AutoBackup`] with
//! [`set_auto_backup`]; where none is installed (the web build, the fake backend) the card is not
//! shown.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{RichText, Ui};

use crate::backup_ui::Password;
use crate::components::button::Button;
use crate::components::dropdown::Dropdown;
use crate::components::section::card;
use crate::components::switch;
use crate::components::text_field::{FieldStyle, TextField};
use crate::i18n::{t, tf};
use crate::theme;
use crate::tokens::{space, text};

/// How often a backup is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Every {
    #[default]
    Day,
    Week,
    Month,
}

impl Every {
    pub const ALL: [Self; 3] = [Self::Day, Self::Week, Self::Month];

    pub fn millis(self) -> i64 {
        const DAY: i64 = 24 * 60 * 60 * 1000;
        match self {
            Self::Day => DAY,
            Self::Week => 7 * DAY,
            Self::Month => 30 * DAY,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Day => t("autobackup.daily"),
            Self::Week => t("autobackup.weekly"),
            Self::Month => t("autobackup.monthly"),
        }
    }
}

/// The numbers of backups that can be kept.
pub const KEEP: [u8; 4] = [3, 5, 10, 30];

/// When a backup is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent choices")]
pub struct Schedule {
    pub enabled: bool,
    pub every: Every,
    /// Only on an unmetered Wi-Fi network.
    pub wifi_only: bool,
    pub charging_only: bool,
    /// Also the message history kept on this device.
    pub history: bool,
    /// How many of zalor's automatic backups stay in the folder.
    pub keep: u8,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            enabled: false,
            every: Every::Day,
            wifi_only: true,
            charging_only: false,
            history: false,
            keep: 5,
        }
    }
}

/// Why the last job failed, or how it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Written, read back and checked.
    Saved,
    /// "Test restore" opened the newest backup.
    Tested,
    /// Chats and drafts of the newest backup are back.
    Restored,
    /// The folder cannot be written or read.
    Folder,
    /// What was written does not read back as it was.
    Verify,
    /// There is nothing to read the chats from, or they cannot be read.
    Data,
    /// No backup of this account is in the folder.
    NoBackup,
    WrongPassphrase,
    /// The key is not at hand: the passphrase is to be entered again.
    NeedPassphrase,
}

impl Outcome {
    pub fn failed(self) -> bool {
        !matches!(self, Self::Saved | Self::Tested | Self::Restored)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Saved => t("autobackup.saved"),
            Self::Tested => t("autobackup.tested"),
            Self::Restored => t("autobackup.restored"),
            Self::Folder => t("autobackup.err_folder"),
            Self::Verify => t("autobackup.err_verify"),
            Self::Data => t("autobackup.err_data"),
            Self::NoBackup => t("autobackup.err_none"),
            Self::WrongPassphrase => t("autobackup.err_passphrase"),
            Self::NeedPassphrase => t("autobackup.err_need_passphrase"),
        }
    }
}

/// What a due backup is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    Wifi,
    Charging,
}

/// The backup a "Test" or "Restore" used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Used {
    /// When it was made, in milliseconds.
    pub at: i64,
    /// How many newer ones could not be used.
    pub skipped: u32,
}

/// What the card shows, for the signed-in account.
#[derive(Clone, Debug, Default, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts")]
pub struct View {
    pub schedule: Schedule,
    /// The chosen folder's name, for people.
    pub folder: Option<String>,
    pub has_passphrase: bool,
    /// The key is in the keyring or Keystore; else it goes when zalor ends.
    pub kept: bool,
    /// The backup the last "Test" or "Restore" used.
    pub used: Option<Used>,
    pub busy: bool,
    /// The last job and when it ended, in milliseconds.
    pub last: Option<(Outcome, i64)>,
    pub waiting: Option<Waiting>,
    /// The conditions this system can tell.
    pub knows_wifi: bool,
    pub knows_charging: bool,
    /// The bytes of message history a backup would add at most; 0 when there is none.
    pub history_bytes: u64,
    /// The last saved backup has only the newest messages of the history.
    pub history_cut: bool,
}

/// What the card asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Schedule(Schedule),
    /// Open the system's folder picker (Android; the desktop opens its own and sends
    /// [`Self::Folder`]).
    ChooseFolder,
    Folder {
        path: String,
        name: String,
    },
    Passphrase(Password),
    Now,
    /// Open the newest good backup with this passphrase and change nothing.
    Test(Password),
    /// Bring back the chats and drafts of the newest good backup.
    Restore(Password),
}

/// The app's side. Every method is called on the UI thread and must not block.
pub trait AutoBackup: Send + Sync {
    /// `None` while nobody is signed in.
    fn view(&self) -> Option<View>;
    fn request(&self, request: Request);
}

static APP: Mutex<Option<Arc<dyn AutoBackup>>> = Mutex::new(None);

/// What the automatic backup of the signed-in account is set to, where the app makes them.
pub(crate) fn current() -> Option<View> {
    let app = APP.lock().unwrap_or_else(PoisonError::into_inner).clone();
    app.and_then(|app| app.view())
}

pub fn set_auto_backup(app: Arc<dyn AutoBackup>) {
    *APP.lock().unwrap_or_else(PoisonError::into_inner) = Some(app);
}

fn app() -> Option<Arc<dyn AutoBackup>> {
    APP.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The shortest passphrase taken.
const MIN_PASSPHRASE: usize = 8;

/// What the card is being used for, kept while Settings is open.
#[derive(Clone, Default)]
struct Page {
    first: String,
    again: String,
    changing: bool,
    /// Asking for the passphrase to test (false) or restore (true).
    asking: Option<bool>,
    typed: String,
    folder_dialog: Option<Arc<Mutex<std::sync::mpsc::Receiver<Option<std::path::PathBuf>>>>>,
}

/// The card on Settings, Sync & backup.
pub(crate) fn show(ui: &mut Ui) {
    let Some(app) = app() else {
        return;
    };
    let Some(view) = app.view() else {
        return;
    };
    let id = egui::Id::NULL.with("zalor-auto-backup");
    let mut page = ui.data_mut(|d| d.get_temp::<Page>(id).unwrap_or_default());
    let mut requests = Vec::new();
    body(ui, &view, &mut page, &mut requests);
    ui.data_mut(|d| d.insert_temp(id, page));
    for request in requests {
        app.request(request);
        ui.ctx().request_repaint();
    }
    // The work answers from another thread; the app wakes the window when it ends.
    if view.busy {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
}

fn hint(ui: &mut Ui, words: &str) {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(words)
            .size(crate::theme::scaled(text::CAPTION))
            .color(p.text_secondary),
    );
}

fn secret(ui: &mut Ui, id: &str, value: &mut String, words: &str) {
    TextField::new(id, value)
        .password()
        .hint(words)
        .style(FieldStyle::Filled)
        .width(ui.available_width().min(260.0))
        .show(ui);
}

fn body(ui: &mut Ui, view: &View, page: &mut Page, requests: &mut Vec<Request>) {
    card(ui, t("autobackup.title"), |ui| {
        hint(ui, t("autobackup.hint"));
        folder_row(ui, view, page, requests);
        passphrase_rows(ui, view, page, requests);
        ui.add_space(space::S);
        schedule_rows(ui, view, requests);
        status(ui, view);
        actions(ui, view, page, requests);
    });
}

fn folder_row(ui: &mut Ui, view: &View, page: &mut Page, requests: &mut Vec<Request>) {
    ui.add_space(space::S);
    ui.label(view.folder.as_deref().unwrap_or(t("autobackup.no_folder")));
    if Button::secondary(t("autobackup.choose_folder"))
        .enabled(!view.busy)
        .show(ui)
        .clicked()
    {
        pick_folder(ui, page, requests);
    }
    if let Some(dialog) = page.folder_dialog.clone() {
        let answer = dialog
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_recv();
        match answer {
            Ok(Some(path)) => {
                page.folder_dialog = None;
                if let Some(text) = path.to_str() {
                    requests.push(Request::Folder {
                        path: text.to_owned(),
                        name: text.to_owned(),
                    });
                }
            }
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                page.folder_dialog = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn pick_folder(ui: &Ui, page: &mut Page, _requests: &mut [Request]) {
    if page.folder_dialog.is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = ui.ctx().clone();
    let title = t("autobackup.choose_folder");
    let spawned = std::thread::Builder::new()
        .name("zalor-folder-dialog".into())
        .spawn(move || {
            let _ = tx.send(rfd::FileDialog::new().set_title(title).pick_folder());
            ctx.request_repaint();
        });
    match spawned {
        Ok(_) => page.folder_dialog = Some(Arc::new(Mutex::new(rx))),
        Err(e) => log::warn!("cannot open the folder dialog: {e}"),
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "android"))]
fn pick_folder(_ui: &Ui, _page: &mut Page, requests: &mut Vec<Request>) {
    requests.push(Request::ChooseFolder);
}

fn passphrase_rows(ui: &mut Ui, view: &View, page: &mut Page, requests: &mut Vec<Request>) {
    ui.add_space(space::S);
    if view.has_passphrase && !page.changing {
        ui.label(t("autobackup.passphrase_set"));
        if !view.kept {
            hint(ui, t("autobackup.not_kept"));
        }
        if Button::text(t("autobackup.change_passphrase"))
            .enabled(!view.busy)
            .show(ui)
            .clicked()
        {
            page.changing = true;
        }
        return;
    }
    hint(ui, t("autobackup.passphrase_hint"));
    secret(
        ui,
        "autobackup-first",
        &mut page.first,
        t("autobackup.passphrase"),
    );
    secret(
        ui,
        "autobackup-again",
        &mut page.again,
        t("backup.password_again"),
    );
    let ready = page.first.chars().count() >= MIN_PASSPHRASE && page.first == page.again;
    ui.horizontal_wrapped(|ui| {
        if Button::secondary(t("autobackup.set_passphrase"))
            .enabled(ready && !view.busy)
            .show(ui)
            .clicked()
        {
            requests.push(Request::Passphrase(Password(std::mem::take(
                &mut page.first,
            ))));
            page.again.clear();
            page.changing = false;
        }
        if page.changing && Button::text(t("common.cancel")).show(ui).clicked() {
            page.changing = false;
            page.first.clear();
            page.again.clear();
        }
    });
}

fn schedule_rows(ui: &mut Ui, view: &View, requests: &mut Vec<Request>) {
    let mut schedule = view.schedule;
    let ready = view.folder.is_some() && view.has_passphrase;
    switch::setting(
        ui,
        &mut schedule.enabled,
        t("autobackup.enabled"),
        (!ready).then(|| t("autobackup.enabled_needs")),
        ready || view.schedule.enabled,
    );
    ui.label(t("autobackup.every"));
    let every: Vec<(Every, &str)> = Every::ALL.iter().map(|&e| (e, e.label())).collect();
    Dropdown::new("zalor-autobackup-every", t("autobackup.every")).show(
        ui,
        &every,
        &mut schedule.every,
    );
    ui.label(t("autobackup.keep"));
    let keep: Vec<(u8, String)> = KEEP.iter().map(|&n| (n, n.to_string())).collect();
    Dropdown::new("zalor-autobackup-keep", t("autobackup.keep")).show(
        ui,
        &keep,
        &mut schedule.keep,
    );
    if view.knows_wifi {
        switch::setting(
            ui,
            &mut schedule.wifi_only,
            t("autobackup.wifi_only"),
            None,
            true,
        );
    }
    if view.knows_charging {
        switch::setting(
            ui,
            &mut schedule.charging_only,
            t("autobackup.charging_only"),
            None,
            true,
        );
    }
    let size = view.history_bytes;
    let estimate = (size > 0).then(|| {
        let size = crate::time_fmt::human_size(size);
        tf("autobackup.history_size", &[("size", &size)])
    });
    switch::setting(
        ui,
        &mut schedule.history,
        t("backup.with_history"),
        Some(estimate.as_deref().unwrap_or(t("backup.with_history_hint"))),
        true,
    );
    hint(ui, t("autobackup.when_running"));
    if schedule != view.schedule {
        requests.push(Request::Schedule(schedule));
    }
}

fn date_time(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%d/%m/%Y %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn status(ui: &mut Ui, view: &View) {
    let p = theme::palette(ui);
    if view.busy {
        ui.label(t("autobackup.working"));
        return;
    }
    if let Some((result, at)) = view.last {
        let when = date_time(at);
        let line = tf(
            "autobackup.last",
            &[("when", &when), ("result", result.label())],
        );
        ui.colored_label(if result.failed() { p.error } else { p.text }, line);
    }
    if view.history_cut {
        hint(ui, t("backup.done_exported_recent"));
    }
    if let Some(used) = view.used {
        hint(ui, &tf("autobackup.used", &[("when", &date_time(used.at))]));
        if used.skipped > 0 {
            let n = used.skipped.to_string();
            crate::components::note::error(ui, tf("autobackup.used_older", &[("n", &n)]));
        }
    }
    match view.waiting.filter(|_| view.schedule.enabled) {
        Some(Waiting::Wifi) => hint(ui, t("autobackup.waiting_wifi")),
        Some(Waiting::Charging) => hint(ui, t("autobackup.waiting_charging")),
        None => {}
    }
}

fn actions(ui: &mut Ui, view: &View, page: &mut Page, requests: &mut Vec<Request>) {
    let folder = view.folder.is_some();
    ui.horizontal_wrapped(|ui| {
        if Button::primary(t("autobackup.now"))
            .enabled(folder && view.has_passphrase && !view.busy)
            .show(ui)
            .clicked()
        {
            requests.push(Request::Now);
        }
        if Button::secondary(t("autobackup.test"))
            .enabled(folder && !view.busy)
            .show(ui)
            .clicked()
        {
            page.asking = Some(false);
        }
        if Button::secondary(t("autobackup.restore"))
            .enabled(folder && !view.busy)
            .show(ui)
            .clicked()
        {
            page.asking = Some(true);
        }
    });
    let Some(restore) = page.asking else {
        return;
    };
    hint(
        ui,
        t(if restore {
            "autobackup.restore_hint"
        } else {
            "autobackup.test_hint"
        }),
    );
    secret(
        ui,
        "autobackup-typed",
        &mut page.typed,
        t("autobackup.passphrase"),
    );
    ui.horizontal_wrapped(|ui| {
        let label = t(if restore {
            "backup.restore_now"
        } else {
            "autobackup.test"
        });
        if Button::primary(label)
            .enabled(!page.typed.is_empty() && !view.busy)
            .show(ui)
            .clicked()
        {
            let password = Password(std::mem::take(&mut page.typed));
            requests.push(if restore {
                Request::Restore(password)
            } else {
                Request::Test(password)
            });
            page.asking = None;
        }
        if Button::text(t("common.cancel")).show(ui).clicked() {
            page.asking = None;
            page.typed.clear();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card fits a narrow phone in every state, and asks for nothing by being drawn.
    #[test]
    fn the_card_fits_a_narrow_window_and_asks_nothing_by_itself() {
        let full = View {
            schedule: Schedule {
                enabled: true,
                ..Schedule::default()
            },
            folder: Some("content-tree-with-a-rather-long-name/Documents/Backups".into()),
            has_passphrase: true,
            last: Some((Outcome::Verify, 1_700_000_000_000)),
            waiting: Some(Waiting::Wifi),
            knows_wifi: true,
            knows_charging: true,
            history_bytes: 300 << 20,
            history_cut: true,
            ..View::default()
        };
        for view in [View::default(), full] {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            let mut page = Page {
                asking: Some(true),
                ..Page::default()
            };
            let mut requests = Vec::new();
            let mut used = 0.0;
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 1400.0),
                    )),
                    ..egui::RawInput::default()
                };
                ctx.run_ui(input, |ui| {
                    body(ui, &view, &mut page, &mut requests);
                    used = ui.min_rect().width();
                })
                .textures_delta
                .clear();
            }
            assert!(used <= 320.0, "{used}");
            assert!(requests.is_empty(), "{requests:?}");
        }
    }
}
