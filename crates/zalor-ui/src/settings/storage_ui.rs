//! Settings > Data & storage: where files are saved, auto-download and the extensions that open
//! without asking, and the data management page (usage, clear cache, review and clean up chat
//! data, remove other accounts' data), after Zalo PC's "Files" settings and resource management
//! (`docs/re/storage-management.md`).
//!
//! The page never touches the disk: it sends [`DialogAction::Storage`] jobs and draws the
//! [`StorageStatus`] the app reports.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use chrono::{Local, TimeZone};
use egui::{Id, RichText, Ui};
use zalor_model::ConvId;
use zalor_model::State;
use zalor_model::storage::{
    AUTO_DOWNLOAD_SIZES_MB, CleanupView, ConvFilter, FilePrefs, HISTORY_DAYS, HISTORY_SIZES_MB,
    HistoryAsk, HistoryKeep, ITEM_SIZES_MB, MediaType, OpenCheck, StorageReport,
};

use crate::app_prefs::AppPrefs;
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::dropdown::Dropdown;
use crate::components::scroll::finger_scroll;
use crate::components::section::{self, card};
use crate::components::switch;
use crate::components::tabs;
use crate::components::text_field::{FieldStyle, TextField};
use crate::dialogs::DialogAction;
use crate::i18n::{t, tf};
use crate::storage_job::{StorageJob, StorageJobKind, StorageOutcome, StorageStatus};
use crate::theme;
use crate::tokens::{size, space, text};

/// A clean-up the user is asked to confirm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Confirm {
    OtherAccounts,
    Conversations,
    Items,
    /// A smaller history limit, not applied yet: applying it removes messages.
    History {
        from: HistoryKeep,
        to: HistoryKeep,
    },
}

/// What the page remembers between frames.
#[derive(Default)]
pub(crate) struct PageState {
    /// Showing the review-and-clean-up list instead of the overview.
    cleanup: bool,
    view: CleanupView,
    confirm: Option<Confirm>,
    /// The clean-up page lists single files instead of conversations.
    by_item: bool,
    /// What [`Confirm::Items`] would delete.
    items: Vec<String>,
    items_bytes: u64,
    /// The first scan of this run was asked for.
    asked: bool,
    /// A folder dialog that is open.
    folder: Option<Receiver<Option<PathBuf>>>,
}

impl PageState {
    /// Opens the folder dialog on its own thread; the answer arrives in [`Self::poll_folder`].
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn pick_folder(&mut self, ctx: &egui::Context, start: Option<&str>) {
        if self.folder.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let start = start.map(PathBuf::from);
        let spawned = std::thread::Builder::new()
            .name("zalor-folder-dialog".into())
            .spawn(move || {
                let mut dialog = rfd::FileDialog::new().set_title(t("storage.pick_folder"));
                if let Some(dir) = start.filter(|d| d.is_dir()) {
                    dialog = dialog.set_directory(dir);
                }
                let _ = tx.send(dialog.pick_folder());
                ctx.request_repaint();
            });
        if spawned.is_ok() {
            self.folder = Some(rx);
        }
    }

    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    #[expect(clippy::unused_self, reason = "no folder dialog on the web or Android")]
    fn pick_folder(&mut self, _ctx: &egui::Context, _start: Option<&str>) {}

    fn poll_folder(&mut self) -> Option<PathBuf> {
        let rx = self.folder.as_ref()?;
        match rx.try_recv() {
            Ok(path) => {
                self.folder = None;
                path
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.folder = None;
                None
            }
        }
    }
}

fn muted(ui: &mut Ui, line: &str) {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(line)
            .size(crate::theme::scaled(text::CAPTION))
            .color(p.text_secondary),
    );
}

/// The Settings page.
pub(crate) fn storage_page(
    ui: &mut Ui,
    prefs: &mut AppPrefs,
    status: &StorageStatus,
    state: &State,
    page: &mut PageState,
    actions: &mut Vec<DialogAction>,
) {
    if !page.asked && status.report.is_none() && !status.busy {
        page.asked = true;
        actions.push(DialogAction::Storage(StorageJob::Scan));
    }
    if page.cleanup {
        cleanup(ui, status, state, page);
    } else {
        files(ui, &mut prefs.files, page);
        overview(ui, status, page, actions);
        history_limits(ui, &mut prefs.files, status, page, actions);
        #[cfg(not(target_arch = "wasm32"))]
        card(ui, t("export.title"), |ui| {
            muted(ui, t("export.open_hint"));
            if Button::secondary(t("export.open")).show(ui).clicked() {
                actions.push(DialogAction::Export);
            }
            // A phone has no backup of zalor's own to go to.
            if cfg!(not(target_os = "android"))
                && Button::text(t("export.to_backup")).show(ui).clicked()
            {
                actions.push(DialogAction::ShowPage(crate::dialogs::Page::Sync));
            }
        });
    }
    history_dialog(ui.ctx(), &mut prefs.files, status, page, actions);
    confirm_dialog(ui.ctx(), status, page, actions);
}

