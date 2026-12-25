//! The parts of Settings, Privacy around Zalo's own settings: the overview at the top, the
//! devices, what leaves this device ([`crate::settings::outside`]) and the data kept on it.

use std::sync::Arc;

use egui::{RichText, Ui};
use zalor_model::{State, Timestamp};

use crate::app_prefs::AppPrefs;
use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::loading;
use crate::components::section::{self, card};
use crate::dialogs::{DialogAction, Page};
use crate::i18n::{t, tf};
use crate::settings::outside;
use crate::storage_job::{StorageJob, StorageStatus};
use crate::theme;
use crate::tokens::{size, space, text};

/// A kind of data on this device that can be deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    History,
    Downloads,
    Pictures,
    Reports,
}

impl Kind {
    /// The label of its row, and what the question says will happen.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::History => ("hub.data_history", "hub.confirm_history"),
            Self::Downloads => ("hub.data_downloads", "hub.confirm_downloads"),
            Self::Pictures => ("hub.data_pictures", "hub.confirm_pictures"),
            Self::Reports => ("hub.data_reports", "hub.confirm_reports"),
        }
    }

    /// The job that deletes it; `None` for what the page deletes itself.
    fn job(self) -> Option<StorageJob> {
        match self {
            Self::History => Some(StorageJob::ClearHistory),
            Self::Downloads => Some(StorageJob::ClearDownloads),
            Self::Pictures => Some(StorageJob::ClearCache),
            Self::Reports => None,
        }
    }
}

/// What the data card remembers between frames.
#[derive(Default)]
pub(crate) struct DataState {
    /// The frame the card was last drawn in, once the sizes were asked for. A gap means the
    /// page was opened again, and they are measured anew.
    drawn: Option<u64>,
    confirm: Option<Kind>,
    /// The question about starting over without a lost key is open.
    start_over: bool,
}

fn words(ui: &mut Ui, line: &str) {
    ui.add(egui::Label::new(line).wrap());
}

fn muted(ui: &mut Ui, line: &str) {
    let color = theme::palette(ui).text_secondary;
    let line = RichText::new(line)
        .size(crate::theme::scaled(text::CAPTION))
        .color(color);
    ui.add(egui::Label::new(line).wrap());
}

fn heading(ui: &mut Ui, label: &str) {
    let color = theme::palette(ui).text;
    let line = RichText::new(label)
        .font(theme::semibold(text::BODY))
        .color(color);
    let response = ui.add(egui::Label::new(line).wrap());
    crate::settings_search::scroll_here(ui.ctx(), label, &response);
}

/// Goes to the setting titled `label`, on this page or another.
fn go_to(ui: &Ui, label: &'static str, page: Page, actions: &mut Vec<DialogAction>) {
    crate::settings_search::jump(ui.ctx(), t(label));
    // Also for this page: the jump then lasts into the next frame, for a setting drawn above.
    actions.push(DialogAction::ShowPage(page));
}

// ---- overview --------------------------------------------------------------------------------

/// App lock, encryption keys, backups and what is kept here, each with its state.
pub(crate) fn overview(
    ui: &mut Ui,
    state: &State,
    prefs: &AppPrefs,
    actions: &mut Vec<DialogAction>,
) {
    card(ui, t("hub.overview"), |ui| {
        app_lock(ui, state, prefs);
        ui.separator();
        keys(ui, state);
        ui.separator();
        backups(ui, actions);
        ui.separator();
        stored(ui, prefs, actions);
    });
}

fn app_lock(ui: &mut Ui, state: &State, prefs: &AppPrefs) {
    heading(ui, t("hub.app_lock"));
    let Some(account) = state.account() else {
        return;
    };
    let on = prefs.app_lock.get(account.user_id.as_str()).is_some();
    words(ui, t(if on { "hub.lock_on" } else { "hub.lock_off" }));
    let label = if on {
        "hub.lock_change"
    } else {
        "hub.lock_set"
    };
    if Button::secondary(t(label)).show(ui).clicked() {
        crate::app_lock_ui::request(ui.ctx(), crate::app_lock_ui::Request::Manage);
    }
}

/// What the overview says about encrypted chats.
fn keys_line(summary: Option<(usize, usize)>) -> String {
    match summary {
        None => t("hub.keys_unknown").to_owned(),
        Some((0, _)) => t("hub.keys_none").to_owned(),
        Some((n, 0)) => tf("hub.keys_ready", &[("n", &n.to_string())]),
        Some((n, waiting)) => tf(
            "hub.keys_waiting",
            &[("n", &n.to_string()), ("waiting", &waiting.to_string())],
        ),
    }
}

