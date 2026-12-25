//! The line over the input that says why messages are not going (offline, connecting, waiting
//! for the phone, sending 3 of 12), the sheet of the messages still to be sent, and the question
//! before one is sent a second time ([`zalor_model::outbox`]).
//!
//! The line takes its own row, so it never covers a message. Without anything queued, a
//! connection has to stay away for [`CALM`] seconds before the line says so.

use egui::{Id, Ui};
use zalor_model::outbox::{OutboxEntry, OutboxState};
use zalor_model::{ConnectionState, ConvId, E2eeStatus, LocalId, State};

use crate::components::button::Button;
use crate::i18n::{t, t_dyn, tf};
use crate::modal;
use crate::tokens::{space, text};

/// Seconds without a connection before the line appears when nothing waits.
const CALM: f64 = 2.0;
/// The reason an end-to-end encrypted chat gives while the phone has not answered.
const WAITING_FOR_PHONE: &str = "e2ee.waiting_for_phone";

/// What the user asked of the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxAction {
    Retry(LocalId),
    /// Send with this disappearing time (ms; 0 for none).
    SendWithTime(LocalId, i64),
    Delete(LocalId),
    /// Take it back into the input.
    Edit(LocalId),
    SendHeld,
    /// Stop sending what waits.
    Hold,
    /// The input has the text that was taken back.
    Took,
    /// The answer to "send it again?".
    Answer(bool),
}

/// The line's memory and the sheet.
#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    /// Since when there is no connection (egui's time).
    offline_since: Option<f64>,
}

/// Whether the queue may show `entry` here: a hidden chat's is shown only in that chat.
fn listed<'a>(state: &'a State, conv: Option<&'a ConvId>) -> impl Iterator<Item = &'a OutboxEntry> {
    state
        .outbox()
        .iter()
        .filter(move |e| Some(&e.conv) == conv || !state.is_hidden(&e.conv))
}

/// Where the window's connection line notes the pass it was last drawn in.
fn connection_said_id(ctx: &egui::Context) -> Id {
    Id::unique(("zalor-connection-said", ctx.viewport_id()))
}

/// The window says where the connection stands (its banner): the composer's line leaves that
/// out, so that there is one connection line.
pub(crate) fn connection_said(ctx: &egui::Context) {
    // Both ask the context, which must not be locked then.
    let (id, pass) = (connection_said_id(ctx), ctx.cumulative_pass_nr());
    ctx.data_mut(|d| d.insert_temp(id, pass));
}