// ---- files -----------------------------------------------------------------------------------

fn files(ui: &mut Ui, files: &mut FilePrefs, page: &mut PageState) {
    if let Some(dir) = page.poll_folder() {
        files.save_dir = Some(dir.display().to_string());
    }
    card(ui, t("storage.save_in"), |ui| {
        let shown = files
            .save_dir
            .as_deref()
            .map_or_else(|| t("storage.default_folder").to_owned(), shorten);
        ui.add(egui::Label::new(shown).wrap());
        ui.horizontal_wrapped(|ui| {
            if Button::secondary(t("storage.change")).show(ui).clicked() {
                page.pick_folder(ui.ctx(), files.save_dir.as_deref());
            }
            if files.save_dir.is_some()
                && Button::secondary(t("storage.use_default"))
                    .show(ui)
                    .clicked()
            {
                files.save_dir = None;
            }
        });
        muted(ui, t("storage.save_in_hint"));
    });
    card(ui, t("storage.auto_title"), |ui| {
        let label = t("storage.auto_download");
        switch::setting(ui, &mut files.auto_download, label, None, true);
        let label = t("storage.auto_videos");
        let enabled = files.auto_download;
        switch::setting(ui, &mut files.auto_download_videos, label, None, enabled);
        ui.add_enabled_ui(enabled, |ui| {
            let label = t("storage.auto_max");
            section::setting(ui, label, None, size::BUTTON_MIN_WIDTH, |ui| {
                let options = AUTO_DOWNLOAD_SIZES_MB.map(|mb| (mb, format!("{mb} MB")));
                Dropdown::new("zalor-storage-auto-max", label).show(
                    ui,
                    &options,
                    &mut files.auto_download_max_mb,
                );
            });
        });
        muted(ui, t("storage.auto_hint"));
    });
    card(ui, t("storage.allowed_ext"), |ui| {
        muted(ui, t("storage.allowed_hint"));
        if files.trusted_extensions.is_empty() {
            muted(ui, t("storage.allowed_none"));
        }
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            for ext in &files.trusted_extensions {
                if Button::secondary(&format!(".{ext}  ×"))
                    .show(ui)
                    .on_hover_text(t("storage.allowed_remove"))
                    .clicked()
                {
                    remove = Some(ext.clone());
                }
            }
        });
        if let Some(ext) = remove {
            files.untrust(&ext);
        }
    });
}

fn size_label(mb: u32) -> String {
    match mb {
        0 => t("storage.history_all").to_owned(),
        mb if mb < 1024 => format!("{mb} MB"),
        mb => format!("{} GB", mb / 1024),
    }
}

fn age_label(days: u32) -> String {
    match days {
        0 => t("storage.history_all").to_owned(),
        365 => t("storage.history_year").to_owned(),
        d if d % 365 == 0 => tf("storage.history_years", &[("n", &(d / 365).to_string())]),
        d => tf("storage.history_days", &[("n", &d.to_string())]),
    }
}

/// Whether `new` keeps less than `old`; zero keeps everything.
fn stricter(new: u32, old: u32) -> bool {
    new != 0 && (old == 0 || new < old)
}

/// How much of the message history on this computer is kept.
fn history_limits(
    ui: &mut Ui,
    files: &mut FilePrefs,
    status: &StorageStatus,
    page: &mut PageState,
    actions: &mut Vec<DialogAction>,
) {
    let set = files.history_keep();
    let ask = status.report.as_ref().and_then(|r| r.history_ask);
    let mut new = set;
    let mut chosen = None;
    card(ui, t("storage.history_title"), |ui| {
        let label = t("storage.history_max");
        section::setting(ui, label, None, HISTORY_CONTROL, |ui| {
            let options = HISTORY_SIZES_MB.map(|mb| (mb, size_label(mb)));
            Dropdown::new("zalor-storage-history-size", label).show(ui, &options, &mut new.max_mb);
        });
        let label = t("storage.history_age");
        section::setting(ui, label, None, HISTORY_CONTROL, |ui| {
            let options = HISTORY_DAYS.map(|days| (days, age_label(days)));
            Dropdown::new("zalor-storage-history-age", label).show(ui, &options, &mut new.max_days);
        });
        muted(ui, t("storage.history_hint"));
        if let Some(ask) = ask {
            ui.add_space(space::S);
            chosen = history_ask(ui, ask, set);
        }
    });
    if new != set {
        // What the history was kept with, when that is not what Settings say.
        choose(files, page, actions, set, new);
    } else if let Some((from, to)) = chosen {
        choose(files, page, actions, from, to);
    }
}