fn keys(ui: &mut Ui, state: &State) {
    heading(ui, t("hub.keys"));
    words(ui, &keys_line(state.e2ee_summary()));
    muted(ui, t("hub.keys_how"));
}

fn backups(ui: &mut Ui, actions: &mut Vec<DialogAction>) {
    heading(ui, t("hub.backups"));
    let line = match crate::settings::auto_backup::current() {
        None => t("hub.backup_manual").to_owned(),
        Some(view) if !view.schedule.enabled => t("hub.backup_off").to_owned(),
        Some(view) => match view.last {
            None => t("hub.backup_on").to_owned(),
            Some((outcome, _)) if outcome.failed() => t("hub.backup_failed").to_owned(),
            Some((_, at)) => {
                let date = crate::time_fmt::local_date(Timestamp(at))
                    .map(|d| crate::locale_fmt::date(&d))
                    .unwrap_or_default();
                tf("hub.backup_last", &[("date", &date)])
            }
        },
    };
    words(ui, &line);
    if Button::secondary(t("hub.backup_open")).show(ui).clicked() {
        actions.push(DialogAction::ShowPage(Page::Sync));
    }
}

fn stored(ui: &mut Ui, prefs: &AppPrefs, actions: &mut Vec<DialogAction>) {
    let phone = cfg!(target_os = "android");
    heading(ui, t("hub.stored"));
    words(
        ui,
        t(if cfg!(target_arch = "wasm32") {
            "hub.stored_web"
        } else if phone {
            "hub.stored_phone"
        } else {
            "hub.stored_desktop"
        }),
    );
    muted(
        ui,
        crate::settings_ui::login_status(prefs.login_storage, phone),
    );
    muted(ui, t("hub.stored_keys"));
    if Button::secondary(t("hub.stored_open")).show(ui).clicked() {
        go_to(ui, "hub.data", Page::Privacy, actions);
    }
}

// ---- devices ---------------------------------------------------------------------------------

/// zalor has no call that lists or signs out the account's devices (docs/parity.md), so the
/// card says where to do it.
pub(crate) fn devices(ui: &mut Ui) {
    card(ui, t("hub.devices"), |ui| {
        words(ui, t("hub.devices_desc"));
    });
}

// ---- what leaves -----------------------------------------------------------------------------

pub(crate) fn leaves(
    ui: &mut Ui,
    state: &State,
    prefs: &mut AppPrefs,
    updater: bool,
    actions: &mut Vec<DialogAction>,
) {
    card(ui, t("leaves.title"), |ui| {
        let shown = outside::LIST
            .iter()
            .filter(|e| updater || e.title != outside::UPDATES);
        for (n, entry) in shown.enumerate() {
            if n > 0 {
                ui.separator();
            }
            heading(ui, t(entry.title));
            muted(ui, t(entry.body));
            if let Some((label, page)) = entry.setting {
                let open = tf("leaves.open_setting", &[("name", t(label))]);
                if Button::text(&open).show(ui).clicked() {
                    go_to(ui, label, page, actions);
                }
            }
            if entry.title == outside::TRANSLATION
                && state.account().is_some()
                && !prefs.translate_allowed.is_empty()
            {
                let n = prefs.translate_allowed.len().to_string();
                muted(ui, &tf("leaves.translate_allowed", &[("n", &n)]));
                if Button::secondary(t("leaves.translate_forget"))
                    .show(ui)
                    .clicked()
                {
                    Arc::make_mut(&mut prefs.translate_allowed).clear();
                }
            }
        }
    });
}

// ---- data on this device ---------------------------------------------------------------------