/// Whether the queue has something for the user while no chat is open: the words for it.
pub(crate) fn waiting_words(state: &State) -> Option<String> {
    let queued = listed(state, None)
        .filter(|e| e.state.is_automatic())
        .count();
    let stuck = listed(state, None)
        .filter(|e| !e.state.is_automatic())
        .count();
    let mut parts = Vec::new();
    if queued > 0 && state.connection() != ConnectionState::Online {
        parts.push(tf("outbox.waiting", &[("n", &queued.to_string())]));
    }
    if stuck > 0 {
        parts.push(tf("outbox.stuck", &[("n", &stuck.to_string())]));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn alone_id() -> Id {
    Id::unique("zalor-outbox-without-chat")
}

/// Opens the sheet while no chat is open.
pub(crate) fn open_alone(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(alone_id(), true));
}

/// The sheet and the "send it again?" question while no chat is open: what the user asked.
pub(crate) fn show_alone(ui: &mut Ui, state: &State) -> Vec<OutboxAction> {
    let mut actions = Vec::new();
    if state.active().is_some() {
        ui.ctx().data_mut(|d| d.remove_temp::<bool>(alone_id()));
        return actions;
    }
    let mut panel = Panel {
        open: ui.ctx().data(|d| d.get_temp(alone_id())).unwrap_or(false),
        offline_since: None,
    };
    if panel.open {
        panel.sheet(ui, state, None, false, &mut actions);
        if !panel.open {
            ui.ctx().data_mut(|d| d.remove_temp::<bool>(alone_id()));
        }
    }
    Panel::question(ui, state, &mut actions);
    actions
}

fn waits_for_phone(state: &State, conv: &ConvId) -> bool {
    matches!(state.e2ee(conv), Some(E2eeStatus::NotReady(why)) if why == WAITING_FOR_PHONE)
        || listed(state, Some(conv))
            .any(|e| matches!(&e.state, OutboxState::Failed(why) if why == WAITING_FOR_PHONE))
}

/// The words of the line for `conv`, if there is anything to say. `patient`: a connection that
/// has only just gone is not worth a line yet.
fn line(state: &State, conv: &ConvId, patient: bool, said: bool) -> Option<String> {
    state.account()?;
    if state.session_expired() {
        return None;
    }
    let queued = listed(state, Some(conv))
        .filter(|e| e.state.is_automatic())
        .count();
    let stuck = listed(state, Some(conv))
        .filter(|e| !e.state.is_automatic())
        .count();
    let connection = match state.connection() {
        ConnectionState::Online => None,
        // Nothing is said before a connection was ever tried, as in the banner.
        ConnectionState::Offline => state
            .connection_reported()
            .then(|| t("outbox.state_offline")),
        ConnectionState::Connecting | ConnectionState::Reconnecting { .. } => {
            Some(t("common.connecting"))
        }
    };
    let mut parts = Vec::new();
    let waiting = match connection {
        Some(words) if queued > 0 || stuck > 0 || !patient => {
            if !said {
                parts.push(words.to_owned());
            }
            queued > 0
        }
        Some(_) => false,
        None => {
            if let Some(p) = state.outbox_progress() {
                parts.push(tf(
                    "outbox.state_sending",
                    &[("at", &p.at.to_string()), ("of", &p.of.to_string())],
                ));
                false
            } else {
                // One message going out at once needs no line.
                queued > 0
                    && state
                        .outbox()
                        .iter()
                        .all(|e| e.state != OutboxState::Sending)
            }
        }
    };
    if waiting {
        parts.push(tf("outbox.waiting", &[("n", &queued.to_string())]));
    }
    if waits_for_phone(state, conv) {
        parts.push(t("outbox.state_phone").to_owned());
    }
    if stuck > 0 {
        parts.push(tf("outbox.stuck", &[("n", &stuck.to_string())]));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn status_words(entry: &OutboxEntry) -> String {
    match &entry.state {
        OutboxState::Waiting => t("receipt.waiting").to_owned(),
        OutboxState::Sending => t("receipt.sending").to_owned(),
        OutboxState::Unconfirmed => t("outbox.reason_unconfirmed").to_owned(),
        OutboxState::Held => t("outbox.reason_held").to_owned(),
        OutboxState::AskTime(_) => t("outbox.reason_time").to_owned(),
        OutboxState::Failed(why) => tf("outbox.failed", &[("reason", t_dyn(why))]),
        OutboxState::Deleting => t("outbox.deleting").to_owned(),
    }
}

fn preview(entry: &OutboxEntry) -> String {
    let first = entry
        .rows
        .first()
        .map(|r| crate::system_line::body_line(&r.body))
        .unwrap_or_default();
    let more = entry.rows.len().saturating_sub(1);
    if more == 0 {
        first
    } else {
        format!("{first} +{more}")
    }
}

impl Panel {
    /// The line, and the sheet and the question when open. A queued text of this chat can be
    /// taken back when `input_empty`.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        input_empty: bool,
        actions: &mut Vec<OutboxAction>,
    ) {
        let now = ui.input(|i| i.time);
        let online = state.connection() == ConnectionState::Online;
        let since = if online {
            None
        } else {
            Some(self.offline_since.unwrap_or(now))
        };
        self.offline_since = since;
        let patient = since.is_some_and(|at| now - at < CALM);
        if patient {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(CALM));
        }
        let pass = ui.ctx().cumulative_pass_nr();
        let id = connection_said_id(ui.ctx());
        let said = ui.data(|d| d.get_temp(id)) == Some(pass);
        if let Some(words) = line(state, conv, patient, said) {
            let p = crate::theme::palette(ui);
            let view = listed(state, Some(conv)).next().is_some();
            // The button takes its place first, from the right: the words wrap in what is left.
            let row = egui::vec2(ui.available_width(), crate::tokens::size::CONTROL);
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.allocate_ui_with_layout(row, layout, |ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                if view && Button::text(t("outbox.view")).show(ui).clicked() {
                    self.open = true;
                }
                let width = (ui.available_width() - space::M).max(0.0);
                let left = egui::Layout::left_to_right(egui::Align::Center);
                ui.allocate_ui_with_layout(egui::vec2(width, row.y), left, |ui| {
                    ui.set_min_width(width);
                    ui.add_space(space::M);
                    let label = egui::RichText::new(words)
                        .size(crate::theme::scaled(text::SMALL))
                        .color(p.text_secondary);
                    ui.add(egui::Label::new(label).wrap());
                });
            });
        }
        if self.open {
            self.sheet(ui, state, Some(conv), input_empty, actions);
        }
        Self::question(ui, state, actions);
    }

    fn sheet(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: Option<&ConvId>,
        input_empty: bool,
        actions: &mut Vec<OutboxAction>,
    ) {
        let entries: Vec<&OutboxEntry> = listed(state, conv).collect();
        if entries.is_empty() {
            self.open = false;
            return;
        }
        let mut edit = None;
        let ((), closed) = modal::show(
            ui.ctx(),
            "zalor-outbox",
            t("outbox.title"),
            420.0,
            true,
            |ui| {
                crate::components::dialog::body(ui, |ui| {
                    if entries.iter().any(|e| e.state == OutboxState::Held)
                        && Button::primary(t("outbox.send_held")).show(ui).clicked()
                    {
                        actions.push(OutboxAction::SendHeld);
                    }
                    if entries.iter().any(|e| e.state == OutboxState::Waiting)
                        && Button::secondary(t("outbox.pause")).show(ui).clicked()
                    {
                        actions.push(OutboxAction::Hold);
                    }
                    for (n, entry) in entries.iter().enumerate() {
                        if n > 0 {
                            ui.separator();
                        }
                        entry_row(ui, state, conv, entry, input_empty, actions, &mut edit);
                    }
                });
            },
        );
        if let Some(id) = edit {
            actions.push(OutboxAction::Edit(id));
            self.open = false;
        }
        if closed {
            self.open = false;
        }
    }

    fn question(ui: &mut Ui, state: &State, actions: &mut Vec<OutboxAction>) {
        let Some(entry) = state.outbox_question() else {
            return;
        };
        let words = preview(entry);
        let (choice, ()) = crate::components::dialog::ConfirmDialog::new(
            "zalor-outbox-again",
            t("outbox.ask_title"),
            t("outbox.retry"),
        )
        .show(ui.ctx(), |ui| {
            ui.add(egui::Label::new(t("outbox.ask_body")).wrap());
            ui.add_space(space::S);
            ui.add(egui::Label::new(egui::RichText::new(words).weak()).truncate());
        });
        match choice {
            Some(crate::components::dialog::Choice::Confirm) => {
                actions.push(OutboxAction::Answer(true));
            }
            Some(crate::components::dialog::Choice::Cancel) => {
                actions.push(OutboxAction::Answer(false));
            }
            None => {}
        }
    }
}