/// The history and Settings disagree: says so, and returns the pair the user picked, as what
/// it would change from and to.
fn history_ask(
    ui: &mut Ui,
    ask: HistoryAsk,
    set: HistoryKeep,
) -> Option<(HistoryKeep, HistoryKeep)> {
    let both = |keep: HistoryKeep| {
        [
            ("size", size_label(keep.max_mb)),
            ("age", age_label(keep.max_days)),
        ]
    };
    let kept = match ask {
        HistoryAsk::Differs(kept) => {
            let [size, age] = both(kept);
            ui.label(tf(
                "storage.history_differs",
                &[(size.0, &size.1), (age.0, &age.1)],
            ));
            Some(kept)
        }
        HistoryAsk::Unknown => {
            ui.label(t("storage.history_unknown"));
            None
        }
    };
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        if Button::secondary(t("storage.history_use_shown"))
            .show(ui)
            .clicked()
        {
            picked = Some((kept.unwrap_or_default(), set));
        }
        if let Some(kept) = kept
            && Button::secondary(t("storage.history_use_kept"))
                .show(ui)
                .clicked()
        {
            picked = Some((kept, kept));
        }
    });
    picked
}

/// Takes the limits `to`, asking first when they keep less than `from`.
fn choose(
    files: &mut FilePrefs,
    page: &mut PageState,
    actions: &mut Vec<DialogAction>,
    from: HistoryKeep,
    to: HistoryKeep,
) {
    if stricter(to.max_mb, from.max_mb) || stricter(to.max_days, from.max_days) {
        page.confirm = Some(Confirm::History { from, to });
    } else {
        take_limits(files, actions, to);
    }
}

fn take_limits(files: &mut FilePrefs, actions: &mut Vec<DialogAction>, keep: HistoryKeep) {
    (files.history_max_mb, files.history_max_days) = (keep.max_mb, keep.max_days);
    actions.push(DialogAction::Storage(StorageJob::HistoryLimits(keep)));
}

/// What a smaller history limit will remove, before it applies.
fn history_dialog(
    ctx: &egui::Context,
    files: &mut FilePrefs,
    status: &StorageStatus,
    page: &mut PageState,
    actions: &mut Vec<DialogAction>,
) {
    let Some(Confirm::History { from, to }) = page.confirm else {
        return;
    };
    let mut body = Vec::new();
    if stricter(to.max_mb, from.max_mb) {
        let now = status.report.as_ref().map_or(0, |r| r.history);
        body.push(tf(
            "storage.history_confirm_size",
            &[
                ("now", &crate::locale_fmt::disk_size(now)),
                ("limit", &size_label(to.max_mb)),
            ],
        ));
    }
    if stricter(to.max_days, from.max_days) {
        body.push(tf(
            "storage.history_confirm_age",
            &[("age", &age_label(to.max_days))],
        ));
    }
    body.push(t("storage.history_confirm_note").to_owned());
    let (choice, ()) = ConfirmDialog::new(
        "zalor-storage-history-confirm",
        t("storage.history_confirm"),
        t("storage.history_apply"),
    )
    .width(420.0)
    .danger()
    .show(ctx, |ui| {
        for line in &body {
            ui.label(line);
        }
    });
    match choice {
        Some(Choice::Confirm) => {
            take_limits(files, actions, to);
            page.confirm = None;
        }
        Some(Choice::Cancel) => page.confirm = None,
        None => {}
    }
}

