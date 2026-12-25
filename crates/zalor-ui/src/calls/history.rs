//! Call history as its own list: missed, incoming and outgoing calls, newest first, for all
//! chats or one, each with "call back". Opened from the Tools menu and from Settings > Calls.

use std::time::{Duration, Instant};

use egui::{Context, RichText, ScrollArea, Ui};
use zalor_model::{CallLogEntry, CallNote, CallOutcome, ConvId, State, Timestamp};

use crate::calls::call_text::describe;
use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::components::tabs;
use crate::i18n::t;
use crate::tokens::{pad, space, status, text};
use crate::{icons, modal, theme, time_fmt};

/// The list is built again this often while open.
const REBUILD: Duration = Duration::from_secs(1);

fn request_id() -> egui::Id {
    egui::Id::unique("zalor-call-history-request")
}

/// Asks for the history to open (from a place that does not own it).
pub(crate) fn request(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(request_id(), true));
}

/// How much earlier than a call's start its line may be stamped (clocks differ), and how long
/// after it, ms.
const NOTE_SLACK: i64 = 60_000;
const NOTE_WITHIN: i64 = 4 * 3_600_000;

/// For each note, which of `rows` it belongs under.
fn place_notes(notes: &[&CallNote], rows: &[&CallLogEntry]) -> Vec<Option<usize>> {
    notes
        .iter()
        .map(|n| {
            rows.iter()
                .enumerate()
                .filter(|(_, e)| e.conv == n.conv)
                .map(|(i, e)| (i, e.ts.millis() - n.started))
                .filter(|(_, after)| (-NOTE_SLACK..NOTE_WITHIN).contains(after))
                .min_by_key(|(_, after)| after.abs())
                .map(|(i, _)| i)
        })
        .collect()
}

fn note_label(ui: &mut Ui, words: &str, p: theme::Palette) {
    ui.add(
        egui::Label::new(
            RichText::new(words)
                .size(crate::theme::scaled(text::CAPTION))
                .color(p.text_secondary),
        )
        .wrap(),
    );
}

/// A note whose call is not among the loaded ones.
fn lone_note(ui: &mut Ui, state: &State, note: &CallNote, now: Timestamp, p: theme::Palette) {
    let when = time_fmt::list_time_relative(Timestamp(note.started), now);
    ui.add(
        egui::Label::new(
            RichText::new(format!("{} · {when}", name_of(state, &note.conv)))
                .font(theme::semibold(text::BODY))
                .color(p.text),
        )
        .truncate(),
    );
    note_label(ui, &note.text, p);
    ui.add_space(space::M);
}

/// What a row asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HistoryAction {
    Open(ConvId),
    CallBack { conv: ConvId, video: bool },
}

#[derive(Default)]
pub(crate) struct CallHistory {
    open: bool,
    missed_only: bool,
    /// Only the calls of this chat.
    person: Option<ConvId>,
    rows: Vec<CallLogEntry>,
    built: Option<Instant>,
}

impl CallHistory {
    pub(crate) fn open(&mut self) {
        *self = Self {
            open: true,
            ..Self::default()
        };
    }

