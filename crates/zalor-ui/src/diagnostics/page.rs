//! Settings, Help: diagnostics, the live checks and what is new.

use std::cell::OnceCell;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{RichText, Ui};
use zalor_model::{Session, State};

use super::checks::Check;
use super::live::{NOTE_LIMIT, Outcome, Results, STEPS};
use super::{crash, report, ring};
use crate::components::button::Button;
use crate::components::section::card;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{loading, switch};
use crate::i18n::{t, tf};
use crate::theme;
use crate::tokens::{space, text};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum View {
    #[default]
    Home,
    Diagnostics,
    LiveChecks,
    WhatsNew,
    Features,
    DeviceCheck,
}

/// Which view the next frame's Help page opens on.
pub(crate) fn open(ctx: &egui::Context, view: View) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("zalor-help-view"), view as u8));
}

fn asked(ctx: &egui::Context) -> Option<View> {
    let id = egui::Id::unique("zalor-help-view");
    let n: u8 = ctx.data_mut(|d| d.remove_temp(id))?;
    [
        View::Home,
        View::Diagnostics,
        View::LiveChecks,
        View::WhatsNew,
        View::Features,
        View::DeviceCheck,
    ]
    .into_iter()
    .find(|v| *v as u8 == n)
}

#[derive(Default)]
pub(crate) struct HelpState {
    view: View,
    /// The search of "What can zalor do?".
    query: String,
    checks: Vec<Check>,
    storage: Option<u64>,
    /// The checks and the storage walk, off the UI thread.
    running: Option<Receiver<(Vec<Check>, Option<u64>)>>,
    /// The report made last: whole, and its lines.
    report: Option<(String, Vec<String>)>,
    /// The last crash, read once.
    crash: OnceCell<Option<String>>,
    step: usize,
    results: Option<Results>,
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    saving: Option<Receiver<Option<bool>>>,
    saved: Option<bool>,
    device: super::device_check::Run,
}