/// `…/last/two` for a long path.
fn shorten(path: &str) -> String {
    const MAX: usize = 48;
    if path.chars().count() <= MAX {
        return path.to_owned();
    }
    let tail: String = path
        .chars()
        .rev()
        .take(MAX - 1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

// ---- overview --------------------------------------------------------------------------------

fn overview(
    ui: &mut Ui,
    status: &StorageStatus,
    page: &mut PageState,
    actions: &mut Vec<DialogAction>,
) {
    card(ui, t("storage.data"), |ui| {
        ui.horizontal_wrapped(|ui| {
            match (&status.report, status.busy) {
                (_, true) => {
                    ui.add(egui::Spinner::new());
                    ui.label(t("storage.calculating"));
                }
                (Some(r), false) => {
                    ui.label(
                        RichText::new(crate::locale_fmt::disk_size(r.total()))
                            .font(theme::semibold(text::HEADLINE)),
                    );
                    muted(ui, &tf("storage.updated", &[("time", &clock(r.at_ms))]));
                }
                (None, false) => {}
            }
            if Button::secondary(t("storage.refresh"))
                .enabled(!status.busy)
                .show(ui)
                .clicked()
            {
                actions.push(DialogAction::Storage(StorageJob::Scan));
            }
        });
        outcome_line(ui, status);
        let Some(report) = &status.report else { return };
        if let Some(disk) = report.disk {
            muted(
                ui,
                &tf(
                    "storage.disk",
                    &[
                        ("free", &crate::locale_fmt::disk_size(disk.free)),
                        ("total", &crate::locale_fmt::disk_size(disk.total)),
                        ("used", &percent(report.total(), disk.total)),
                    ],
                ),
            );
            if disk.is_low() {
                ui.horizontal_wrapped(|ui| {
                    crate::components::note::error(ui, t("storage.disk_low"));
                    if Button::secondary(t("storage.free_up")).show(ui).clicked() {
                        page.cleanup = true;
                    }
                });
            }
        }
        ui.add_space(space::S);
        row(
            ui,
            t("storage.chat_data"),
            t("storage.chat_data_desc"),
            report.chat_data,
            Some((t("storage.review"), !status.busy)),
            || page.cleanup = true,
        );
        row(
            ui,
            t("storage.saved"),
            t("storage.saved_desc"),
            report.saved_files,
            None,
            || {},
        );
        // Data is deleted by kind in one place: Settings, Privacy.
        let mut to_privacy = false;
        row(
            ui,
            t("storage.cache"),
            t("storage.cache_desc"),
            report.cache,
            Some((t("storage.delete_in_privacy"), true)),
            || to_privacy = true,
        );
        if to_privacy {
            crate::settings_search::jump(ui.ctx(), t("hub.data"));
            actions.push(DialogAction::ShowPage(crate::dialogs::Page::Privacy));
        }
        for (title, desc, bytes) in [
            ("storage.history", "storage.history_desc", report.history),
            ("storage.system", "storage.system_desc", report.system),
        ] {
            row(ui, t(title), t(desc), bytes, None, || {});
        }
        if report.other_account_count > 0 || report.other_accounts > 0 {
            row(
                ui,
                t("storage.others"),
                t("storage.others_desc"),
                report.other_accounts,
                Some((
                    t("storage.remove_data"),
                    !status.busy && report.other_accounts > 0,
                )),
                || page.confirm = Some(Confirm::OtherAccounts),
            );
        }
    });
}

fn row(
    ui: &mut Ui,
    title: &str,
    desc: &str,
    bytes: u64,
    button: Option<(&str, bool)>,
    on_click: impl FnOnce(),
) {
    section::setting(ui, title, Some(desc), ROW_CONTROL, |ui| {
        if let Some((label, enabled)) = button
            && Button::secondary(label).enabled(enabled).show(ui).clicked()
        {
            on_click();
        }
        ui.label(crate::locale_fmt::disk_size(bytes));
    });
    ui.add_space(space::XS);
}

/// About what a button and a size at the right of an overview row take.
const ROW_CONTROL: f32 = 230.0;
/// Wide enough for "Everything".
const HISTORY_CONTROL: f32 = 120.0;

/// `part` of `whole` as "3.2%".
fn percent(part: u64, whole: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "a display figure")]
    let share = part as f64 * 100.0 / whole.max(1) as f64;
    format!("{}%", crate::locale_fmt::decimal(share, 1))
}

fn clock(at_ms: u64) -> String {
    i64::try_from(at_ms)
        .ok()
        .and_then(|ms| Local.timestamp_millis_opt(ms).single())
        .map_or_else(String::new, |t| crate::locale_fmt::clock_date(&t))
}

pub(crate) fn outcome_line(ui: &mut Ui, status: &StorageStatus) {
    let p = theme::palette(ui);
    match &status.outcome {
        Some(StorageOutcome::Cleared { job, bytes }) => {
            let key = match job {
                StorageJobKind::Cache => "storage.cache_cleared",
                StorageJobKind::Conversations => "storage.data_deleted",
                StorageJobKind::OtherAccounts => "storage.others_removed",
                StorageJobKind::History => "storage.history_deleted",
            };
            ui.label(
                RichText::new(tf(key, &[("size", &crate::locale_fmt::disk_size(*bytes))]))
                    .color(p.primary),
            );
        }
        Some(StorageOutcome::StartedOver) => {
            crate::components::note::muted(ui, t("hub.started_over"));
        }
        Some(StorageOutcome::HistoryInUse) => {
            crate::components::note::error(ui, t("storage.history_in_use"));
        }
        Some(StorageOutcome::Partly {
            removed,
            left,
            detail,
        }) => {
            let words = tf(
                "gal.removed_partly",
                &[
                    ("n", &removed.to_string()),
                    ("m", &left.0.len().to_string()),
                ],
            );
            crate::components::note::error(ui, words).on_hover_text(detail);
        }
        Some(StorageOutcome::Failed { job, detail }) => {
            let key = match job {
                StorageJobKind::OtherAccounts => "storage.others_failed",
                _ => "storage.clear_failed",
            };
            crate::components::note::error(ui, t(key)).on_hover_text(detail);
        }
        None => {}
    }
}

// ---- review and clean up ---------------------------------------------------------------------

fn conv_name(state: &State, conv: &ConvId) -> String {
    state
        .conversation(conv)
        .map_or_else(|| conv.as_str().to_owned(), |c| c.name.clone())
}