    pub(crate) fn close(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn show(&mut self, ctx: &Context, state: &State) -> Option<HistoryAction> {
        if ctx.data_mut(|d| d.remove_temp::<bool>(request_id())) == Some(true) {
            self.open();
        }
        if state.account().is_none() {
            self.close();
        }
        if !self.open {
            return None;
        }
        if self.built.is_none_or(|at| at.elapsed() >= REBUILD) {
            self.rows = state.call_log();
            self.built = Some(Instant::now());
        }
        let mut action = None;
        let ((), closed) = modal::show(
            ctx,
            "zalor-call-history",
            t("calls.history"),
            480.0,
            true,
            |ui| {
                egui::Frame::new()
                    .inner_margin(pad::XL)
                    .show(ui, |ui| self.body(ui, state, &mut action));
            },
        );
        if closed || action.is_some() {
            self.close();
        }
        action
    }

    #[expect(clippy::too_many_lines, reason = "one list, top to bottom")]
    fn body(&mut self, ui: &mut Ui, state: &State, action: &mut Option<HistoryAction>) {
        let p = theme::palette(ui);
        let all = [
            (false, t("calls.history_all")),
            (true, t("calls.history_missed")),
        ];
        tabs::show(ui, "call-history-tabs", &all, &mut self.missed_only);
        if let Some(conv) = &self.person {
            let label = format!("{} {}", icons::X, name_of(state, conv));
            if Button::secondary(&label).show(ui).clicked() {
                self.person = None;
            }
        }
        let now = time_fmt::now();
        let rows: Vec<&CallLogEntry> = self
            .rows
            .iter()
            .filter(|e| !self.missed_only || e.record.outcome == CallOutcome::Missed)
            .filter(|e| self.person.as_ref().is_none_or(|c| *c == e.conv))
            // A chat hidden since the list was built.
            .filter(|e| !state.is_hidden(&e.conv))
            .collect();
        let mut only = None;
        // Each note goes under the call it was written in: the entry of its chat nearest after
        // its start. Notes of calls no longer loaded come at the end.
        let notes: Vec<_> = state
            .call_notes()
            .filter(|n| self.person.as_ref().is_none_or(|c| *c == n.conv))
            .filter(|_| !self.missed_only)
            .collect();
        let of_entry = place_notes(&notes, &rows);
        if rows.is_empty() && notes.is_empty() {
            ui.add_space(space::L);
            ui.label(RichText::new(t("calls.history_empty")).color(p.text_secondary));
            return;
        }
        let room = (ui.ctx().content_rect().height() - 200.0).clamp(120.0, 480.0);
        ScrollArea::vertical().max_height(room).show(ui, |ui| {
            for (row, entry) in rows.iter().enumerate() {
                let missed = entry.record.outcome == CallOutcome::Missed;
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let icon = if entry.record.video {
                            icons::VIDEO_CAMERA
                        } else {
                            icons::PHONE
                        };
                        let back = IconButton::new(icon, t("calls.call_back"))
                            .enabled(state.call().is_none())
                            .show(ui);
                        if back.clicked() {
                            *action = Some(HistoryAction::CallBack {
                                conv: entry.conv.clone(),
                                video: entry.record.video,
                            });
                        }
                        let layout = egui::Layout::top_down(egui::Align::Min);
                        ui.with_layout(layout, |ui| {
                            let name = RichText::new(name_of(state, &entry.conv))
                                .font(theme::semibold(text::BODY))
                                .color(if missed { status::DECLINE } else { p.text });
                            let name = egui::Label::new(name)
                                .truncate()
                                .sense(egui::Sense::click());
                            let name = ui.add(name).on_hover_text(t("calls.history_person"));
                            crate::components::named(&name, || name_of(state, &entry.conv));
                            if name.clicked() {
                                only = Some(entry.conv.clone());
                            }
                            let line = format!(
                                "{} · {}",
                                describe(&entry.record),
                                time_fmt::list_time_relative(entry.ts, now)
                            );
                            let line = RichText::new(line)
                                .size(crate::theme::scaled(text::CAPTION))
                                .color(p.text_secondary);
                            let line = ui
                                .add(
                                    egui::Label::new(line)
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text(t("calls.history_open"));
                            crate::components::named(&line, || t("calls.history_open").to_owned());
                            if line.clicked() {
                                *action = Some(HistoryAction::Open(entry.conv.clone()));
                            }
                        });
                    });
                });
                for (note, _) in notes
                    .iter()
                    .zip(&of_entry)
                    .filter(|(_, at)| **at == Some(row))
                {
                    note_label(ui, &note.text, *p);
                }
                ui.add_space(space::M);
            }
            for (note, _) in notes.iter().zip(&of_entry).filter(|(_, at)| at.is_none()) {
                lone_note(ui, state, note, now, *p);
            }
        });
        if only.is_some() {
            self.person = only;
        }
    }
}

fn name_of(state: &State, conv: &ConvId) -> String {
    state
        .conversation(conv)
        .map_or_else(String::new, |c| c.name.clone())
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_call_history_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut history = CallHistory::default();
        history.open();
        fits_a_finger("zalor-call-history", |ui| {
            history.show(ui.ctx(), core.state());
        });
    }
}