fn entry_row(
    ui: &mut Ui,
    state: &State,
    conv: Option<&ConvId>,
    entry: &OutboxEntry,
    draft_empty: bool,
    actions: &mut Vec<OutboxAction>,
    edit: &mut Option<LocalId>,
) {
    let Some(id) = entry.id() else {
        return;
    };
    let p = crate::theme::palette(ui);
    // A chat that was left or deleted has no name any more.
    let chat = state
        .conversation(&entry.conv)
        .map_or_else(|| t("outbox.gone_chat"), |c| c.name.as_str());
    ui.push_id(Id::unique(("zalor-outbox-row", id.0)), |ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(chat)
                    .size(crate::theme::scaled(text::SMALL))
                    .color(p.text_secondary),
            )
            .truncate(),
        );
        ui.add(egui::Label::new(preview(entry)).truncate());
        ui.add(
            egui::Label::new(
                egui::RichText::new(status_words(entry))
                    .size(crate::theme::scaled(text::SMALL))
                    .color(p.text_secondary),
            )
            .wrap(),
        );
        // What is on its way can only be waited for.
        if matches!(entry.state, OutboxState::Sending | OutboxState::Deleting) {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            if let OutboxState::AskTime(ttl_ms) = entry.state {
                let time = crate::conversation::vanish_ui::duration_text(ttl_ms);
                if Button::secondary(&tf("outbox.send_timed", &[("t", &time)]))
                    .show(ui)
                    .clicked()
                {
                    actions.push(OutboxAction::SendWithTime(id, ttl_ms));
                }
                if Button::secondary(t("outbox.send_untimed"))
                    .show(ui)
                    .clicked()
                {
                    actions.push(OutboxAction::SendWithTime(id, 0));
                }
            } else if entry.state != OutboxState::Waiting {
                let words = if entry.state == OutboxState::Held {
                    t("outbox.send")
                } else {
                    t("outbox.retry")
                };
                if Button::secondary(words).show(ui).clicked() {
                    actions.push(OutboxAction::Retry(id));
                }
            }
            // The text goes back into the input of its own chat.
            if entry.editable.is_some() && Some(&entry.conv) == conv {
                let button = Button::secondary(t("outbox.edit")).enabled(draft_empty);
                if button.show(ui).clicked() {
                    *edit = Some(id);
                }
            }
            if Button::danger(t("common.delete")).show(ui).clicked() {
                actions.push(OutboxAction::Delete(id));
            }
        });
    });
}

#[cfg(test)]
mod tests;