#[expect(clippy::too_many_lines, reason = "one row for each figure")]
fn cleanup(ui: &mut Ui, status: &StorageStatus, state: &State, page: &mut PageState) {
    let Some(report) = &status.report else {
        page.cleanup = false;
        return;
    };
    page.view.retain_known(report);
    let back = format!("‹  {}", t("storage.back"));
    if Button::text(&back).show(ui).clicked() {
        page.cleanup = false;
        return;
    }
    outcome_line(ui, status);
    card(ui, t("storage.chat_data"), |ui| {
        muted(ui, t("storage.chatdata_desc"));
        let ways = [(false, t("storage.by_chat")), (true, t("storage.by_item"))];
        tabs::show(ui, "storage-by", &ways, &mut page.by_item);
        ui.horizontal_wrapped(|ui| {
            for media in MediaType::ALL {
                let on = page.view.includes(media);
                let id = Id::NULL.with(("storage-media", media_label(media)));
                if Checkbox::new(id, on, media_label(media)).show(ui).clicked() {
                    page.view.set_includes(media, !on);
                }
            }
        });
        if page.by_item {
            item_list(ui, status, state, page, report);
            return;
        }
        let filters = ConvFilter::ALL.map(|f| (f, filter_label(f)));
        ui.horizontal_wrapped(|ui| {
            Dropdown::new("zalor-storage-filter", t("storage.chat_data")).show(
                ui,
                &filters,
                &mut page.view.filter,
            );
            // Its own line where little is left beside the dropdown.
            if ui.available_width() < SEARCH_MIN {
                ui.end_row();
            }
            TextField::search("zalor-storage-search", &mut page.view.query)
                .hint(t("storage.search"))
                .style(FieldStyle::Filled)
                .show(ui);
        });
        let shown = page
            .view
            .visible(report, |c| conv_name(state, c), |c| state.is_hidden(c));
        muted(
            ui,
            &tf("storage.conversations", &[("n", &shown.len().to_string())]),
        );
        if shown.is_empty() {
            muted(ui, t("storage.cleanup_empty"));
        }
        let all = !shown.is_empty() && shown.iter().all(|c| page.view.is_selected(&c.conv));
        if !shown.is_empty()
            && Checkbox::new(Id::NULL.with("storage-all"), all, t("storage.select_all"))
                .show_row(ui, None)
                .clicked()
        {
            page.view.toggle_all(&shown);
        }
        let scrolled = egui::ScrollArea::vertical()
            .id_salt("zalor-storage-convs")
            .max_height(list_height(ui))
            .show(ui, |ui| {
                for usage in &shown {
                    let on = page.view.is_selected(&usage.conv);
                    let id = Id::NULL.with(("storage-conv", usage.conv.as_str()));
                    let bytes = crate::locale_fmt::disk_size(page.view.bytes_of(usage));
                    if Checkbox::new(id, on, &conv_name(state, &usage.conv))
                        .show_row(ui, Some(&bytes))
                        .clicked()
                    {
                        page.view.toggle(&usage.conv);
                    }
                }
            });
        finger_scroll(ui, &scrolled);
    });
    if page.by_item {
        return;
    }
    let picked = page.view.selected_bytes(report);
    let any = !page.view.selected().is_empty();
    ui.horizontal_wrapped(|ui| {
        let label = if any {
            format!(
                "{} ({})",
                t("storage.delete_data"),
                crate::locale_fmt::disk_size(picked)
            )
        } else {
            t("storage.delete_data").to_owned()
        };
        if Button::danger(&label)
            .enabled(any && !status.busy)
            .show(ui)
            .clicked()
        {
            page.confirm = Some(Confirm::Conversations);
        }
        muted(ui, t("storage.delete_note"));
    });
}

fn media_label(media: MediaType) -> &'static str {
    t(match media {
        MediaType::Photos => "storage.photos",
        MediaType::Videos => "storage.videos",
        MediaType::Files => "storage.files",
        MediaType::Voice => "storage.voice",
    })
}

/// The tallest the clean-up lists get; less in a short window.
fn list_height(ui: &Ui) -> f32 {
    (ui.ctx().content_rect().height() / 2.0).min(320.0)
}

/// The least width the search box keeps beside the filter.
const SEARCH_MIN: f32 = 180.0;

/// The most rows the item list draws.
const ITEM_ROWS: usize = 200;