/// Sizes by kind, deletion by kind, and what signing out does.
pub(crate) fn data(
    ui: &mut Ui,
    state: &State,
    status: &StorageStatus,
    page: &mut DataState,
    actions: &mut Vec<DialogAction>,
) {
    let account = state.account().is_some();
    let frame = ui.ctx().cumulative_frame_nr();
    if page.drawn.is_some_and(|at| at + 1 >= frame) {
        page.drawn = Some(frame);
    } else if account && !status.busy {
        page.drawn = Some(frame);
        actions.push(DialogAction::Storage(StorageJob::Scan));
    }
    card(ui, t("hub.data"), |ui| {
        if let Some(at_rest) = state.at_rest() {
            let words = match at_rest {
                zalor_model::AtRest::Encrypted => "hub.at_rest_on",
                zalor_model::AtRest::Off => "hub.at_rest_off",
                zalor_model::AtRest::ChangingOver => "hub.at_rest_changing",
                zalor_model::AtRest::NoStore => "hub.at_rest_no_store",
                zalor_model::AtRest::Locked => "hub.at_rest_locked",
            };
            crate::components::note::muted(ui, t(words));
            // Only for a key that is gone: the question says so.
            if at_rest == zalor_model::AtRest::Locked
                && account
                && Button::secondary(t("hub.start_over"))
                    .enabled(!status.busy)
                    .show(ui)
                    .clicked()
            {
                page.start_over = true;
            }
        }
        let report = status.report.as_ref();
        for (kind, bytes) in [
            (
                Kind::History,
                report.map(|r| r.history_messages + r.history_synced),
            ),
            (Kind::Downloads, report.map(|r| r.chat_data)),
            (Kind::Pictures, report.map(|r| r.cache)),
            (Kind::Reports, crate::diagnostics::size()),
        ] {
            let label = t(kind.words().0);
            let size = match bytes {
                None => t("hub.size_unknown").to_owned(),
                Some(0) => t("hub.size_empty").to_owned(),
                Some(n) => crate::locale_fmt::disk_size(n),
            };
            let free = account && !status.busy && bytes.is_some_and(|b| b > 0);
            section::setting(ui, label, Some(&size), size::BUTTON_MIN_WIDTH, |ui| {
                let delete = Button::secondary(t("common.delete")).enabled(free);
                let delete = delete.show(ui);
                crate::settings_search::scroll_here(ui.ctx(), label, &delete);
                if delete.clicked() {
                    page.confirm = Some(kind);
                }
            });
        }
        if status.busy {
            loading::show(ui, Some(t("hub.working")));
        }
        crate::storage_ui::outcome_line(ui, status);
        heading(ui, t("hub.data_exports"));
        muted(ui, t("hub.exports_desc"));
        if Button::text(t("hub.data_more")).show(ui).clicked() {
            actions.push(DialogAction::ShowPage(Page::Storage));
        }
        ui.separator();
        heading(ui, t("hub.sign_out"));
        words(ui, t("hub.sign_out_removes"));
        ui.add_space(space::XS);
        words(ui, t("hub.sign_out_keeps"));
    });
    confirm(ui.ctx(), page, actions);
    confirm_start_over(ui.ctx(), page, actions);
}

fn confirm_start_over(ctx: &egui::Context, page: &mut DataState, actions: &mut Vec<DialogAction>) {
    if !page.start_over {
        return;
    }
    let (choice, ()) = ConfirmDialog::new(
        "zalor-privacy-start-over",
        t("hub.start_over_title"),
        t("hub.start_over_yes"),
    )
    .width(420.0)
    .danger()
    .show(ctx, |ui| words(ui, t("hub.start_over_body")));
    match choice {
        Some(Choice::Confirm) => {
            actions.push(DialogAction::Storage(StorageJob::StartOver));
            page.start_over = false;
        }
        Some(Choice::Cancel) => page.start_over = false,
        None => {}
    }
}

fn confirm(ctx: &egui::Context, page: &mut DataState, actions: &mut Vec<DialogAction>) {
    let Some(kind) = page.confirm else {
        return;
    };
    let (label, body) = kind.words();
    let title = tf("hub.confirm_title", &[("what", t(label))]);
    let (choice, ()) = ConfirmDialog::new("zalor-privacy-delete", &title, t("common.delete"))
        .width(420.0)
        .danger()
        .show(ctx, |ui| words(ui, t(body)));
    match choice {
        Some(Choice::Confirm) => {
            match kind.job() {
                Some(job) => actions.push(DialogAction::Storage(job)),
                None => crate::diagnostics::clear(),
            }
            page.confirm = None;
        }
        Some(Choice::Cancel) => page.confirm = None,
        None => {}
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_start_over_question_fits() {
        let mut page = DataState {
            start_over: true,
            ..DataState::default()
        };
        fits_a_finger("zalor-privacy-start-over", |ui| {
            confirm_start_over(ui.ctx(), &mut page, &mut Vec::new());
        });
    }

    #[test]
    fn the_deletion_question_fits() {
        let mut page = DataState {
            confirm: Some(Kind::Downloads),
            ..DataState::default()
        };
        fits_a_finger("zalor-privacy-delete", |ui| {
            confirm(ui.ctx(), &mut page, &mut Vec::new());
        });
    }
}