impl HelpState {
    fn start_checks(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let work = move || {
            // The diagnostics folder lies in the data folder.
            let data = super::dir().and_then(|d| d.parent().map(report::size_of));
            let _ = tx.send((super::checks::run(), data));
            ctx.request_repaint();
        };
        // In tests in place, so that no test depends on how long the devices take to list.
        #[cfg(not(any(target_arch = "wasm32", test)))]
        if std::thread::Builder::new()
            .name("zalor-self-checks".into())
            .spawn(work)
            .is_err()
        {
            return;
        }
        #[cfg(any(target_arch = "wasm32", test))]
        work();
        self.running = Some(rx);
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.running {
            match rx.try_recv() {
                Ok((checks, storage)) => {
                    (self.checks, self.storage) = (checks, storage);
                    self.running = None;
                }
                Err(TryRecvError::Disconnected) => self.running = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        if let Some(rx) = &self.saving {
            match rx.try_recv() {
                Ok(done) => {
                    self.saved = done;
                    self.saving = None;
                }
                Err(TryRecvError::Disconnected) => self.saving = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }
}

fn note(ui: &mut Ui, words: &str) {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(words)
            .size(crate::theme::scaled(text::CAPTION))
            .color(p.text_secondary),
    );
}

pub(crate) fn show(ui: &mut Ui, state: &State, page: &mut HelpState) {
    if let Some(view) = asked(ui.ctx()) {
        page.view = view;
        page.report = None;
    }
    page.poll();
    if page.view != View::Home && Button::text(t("help.back")).show(ui).clicked() {
        page.view = View::Home;
    }
    match page.view {
        View::Home => home(ui, matches!(state.session(), Session::SignedIn(_)), page),
        View::Diagnostics => diagnostics(ui, state, page),
        View::LiveChecks => live_checks(ui, page),
        View::WhatsNew => whats_new(ui),
        View::Features => super::features::show(ui, &mut page.query),
        View::DeviceCheck => device(ui, page),
    }
}

fn home(ui: &mut Ui, signed_in: bool, page: &mut HelpState) {
    // Signed out there is nothing to open.
    if signed_in {
        card(ui, t("words.features"), |ui| {
            note(ui, t("words.features_hint"));
            if Button::primary(t("words.features_open")).show(ui).clicked() {
                page.view = View::Features;
            }
        });
    }
    card(ui, t("help.diagnostics"), |ui| {
        note(ui, t("help.diagnostics_hint"));
        if Button::secondary(t("help.open_diagnostics"))
            .show(ui)
            .clicked()
        {
            page.view = View::Diagnostics;
        }
    });
    if !super::welcome::notes_for(super::welcome::release()).is_empty() {
        card(ui, t("help.whats_new"), |ui| {
            if Button::secondary(t("help.open_whats_new"))
                .show(ui)
                .clicked()
            {
                page.view = View::WhatsNew;
            }
        });
    }
}

fn diagnostics(ui: &mut Ui, state: &State, page: &mut HelpState) {
    if page.running.is_none() && page.checks.is_empty() {
        page.start_checks(ui.ctx());
    }
    card(ui, t("diag.checks"), |ui| {
        if page.running.is_some() {
            loading::show(ui, None);
        }
        let p = theme::palette(ui);
        for check in &page.checks {
            ui.horizontal_wrapped(|ui| {
                ui.label(check.id.label());
                let color = match check.status {
                    super::checks::Status::Problem => p.error,
                    super::checks::Status::Limited => p.warn,
                    _ => p.text_secondary,
                };
                ui.colored_label(color, check.status.label());
            });
        }
        if Button::secondary(t("diag.check_again"))
            .enabled(page.running.is_none())
            .show(ui)
            .clicked()
        {
            page.start_checks(ui.ctx());
        }
    });
    if let Some(text) = page.crash.get_or_init(crash::last) {
        card(ui, t("diag.last_crash"), |ui| {
            note(ui, t("diag.last_crash_hint"));
            note(ui, &text.lines().take(4).collect::<Vec<_>>().join("\n"));
        });
    }
    let vitals = super::vitals::lines();
    if !vitals.is_empty() {
        card(ui, t("diag.vitals"), |ui| {
            note(ui, t("diag.vitals_hint"));
            note(ui, &vitals.join("\n"));
        });
    }
    card(ui, t("diag.log"), |ui| {
        let until = ring::detailed_until();
        let mut on = until.is_some();
        if switch::setting(
            ui,
            &mut on,
            t("diag.detailed"),
            Some(t("diag.detailed_hint")),
            true,
        )
        .changed()
        {
            ring::set_detailed(on);
        }
        if let Some(until) = until {
            note(
                ui,
                &tf("diag.detailed_until", &[("when", &super::stamp(until))]),
            );
        }
    });
    card(ui, t("devcheck.title"), |ui| {
        note(ui, t("devcheck.intro"));
        if Button::primary(t("devcheck.start_check"))
            .show(ui)
            .clicked()
        {
            page.view = View::DeviceCheck;
        }
    });
    report_card(ui, state, page);
    card(ui, t("diag.testers"), |ui| {
        note(ui, t("live.intro"));
        if Button::secondary(t("live.open")).show(ui).clicked() {
            page.view = View::LiveChecks;
        }
    });
}

/// The height the report is read in.
const REPORT_HEIGHT: f32 = 240.0;

fn report_card(ui: &mut Ui, state: &State, page: &mut HelpState) {
    card(ui, t("diag.report"), |ui| {
        note(ui, t("diag.report_hint"));
        if Button::primary(t("diag.make_report"))
            .enabled(page.running.is_none())
            .show(ui)
            .clicked()
        {
            let made = report::build(&report::facts(state), &page.checks, page.storage);
            let lines = made.lines().map(str::to_owned).collect();
            page.report = Some((made, lines));
            page.saved = None;
        }
        let Some((whole, lines)) = &page.report else {
            return;
        };
        let height = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::both()
            .id_salt("zalor-report")
            .max_height(REPORT_HEIGHT)
            // Inside the page's own scrolling it would otherwise shrink to two lines.
            .min_scrolled_height(REPORT_HEIGHT)
            .show_rows(ui, height, lines.len(), |ui, rows| {
                for line in &lines[rows] {
                    let line = RichText::new(line)
                        .monospace()
                        .size(crate::theme::scaled(text::CAPTION));
                    ui.add(egui::Label::new(line).extend().selectable(true));
                }
            });
        ui.add_space(space::XS);
        let (mut save, mut copy) = (false, false);
        ui.horizontal_wrapped(|ui| {
            save = Button::secondary(t("diag.save")).show(ui).clicked();
            copy = Button::secondary(t("diag.copy")).show(ui).clicked();
        });
        if copy {
            match crate::platform::get() {
                Some(platform) => platform.copy_text(whole),
                None => ui.ctx().copy_text(whole.clone()),
            }
        }
        if save {
            let whole = whole.clone();
            save_report(ui.ctx(), &whole, page);
        }
        match page.saved {
            Some(true) => note(ui, t("diag.saved")),
            Some(false) => note(ui, t("diag.save_failed")),
            None => {}
        }
    });
}

/// Asks where, then writes there.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn save_report(ctx: &egui::Context, whole: &str, page: &mut HelpState) {
    if page.saving.is_some() {
        return;
    }
    page.saved = None;
    let (tx, rx) = std::sync::mpsc::channel();
    let (ctx, whole) = (ctx.clone(), whole.to_owned());
    let asked = crate::leaving::mark();
    let spawned = std::thread::Builder::new()
        .name("zalor-report-dialog".into())
        .spawn(move || {
            let done = rfd::FileDialog::new()
                .set_title(t("diag.save"))
                .set_file_name(report::SAVED)
                .save_file()
                // The report holds the signed-out account's log.
                .and_then(|path| crate::leaving::save(asked, &path, whole))
                .map(|written| written.is_ok());
            let _ = tx.send(done);
            ctx.request_repaint();
        });
    if spawned.is_ok() {
        page.saving = Some(rx);
    }
}

/// Into the phone's Downloads; the system says whether it worked.
#[cfg(target_os = "android")]
fn save_report(_ctx: &egui::Context, whole: &str, page: &mut HelpState) {
    super::save(report::SAVED, whole);
    match (crate::platform::get(), super::dir()) {
        (Some(platform), Some(dir)) => platform.export(
            &dir.join(report::SAVED),
            crate::platform::ExportTo::Downloads,
        ),
        _ => page.saved = Some(false),
    }
}

/// The web build has no files: the report is copied instead.
#[cfg(target_arch = "wasm32")]
fn save_report(ctx: &egui::Context, whole: &str, _page: &mut HelpState) {
    ctx.copy_text(whole.to_owned());
}

fn device(ui: &mut Ui, page: &mut HelpState) {
    if let Some((save, whole)) = super::device_check::show(ui, &mut page.device) {
        if save {
            save_report(ui.ctx(), &whole, page);
        } else {
            match crate::platform::get() {
                Some(platform) => platform.copy_text(&whole),
                None => ui.ctx().copy_text(whole),
            }
        }
    }
    match page.saved {
        Some(true) => note(ui, t("diag.saved")),
        Some(false) => note(ui, t("diag.save_failed")),
        None => {}
    }
}

fn live_checks(ui: &mut Ui, page: &mut HelpState) {
    let results = page.results.get_or_insert_with(Results::load);
    page.step = page.step.min(STEPS.len() - 1);
    let (id, todo, expect) = STEPS[page.step];
    let number = (page.step + 1).to_string();
    let total = STEPS.len().to_string();
    let mut result = results.get(id);
    let before = result.clone();
    card(
        ui,
        &tf("live.step", &[("n", &number), ("total", &total)]),
        |ui| {
            note(ui, t("live.intro"));
            ui.label(RichText::new(t("live.what_to_do")).strong());
            ui.label(t(todo));
            ui.label(RichText::new(t("live.what_should_happen")).strong());
            ui.label(t(expect));
            ui.add_space(space::XS);
            ui.horizontal_wrapped(|ui| {
                for (outcome, label) in [
                    (Outcome::Pass, t("live.pass")),
                    (Outcome::Fail, t("live.fail")),
                    (Outcome::Skip, t("live.skip")),
                ] {
                    let chosen = result.outcome == Some(outcome);
                    let button = if chosen {
                        Button::primary(label)
                    } else {
                        Button::secondary(label)
                    };
                    if button.show(ui).clicked() {
                        result.outcome = Some(outcome);
                    }
                }
            });
            TextField::new("live-note", &mut result.note)
                .hint(t("live.note_hint"))
                .style(FieldStyle::Filled)
                .width(ui.available_width())
                .show(ui);
            if let Some((at, _)) = result.note.char_indices().nth(NOTE_LIMIT) {
                result.note.truncate(at);
            }
            note(ui, t("live.note_warning"));
        },
    );
    if result != before {
        results.set(id, result);
        results.store();
    }
    ui.horizontal_wrapped(|ui| {
        if Button::secondary(t("live.previous"))
            .enabled(page.step > 0)
            .show(ui)
            .clicked()
        {
            page.step -= 1;
        }
        if Button::secondary(t("live.next"))
            .enabled(page.step + 1 < STEPS.len())
            .show(ui)
            .clicked()
        {
            page.step += 1;
        }
    });
}

fn whats_new(ui: &mut Ui) {
    card(ui, t("help.whats_new"), |ui| {
        for line in super::welcome::notes_for(super::welcome::release()) {
            ui.add(egui::Label::new(format!("\u{2022} {line}")).wrap());
        }
    });
}