/// Single files, largest first: "larger than" limit, search, tick, delete.
fn item_list(
    ui: &mut Ui,
    status: &StorageStatus,
    state: &State,
    page: &mut PageState,
    report: &StorageReport,
) {
    let label = t("storage.larger_than");
    section::setting(ui, label, None, size::BUTTON_MIN_WIDTH, |ui| {
        let sizes = ITEM_SIZES_MB.map(|mb| {
            let size = if mb == 0 {
                t("storage.filter_all").to_owned()
            } else {
                format!("{mb} MB")
            };
            (mb, size)
        });
        Dropdown::new("zalor-storage-larger", label).show(ui, &sizes, &mut page.view.min_mb);
    });
    TextField::search("zalor-storage-item-search", &mut page.view.query)
        .hint(t("storage.search"))
        .style(FieldStyle::Filled)
        .show(ui);
    let mut shown = page
        .view
        .items(report, |c| conv_name(state, c), |c| state.is_hidden(c));
    shown.truncate(ITEM_ROWS);
    if shown.is_empty() {
        muted(ui, t("storage.cleanup_empty"));
    }
    let scrolled = egui::ScrollArea::vertical()
        .id_salt("zalor-storage-items")
        .max_height(list_height(ui))
        .show(ui, |ui| {
            for item in &shown {
                let on = page.view.is_ticked(&item.url);
                let id = Id::NULL.with(("storage-item", &item.url));
                let detail = format!(
                    "{} · {}",
                    conv_name(state, &item.conv),
                    crate::locale_fmt::disk_size(item.size)
                );
                if Checkbox::new(id, on, &shorten(&item.name))
                    .show_row(ui, Some(&detail))
                    .clicked()
                {
                    page.view.tick(&item.url, !on);
                }
            }
        });
    finger_scroll(ui, &scrolled);
    let (urls, bytes) = page.view.ticked_in(&shown);
    ui.horizontal_wrapped(|ui| {
        let label = if urls.is_empty() {
            t("storage.delete_data").to_owned()
        } else {
            format!(
                "{} ({})",
                t("storage.delete_data"),
                crate::locale_fmt::disk_size(bytes)
            )
        };
        if Button::danger(&label)
            .enabled(!urls.is_empty() && !status.busy)
            .show(ui)
            .clicked()
        {
            page.items = urls;
            page.items_bytes = bytes;
            page.confirm = Some(Confirm::Items);
        }
        muted(ui, t("storage.delete_note"));
    });
}

fn filter_label(f: ConvFilter) -> &'static str {
    match f {
        ConvFilter::All => t("storage.filter_all"),
        ConvFilter::People => t("storage.filter_people"),
        ConvFilter::Groups => t("storage.filter_groups"),
        ConvFilter::Official => t("storage.filter_official"),
    }
}

// ---- confirmations ---------------------------------------------------------------------------

fn confirm_dialog(
    ctx: &egui::Context,
    status: &StorageStatus,
    page: &mut PageState,
    actions: &mut Vec<DialogAction>,
) {
    let Some(which) = page.confirm else { return };
    // Asked by [`history_dialog`].
    if matches!(which, Confirm::History { .. }) {
        return;
    }
    let Some(report) = &status.report else {
        page.confirm = None;
        return;
    };
    let (title, button, body) = match which {
        Confirm::Items => (
            t("storage.delete_data"),
            t("common.delete"),
            vec![
                tf(
                    "storage.items_confirm",
                    &[
                        ("size", &crate::locale_fmt::disk_size(page.items_bytes)),
                        ("n", &page.items.len().to_string()),
                    ],
                ),
                t("storage.delete_note").to_owned(),
            ],
        ),
        _ => confirm_text(which, report, &page.view),
    };
    let (choice, ()) = ConfirmDialog::new("zalor-storage-confirm", title, button)
        .width(420.0)
        .danger()
        .show(ctx, |ui| {
            for line in &body {
                ui.label(line);
            }
        });
    match choice {
        Some(Choice::Confirm) => {
            page.confirm = None;
            let job = match which {
                Confirm::OtherAccounts => StorageJob::ClearOtherAccounts,
                Confirm::Conversations => StorageJob::ClearConversations {
                    convs: page.view.selected().to_vec(),
                    types: page.view.types(),
                },
                Confirm::Items => StorageJob::DeleteItems(std::mem::take(&mut page.items)),
                Confirm::History { .. } => return,
            };
            actions.push(DialogAction::Storage(job));
        }
        Some(Choice::Cancel) => page.confirm = None,
        None => {}
    }
}

/// The title, the confirm button and the lines of a confirmation.
fn confirm_text(
    which: Confirm,
    report: &StorageReport,
    view: &CleanupView,
) -> (&'static str, &'static str, Vec<String>) {
    match which {
        Confirm::History { .. } => unreachable!("asked by history_dialog"),
        Confirm::OtherAccounts => (
            t("storage.others_title"),
            t("storage.remove_data"),
            vec![
                tf(
                    "storage.others_confirm",
                    &[
                        ("size", &crate::locale_fmt::disk_size(report.other_accounts)),
                        ("n", &report.other_account_count.to_string()),
                    ],
                ),
                t("storage.others_caution").to_owned(),
            ],
        ),
        Confirm::Conversations | Confirm::Items => (
            t("storage.delete_data"),
            t("common.delete"),
            vec![
                tf(
                    "storage.delete_confirm",
                    &[
                        (
                            "size",
                            &crate::locale_fmt::disk_size(view.selected_bytes(report)),
                        ),
                        ("n", &view.selected().len().to_string()),
                    ],
                ),
                t("storage.delete_note").to_owned(),
            ],
        ),
    }
}

// ---- the open-file check ---------------------------------------------------------------------

/// Asks before a file with an unusual extension is opened (`WHITE_LIST_MODAL`): "File x might
/// have unsafe contents, would you like to open this file?", with an "Always open files that
/// have extension: ..." box.
#[derive(Default)]
pub(crate) struct OpenGate {
    pending: Option<Pending>,
}

