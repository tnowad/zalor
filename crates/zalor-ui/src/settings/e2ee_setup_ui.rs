//! Setting this device up for encrypted chats (`docs/re/e2ee.md` §2.3, §3): the card in
//! Settings > Privacy and the dialog that asks first and then shows how far it is. The dialog
//! also opens from the notice of an encrypted chat this device cannot read.

use egui::{Id, RichText, Ui};
use zalor_model::e2ee::{E2eeSetup, SetupCommand, SetupKeys, SetupProblem, SetupStep};
use zalor_model::{ConnectionState, State, Timestamp, UserId};

use crate::components::button::Button;
use crate::components::dialog::{self, Choice, ConfirmDialog, Footer};
use crate::components::{loading, section};
use crate::i18n::{t, tf};
use crate::tokens::{space, text};
use crate::{modal, theme};

const WIDTH: f32 = 440.0;

/// Whose dialog is open: another account does not inherit it.
fn open_id() -> Id {
    Id::unique("zalor-e2ee-setup-open")
}

/// Opens the dialog. Nothing is sent: that takes its confirm button.
pub(crate) fn open(ctx: &egui::Context, state: &State) {
    if let Some(account) = state.account() {
        let user = account.user_id.clone();
        ctx.data_mut(|d| d.insert_temp(open_id(), user));
    }
}

fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<UserId>(open_id()));
}

/// The card on the privacy page.
pub(crate) fn card(ui: &mut Ui, state: &State) {
    let setup = state.e2ee_setup();
    section::card(ui, t("e2ee.setup_card"), |ui| {
        let waiting = setup.busy()
            || matches!(
                setup.step,
                SetupStep::WaitingForPhone | SetupStep::Failed(_)
            );
        let button = match &setup.keys {
            SetupKeys::Unknown => {
                ui.label(t("e2ee.setup_unknown"));
                Some("e2ee.setup_button")
            }
            SetupKeys::None => {
                ui.label(t("e2ee.setup_none"));
                Some("e2ee.setup_button")
            }
            SetupKeys::Replaced => {
                ui.label(t("e2ee.setup_replaced"));
                Some("e2ee.setup_again")
            }
            SetupKeys::Locked => {
                ui.label(t(locked_key()));
                None
            }
            SetupKeys::Registered { since, devices } => {
                registered(ui, *since, devices);
                if setup.step == SetupStep::WaitingForPhone {
                    ui.label(t("e2ee.setup_waiting"));
                }
                waiting.then_some("e2ee.setup_progress")
            }
        };
        if let Some(mut button) = button {
            if waiting {
                button = "e2ee.setup_progress";
            }
            ui.add_space(space::S);
            if Button::secondary(t(button)).show(ui).clicked() {
                open(ui.ctx(), state);
            }
        }
    });
}

fn registered(ui: &mut Ui, since: Option<Timestamp>, devices: &[u32]) {
    let since = since.and_then(crate::time_fmt::local_date).map_or_else(
        || t("e2ee.setup_on").to_owned(),
        |date| {
            tf(
                "e2ee.setup_since",
                &[("date", &date.format("%d/%m/%Y").to_string())],
            )
        },
    );
    ui.label(since);
    let names: Vec<&str> = devices
        .iter()
        .filter_map(|d| match d {
            0 => Some(t("e2ee.device_phone")),
            1 => Some("Zalo Web"),
            2 => Some("Zalo PC"),
            _ => None,
        })
        .collect();
    if !names.is_empty() {
        ui.label(tf("e2ee.setup_devices", &[("list", &names.join(", "))]));
    }
    ui.add_space(space::XS);
    let note = RichText::new(t("e2ee.setup_remove"))
        .size(crate::theme::scaled(text::CAPTION))
        .color(theme::palette(ui).text_secondary);
    ui.add(egui::Label::new(note).wrap());
}

fn locked_key() -> &'static str {
    if cfg!(target_os = "android") {
        "e2ee.store_locked_phone"
    } else {
        "e2ee.store_locked"
    }
}

/// Why the last request ended, in the user's words.
fn problem_text(problem: SetupProblem) -> String {
    match problem {
        SetupProblem::Offline => t("e2ee.setup_offline").to_owned(),
        SetupProblem::Refused(code) => tf("e2ee.setup_refused", &[("code", &code.to_string())]),
        SetupProblem::NoAnswer => t("e2ee.setup_no_answer").to_owned(),
        SetupProblem::Storage => t("e2ee.setup_storage").to_owned(),
        SetupProblem::Phone => t("e2ee.setup_phone_failed").to_owned(),
        SetupProblem::TooSoon(at) => {
            let day = crate::time_fmt::local_date(at)
                .map(|d| d.format("%d/%m").to_string())
                .unwrap_or_default();
            let time = format!("{} {day}", crate::time_fmt::clock(at));
            tf("e2ee.setup_too_soon", &[("time", &time)])
        }
    }
}

fn error_line(ui: &mut Ui, problem: SetupProblem) {
    let color = theme::palette(ui).error;
    ui.add(egui::Label::new(RichText::new(problem_text(problem)).color(color)).wrap());
}