struct Pending {
    url: String,
    name: String,
    ext: String,
    always: bool,
}

impl OpenGate {
    /// Whether `name` opens right away. Otherwise the question is held until [`Self::show`]
    /// is answered.
    pub(crate) fn allows(&mut self, files: &FilePrefs, url: &str, name: &str) -> bool {
        match files.open_check(name) {
            OpenCheck::Open => true,
            OpenCheck::Confirm { ext } => {
                self.pending = Some(Pending {
                    url: url.to_owned(),
                    name: zalor_model::storage::disk_name(name),
                    ext,
                    always: false,
                });
                false
            }
        }
    }

    /// Draws the question. Returns the file to open once the user agrees.
    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        files: &mut FilePrefs,
        state: &zalor_model::State,
    ) -> Option<(String, String)> {
        let pending = self.pending.as_mut()?;
        let sender = sender_of(state, &pending.url);
        let title = t("storage.open_title");
        let (choice, ()) = ConfirmDialog::new("zalor-open-file", title, t("storage.open_btn"))
            .width(413.0)
            .show(ctx, |ui| {
                for line in question(&pending.name, &pending.ext, sender.as_deref()) {
                    ui.label(line);
                }
                // Files without an extension have nothing in common to trust.
                if pending.ext.is_empty() {
                    return;
                }
                let label = tf("storage.open_always", &[("ext", &pending.ext)]);
                if Checkbox::new(Id::NULL.with("open-always"), pending.always, &label)
                    .show_row(ui, None)
                    .clicked()
                {
                    pending.always = !pending.always;
                }
            });
        self.decide(choice.map(|c| c == Choice::Confirm), files)
    }

    /// What the answer means: agreeing opens the file (and trusts the extension when ticked);
    /// declining or closing forgets the question.
    fn decide(&mut self, answer: Option<bool>, files: &mut FilePrefs) -> Option<(String, String)> {
        match answer {
            Some(true) => {
                let p = self.pending.take()?;
                if p.always {
                    files.trust(&p.ext);
                }
                Some((p.url, p.name))
            }
            Some(false) => {
                self.pending = None;
                None
            }
            None => None,
        }
    }
}

/// What the question says: the file's name, what kind its ending makes it, and who sent it
/// when a loaded message tells.
fn question(name: &str, ext: &str, sender: Option<&str>) -> Vec<String> {
    let name = zalor_model::storage::shown_name(name);
    let mut lines = vec![tf("storage.open_msg", &[("name", &name)])];
    lines.push(if ext.is_empty() {
        t("sec_file.no_ext").to_owned()
    } else {
        tf("sec_file.ext", &[("ext", ext)])
    });
    if let Some(sender) = sender {
        let sender = zalor_model::storage::shown_name(sender);
        lines.push(tf("sec_file.from", &[("name", &sender)]));
    }
    lines
}

/// The name of whoever sent the file at `url` into the open chat.
fn sender_of(state: &zalor_model::State, url: &str) -> Option<String> {
    let message = state
        .messages(state.active()?)?
        .iter()
        .find(|m| match &m.body {
            zalor_model::MessageBody::Attachment(a) => a.url.as_deref() == Some(url),
            _ => false,
        })?;
    Some(state.display_name(&message.sender).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(shorten("/home/a"), "/home/a");
        let long = format!("/{}/end", "x".repeat(80));
        let s = shorten(&long);
        assert!(s.starts_with('…') && s.ends_with("/end"));
        assert_eq!(s.chars().count(), 48);
    }

    #[test]
    fn the_gate_lets_documents_through_and_holds_the_rest() {
        let mut gate = OpenGate::default();
        let mut files = FilePrefs::default();
        assert!(gate.allows(&files, "u", "a.pdf"));
        assert!(gate.pending.is_none());
        assert!(!gate.allows(&files, "u", "tool.AppImage"));
        assert_eq!(gate.pending.as_ref().unwrap().ext, "appimage");
        files.trust("appimage");
        assert!(gate.allows(&files, "u", "tool.AppImage"));
    }

    #[test]
    fn agreeing_opens_and_always_trusts_the_extension() {
        let mut gate = OpenGate::default();
        let mut files = FilePrefs::default();
        assert!(!gate.allows(&files, "https://u/1", "a.run"));
        assert_eq!(gate.decide(None, &mut files), None);
        assert!(gate.pending.is_some(), "no answer yet");
        assert_eq!(gate.decide(Some(false), &mut files), None);
        assert!(gate.pending.is_none());

        assert!(!gate.allows(&files, "https://u/1", "a.run"));
        assert_eq!(
            gate.decide(Some(true), &mut files),
            Some(("https://u/1".into(), "a.run".into()))
        );
        assert!(
            files.trusted_extensions.is_empty(),
            "the box was not ticked"
        );

        assert!(!gate.allows(&files, "https://u/2", "b.run"));
        gate.pending.as_mut().unwrap().always = true;
        assert!(gate.decide(Some(true), &mut files).is_some());
        assert_eq!(files.trusted_extensions, ["run"]);
        assert!(gate.allows(&files, "https://u/3", "c.run"), "asked no more");

        assert!(!gate.allows(&FilePrefs::default(), "https://u/4", "d.sh"));
        assert_eq!(gate.decide(Some(false), &mut files), None);
        assert!(gate.pending.is_none(), "closing forgets it");
    }

    #[test]
    fn confirmations_name_sizes_and_counts() {
        let report = StorageReport {
            other_accounts: 1024,
            other_account_count: 2,
            ..StorageReport::default()
        };
        let view = CleanupView::default();
        let (_, _, lines) = confirm_text(Confirm::OtherAccounts, &report, &view);
        assert!(
            lines[0].contains("1.0 KB") && lines[0].contains('2'),
            "{lines:?}"
        );
    }

    /// The texts one frame of `draw` paints.
    fn painted(mut draw: impl FnMut(&egui::Context)) -> String {
        crate::i18n::set_language(crate::i18n::Lang::En);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut shown = String::new();
        // A modal measures itself in its first frames.
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 800.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| draw(ui.ctx()));
            output.textures_delta.clear();
            shown.clear();
            for clipped in &output.shapes {
                if let egui::Shape::Text(text) = &clipped.shape {
                    shown.push_str(&text.galley.job.text);
                    shown.push('\n');
                }
            }
        }
        shown
    }

    #[test]
    fn the_question_names_the_file_its_ending_and_its_sender() {
        let mut state = zalor_model::State::default();
        let conv = zalor_model::ConvId::new("u:lan");
        state.apply(zalor_model::ClientEvent::ConversationsLoaded(vec![
            zalor_model::Conversation::new(
                conv.clone(),
                zalor_model::ConversationKind::Group { member_count: 3 },
                "Group",
            ),
        ]));
        let _ = state.open_conversation(&conv);
        state.apply(zalor_model::ClientEvent::MessageReceived {
            conv,
            message: zalor_model::IncomingMessage {
                server_id: zalor_model::MsgId::new("1"),
                local_id: None,
                sender: zalor_model::UserId::new("Lan\u{202e}"),
                ts: zalor_model::Timestamp(1),
                body: zalor_model::MessageBody::Attachment(zalor_model::Attachment {
                    url: Some("https://u/1".to_owned()),
                    ..Default::default()
                }),
                reactions: zalor_model::Reactions::default(),
            },
        });
        let mut files = FilePrefs::default();
        let mut gate = OpenGate::default();
        assert!(!gate.allows(&files, "https://u/1", "a.jpg     .exe"));
        let shown = painted(|ctx| {
            let _ = gate.show(ctx, &mut files, &state);
        });
        assert!(shown.contains("a.jpg .exe"), "{shown}");
        assert!(shown.contains("Kind of file: .exe"), "{shown}");
        assert!(shown.contains("Sent by Lan_"), "{shown}");
        // Without an extension there is nothing to trust for later.
        assert!(!gate.allows(&files, "https://u/2", "README"));
        let shown = painted(|ctx| {
            let _ = gate.show(ctx, &mut files, &state);
        });
        assert!(shown.contains("No extension"), "{shown}");
        assert!(!shown.contains("Always open"), "{shown}");
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_history_limit_question_fits() {
        let mut files = FilePrefs::default();
        let status = StorageStatus::default();
        let mut page = PageState {
            confirm: Some(Confirm::History {
                from: HistoryKeep::default(),
                to: HistoryKeep::default(),
            }),
            ..PageState::default()
        };
        fits_a_finger("zalor-storage-history-confirm", |ui| {
            history_dialog(ui.ctx(), &mut files, &status, &mut page, &mut Vec::new());
        });
    }

    #[test]
    fn the_clean_up_question_fits() {
        let status = StorageStatus {
            report: Some(zalor_model::storage::StorageReport::default()),
            ..StorageStatus::default()
        };
        let mut page = PageState {
            confirm: Some(Confirm::Items),
            items: vec!["a".into()],
            items_bytes: 5 * 1024 * 1024,
            ..PageState::default()
        };
        fits_a_finger("zalor-storage-confirm", |ui| {
            confirm_dialog(ui.ctx(), &status, &mut page, &mut Vec::new());
        });
    }

    #[test]
    fn opening_a_file_fits() {
        let mut files = FilePrefs::default();
        let mut gate = OpenGate {
            pending: Some(Pending {
                url: "https://example.com/a".into(),
                name: "một-tên-tệp-rất-dài-không-có-dấu-cách-nào-cả.pdf".into(),
                ext: "pdf".into(),
                always: false,
            }),
        };
        let state = zalor_model::State::default();
        fits_a_finger("zalor-open-file", |ui| {
            gate.show(ui.ctx(), &mut files, &state);
        });
    }
}