/// The dialog, while it is open. Returns what the user asked for.
pub(crate) fn dialog(ctx: &egui::Context, state: &State) -> Option<SetupCommand> {
    let owner = ctx.data(|d| d.get_temp::<UserId>(open_id()))?;
    if state.account().is_none_or(|a| a.user_id != owner) {
        close(ctx);
        return None;
    }
    let setup = state.e2ee_setup();
    match (&setup.keys, setup.step) {
        (SetupKeys::Locked, _) => {
            notice(ctx, None, |ui| {
                ui.add(egui::Label::new(t(locked_key())).wrap());
            });
            None
        }
        (_, SetupStep::Sending) => progress(ctx, t("e2ee.setup_sending"), "e2ee.setup_no_cancel"),
        (_, SetupStep::AskingPhone) => progress(ctx, t("e2ee.setup_asking"), "e2ee.setup_keeps"),
        (SetupKeys::Registered { .. }, step) => phone(ctx, step),
        _ => confirm(ctx, state, setup),
    }
}

/// What registering does, and the button that does it.
fn confirm(ctx: &egui::Context, state: &State, setup: &E2eeSetup) -> Option<SetupCommand> {
    let online = state.connection() == ConnectionState::Online;
    let (choice, ()) = ConfirmDialog::new(
        "zalor-e2ee-setup",
        t("e2ee.setup_title"),
        t("e2ee.setup_confirm"),
    )
    .width(WIDTH)
    .enabled(online)
    .note((!online).then(|| t("e2ee.setup_connect_first")))
    .show(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = space::M;
        if let SetupStep::Failed(problem) = setup.step {
            error_line(ui, problem);
        }
        if setup.keys == SetupKeys::Replaced {
            ui.label(t("e2ee.setup_replaced"));
        }
        for line in [
            // First: it must not be what a short window leaves below the fold.
            "e2ee.setup_experimental",
            "e2ee.setup_does",
            "e2ee.setup_other_pc",
            "e2ee.setup_older",
            "e2ee.setup_contacts",
            "e2ee.setup_phone",
            "e2ee.setup_back",
        ] {
            ui.add(egui::Label::new(t(line)).wrap());
        }
    });
    match choice {
        Some(Choice::Confirm) => Some(SetupCommand::Register),
        Some(Choice::Cancel) => {
            close(ctx);
            None
        }
        None => None,
    }
}

/// A request is under way; closing the dialog does not stop it.
fn progress(ctx: &egui::Context, what: &str, note: &'static str) -> Option<SetupCommand> {
    notice(ctx, None, |ui| {
        loading::show(ui, Some(what));
        ui.add(egui::Label::new(t(note)).wrap());
    });
    None
}

/// Registered: the wait for the phone, and how it ended.
fn phone(ctx: &egui::Context, step: SetupStep) -> Option<SetupCommand> {
    let ask = matches!(
        step,
        SetupStep::WaitingForPhone | SetupStep::Failed(SetupProblem::Phone | SetupProblem::Offline)
    );
    let asked = notice(
        ctx,
        ask.then(|| t("e2ee.setup_ask_again")),
        |ui| match step {
            SetupStep::WaitingForPhone => {
                loading::show(ui, Some(t("e2ee.setup_waiting")));
                ui.add(egui::Label::new(t("e2ee.setup_waiting_help")).wrap());
            }
            SetupStep::Failed(problem) => error_line(ui, problem),
            SetupStep::Done => {
                ui.add(egui::Label::new(t("e2ee.setup_done")).wrap());
            }
            _ => {
                ui.add(egui::Label::new(t("e2ee.setup_on")).wrap());
            }
        },
    );
    asked.then_some(SetupCommand::AskPhone)
}

/// The dialog without a question: `body` over "Close" (and `ask`). Returns whether `ask` was
/// pressed; closes the dialog otherwise.
fn notice(ctx: &egui::Context, ask: Option<&str>, body: impl FnOnce(&mut Ui)) -> bool {
    let mut choice = None;
    let ((), closed) = modal::show_pinned(
        ctx,
        "zalor-e2ee-setup",
        t("e2ee.setup_title"),
        WIDTH,
        true,
        |ui, _| {
            dialog::body(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::M;
                body(ui);
            });
        },
        |ui| choice = footer(ui, ask),
    );
    let asked = ask.is_some() && choice == Some(Choice::Confirm);
    if closed || (choice.is_some() && !asked) {
        close(ctx);
    }
    asked
}

/// "Close", with `ask` as the main button beside it. Returns what was pressed.
fn footer(ui: &mut Ui, ask: Option<&str>) -> Option<Choice> {
    match ask {
        Some(label) => Footer::new(label).cancel_label(t("common.close")),
        // The only button, so it closes.
        None => Footer::new(t("common.close")).without_cancel(),
    }
    .show(ui)
}

#[cfg(test)]
mod size_tests {
    use super::*;
    use zalor_model::{Account, ClientEvent};

    /// The dialog's buttons are in view and as big as a finger wants, at every size.
    #[test]
    fn the_dialog_fits_a_finger() {
        let registered = SetupKeys::Registered {
            since: None,
            devices: vec![0],
        };
        for (keys, step) in [
            (SetupKeys::None, SetupStep::Idle),
            (SetupKeys::None, SetupStep::Sending),
            (registered, SetupStep::WaitingForPhone),
        ] {
            let mut state = State::new();
            state.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("1"),
                display_name: String::new(),
                phone: None,
                avatar_url: None,
            }));
            state.apply(ClientEvent::Connection(ConnectionState::Online));
            state.apply(ClientEvent::E2eeSetup(E2eeSetup { keys, step }));
            for lang in crate::i18n::Lang::ALL {
                crate::i18n::with_lang(lang, || {
                    crate::responsive_tests::fits_a_finger("encrypted chats setup", |ui| {
                        open(ui.ctx(), &state);
                        dialog(ui.ctx(), &state);
                    });
                });
            }
        }
    }
}
