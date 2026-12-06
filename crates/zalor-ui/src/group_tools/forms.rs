//! The creation and edit dialogs, laid out like Zalo PC's (`docs/re/group-tools.md` §2–4):
//!
//! - "Create poll": question (200 characters), options ("Option N", "+ Add option", 2..=30), then
//!   the settings: deadline ("No due date" or a time), pin, multiple choice, adding options,
//!   hide results until voted, hide voters.
//! - "Create reminder" / "Edit reminder": content, time chips (15 min, 30 min, 9:00 tomorrow,
//!   other), repeat.
//! - "Create note" / "Edit note": content (3000 characters) and "Pin to the top of the chat".

use crate::i18n::{t, tf};
use egui::{Context, RichText, Ui};
use zalor_model::group_tools::{
    POLL_MAX_OPTIONS, POLL_MAX_QUESTION, PollDraft, ReminderDraft, Repeat, TOPIC_MAX_TEXT,
    clean_note,
};
use zalor_model::{Command, ConvId, State, Timestamp, ToolCommand, UserId};

use super::cards::{PollAction, poll_widget};
use super::time::{Quick, TimeInput};
use super::{Intent, ToolDialog};
use crate::{modal, theme};

/// The poll creation form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollForm {
    pub draft: PollDraft,
    pub has_deadline: bool,
    pub deadline: TimeInput,
    pub error: Option<String>,
}

impl Default for PollForm {
    fn default() -> Self {
        Self {
            draft: PollDraft::default(),
            has_deadline: false,
            // PC adds 15 minutes to the first pick.
            deadline: TimeInput {
                quick: Quick::In15,
                ..TimeInput::default()
            },
            error: None,
        }
    }
}

impl PollForm {
    /// The command to send, or why not.
    pub fn submit(&self, conv: &ConvId, now: Timestamp) -> Result<Command, String> {
        let mut draft = self.draft.clone();
        draft.deadline = if self.has_deadline {
            Some(self.deadline.resolve(now).ok_or(t("tools.err_deadline"))?)
        } else {
            None
        };
        let draft = draft.cleaned(now).map_err(|e| e.text())?;
        Ok(Command::GroupTools(ToolCommand::CreatePoll {
            conv: conv.clone(),
            draft,
        }))
    }
}

/// The reminder form (create or edit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReminderForm {
    /// `(id, creator)` when editing.
    pub editing: Option<(String, UserId)>,
    pub title: String,
    /// Kept from the reminder (PC's dialog has no emoji picker; new ones get ⏰).
    pub emoji: String,
    pub time: TimeInput,
    pub repeat: Repeat,
    pub error: Option<String>,
}

impl Default for ReminderForm {
    fn default() -> Self {
        Self {
            editing: None,
            title: String::new(),
            emoji: "⏰".to_owned(),
            time: TimeInput::default(),
            repeat: Repeat::None,
            error: None,
        }
    }
}

impl ReminderForm {
    pub fn submit(&self, conv: &ConvId, now: Timestamp) -> Result<Command, String> {
        let at = self.time.resolve(now).ok_or(t("tools.err_time"))?;
        let draft = ReminderDraft {
            title: self.title.clone(),
            emoji: self.emoji.clone(),
            at,
            repeat: self.repeat,
        }
        .cleaned(now)
        .map_err(|e| e.text())?;
        let conv = conv.clone();
        Ok(Command::GroupTools(match &self.editing {
            None => ToolCommand::CreateReminder { conv, draft },
            Some((id, creator)) => ToolCommand::EditReminder {
                conv,
                id: id.clone(),
                creator: creator.clone(),
                draft,
            },
        }))
    }
}

/// The note form (create, or view and edit).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteForm {
    pub editing: Option<String>,
    pub text: String,
    pub pin: bool,
    /// The pin state when the dialog opened (an edit sends a pin change only if it changed).
    pub was_pinned: bool,
    pub error: Option<String>,
}

impl NoteForm {
    pub fn submit(&self, conv: &ConvId) -> Result<Command, String> {
        let text = clean_note(&self.text).map_err(|e| e.text())?;
        let conv = conv.clone();
        Ok(Command::GroupTools(match &self.editing {
            None => ToolCommand::CreateNote {
                conv,
                text,
                pin: self.pin,
            },
            Some(id) => ToolCommand::EditNote {
                conv,
                id: id.clone(),
                text,
                pin: (self.pin != self.was_pinned).then_some(self.pin),
            },
        }))
    }
}

fn heading(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(text)
            .font(theme::semibold(14.0))
            .color(p.text),
    );
}

fn error(ui: &mut Ui, error: Option<&String>) {
    if let Some(e) = error {
        let p = theme::palette(ui);
        ui.label(RichText::new(e).size(13.0).color(p.error));
    }
}

/// Cancel and the main button, right-aligned. Returns `(cancel, submit)`.
fn footer(ui: &mut Ui, submit: &str) -> (bool, bool) {
    let mut out = (false, false);
    ui.add_space(8.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let p = theme::palette(ui);
        out.1 = ui
            .add(egui::Button::new(RichText::new(submit).color(p.on_primary)).fill(p.primary))
            .clicked();
        out.0 = ui.button(t("common.cancel")).clicked();
    });
    out
}

fn body<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            f(ui)
        })
        .inner
}

/// What a dialog decided this frame.
pub enum Outcome {
    Open,
    Close,
    /// Send this and close.
    Send(Command),
    /// Close and do this.
    Then(Intent),
}

fn poll_form(ui: &mut Ui, form: &mut PollForm, conv: &ConvId, now: Timestamp) -> Outcome {
    body(ui, |ui| {
        heading(ui, t("tools.poll_question"));
        ui.add(
            egui::TextEdit::multiline(&mut form.draft.question)
                .id_salt("poll-question")
                .hint_text(t("tools.enter_question"))
                .char_limit(POLL_MAX_QUESTION)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        ui.label(
            RichText::new(format!(
                "{}/{POLL_MAX_QUESTION}",
                form.draft.question.chars().count()
            ))
            .size(11.0)
            .weak(),
        );
        heading(ui, t("tools.options"));
        let mut remove = None;
        let count = form.draft.options.len();
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .id_salt("poll-options")
            .show(ui, |ui| {
                for (i, option) in form.draft.options.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(option)
                                .id_salt(("poll-option", i))
                                .hint_text(tf("tools.option_n", &[("n", &(i + 1).to_string())]))
                                .desired_width(ui.available_width() - 32.0),
                        );
                        if count > 2
                            && ui
                                .small_button("✕")
                                .on_hover_text(t("common.remove"))
                                .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                }
            });
        if let Some(i) = remove {
            form.draft.options.remove(i);
        }
        if form.draft.options.len() < POLL_MAX_OPTIONS
            && ui.link(t("tools.add_option_plus")).clicked()
        {
            form.draft.options.push(String::new());
        }
        ui.separator();
        ui.checkbox(&mut form.has_deadline, t("tools.set_deadline"));
        if form.has_deadline {
            form.deadline.show(ui, "poll-deadline");
        } else {
            ui.weak(t("tools.no_due"));
        }
        heading(ui, t("tools.advanced"));
        ui.checkbox(&mut form.draft.pin, t("tools.pin_top"));
        ui.checkbox(&mut form.draft.multi, t("tools.multi_select"));
        ui.add_enabled_ui(!form.draft.hide_results, |ui| {
            let mut allow = form.draft.allow_add && !form.draft.hide_results;
            if ui.checkbox(&mut allow, t("tools.members_add")).changed() {
                form.draft.allow_add = allow;
            }
        });
        heading(ui, t("tools.anonymous"));
        ui.checkbox(&mut form.draft.hide_results, t("tools.hide_until"));
        ui.checkbox(&mut form.draft.anonymous, t("tools.hide_voters"));
        error(ui, form.error.as_ref());
        match footer(ui, t("tools.create_poll")) {
            (true, _) => Outcome::Close,
            (_, true) => match form.submit(conv, now) {
                Ok(c) => Outcome::Send(c),
                Err(e) => {
                    form.error = Some(e);
                    Outcome::Open
                }
            },
            _ => Outcome::Open,
        }
    })
}

fn reminder_form(ui: &mut Ui, form: &mut ReminderForm, conv: &ConvId, now: Timestamp) -> Outcome {
    body(ui, |ui| {
        heading(ui, t("tools.content"));
        ui.add(
            egui::TextEdit::multiline(&mut form.title)
                .id_salt("reminder-title")
                .hint_text(t("tools.enter_content_link"))
                .char_limit(TOPIC_MAX_TEXT)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        heading(ui, t("tools.select_time"));
        form.time.show(ui, "reminder-time");
        if let Some(at) = form.time.resolve(now) {
            ui.weak(super::time::when(at));
        }
        heading(ui, t("tools.repeat"));
        egui::ComboBox::from_id_salt("reminder-repeat")
            .selected_text(form.repeat.label())
            .show_ui(ui, |ui| {
                for r in Repeat::ALL {
                    ui.selectable_value(&mut form.repeat, r, r.label());
                }
            });
        error(ui, form.error.as_ref());
        let label = if form.editing.is_some() {
            t("tools.save_changes")
        } else {
            t("tools.create_reminder")
        };
        match footer(ui, label) {
            (true, _) => Outcome::Close,
            (_, true) => match form.submit(conv, now) {
                Ok(c) => Outcome::Send(c),
                Err(e) => {
                    form.error = Some(e);
                    Outcome::Open
                }
            },
            _ => Outcome::Open,
        }
    })
}

fn note_form(ui: &mut Ui, form: &mut NoteForm, conv: &ConvId) -> Outcome {
    body(ui, |ui| {
        heading(ui, t("tools.content"));
        ui.add(
            egui::TextEdit::multiline(&mut form.text)
                .id_salt("note-text")
                .hint_text(t("tools.enter_content"))
                .char_limit(TOPIC_MAX_TEXT)
                .desired_rows(6)
                .desired_width(f32::INFINITY),
        );
        ui.checkbox(&mut form.pin, t("tools.pin_top"));
        error(ui, form.error.as_ref());
        let label = if form.editing.is_some() {
            t("common.save")
        } else {
            t("tools.create_note")
        };
        match footer(ui, label) {
            (true, _) => Outcome::Close,
            (_, true) => match form.submit(conv) {
                Ok(c) => Outcome::Send(c),
                Err(e) => {
                    form.error = Some(e);
                    Outcome::Open
                }
            },
            _ => Outcome::Open,
        }
    })
}

/// Poll details: the widget, the voters of each option, adding an option and locking.
fn poll_details(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    poll: i64,
    new_option: &mut String,
    now: Timestamp,
) -> Outcome {
    body(ui, |ui| {
        let Some(p) = state.group_tools().board(conv).and_then(|b| b.poll(poll)) else {
            ui.weak(t("tools.poll_not_loaded"));
            return Outcome::Open;
        };
        let mut outcome = Outcome::Open;
        egui::ScrollArea::vertical()
            .max_height(420.0)
            .id_salt("poll-details")
            .show(ui, |ui| {
                if let Some(a) = poll_widget(ui, p, now)
                    && a != PollAction::Details
                {
                    outcome = Outcome::Then(super::cards::poll_intent(conv, poll, a));
                }
                ui.separator();
                if p.anonymous {
                    ui.weak(t("tools.voters_hidden"));
                } else if p.results().visible {
                    for o in &p.options {
                        ui.label(
                            RichText::new(format!("{} · {}", o.content, o.votes))
                                .font(theme::semibold(13.0)),
                        );
                        if o.voters.is_empty() {
                            ui.weak(t("common.nobody"));
                        }
                        for v in &o.voters {
                            ui.label(format!("   {}", state.display_name(v)));
                        }
                    }
                } else {
                    ui.weak(t("tools.vote_to_see"));
                }
            });
        if p.allow_add && p.is_open(now) {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(new_option)
                        .id_salt("poll-new-option")
                        .hint_text(t("tools.add_option"))
                        .desired_width(ui.available_width() - 60.0),
                );
                if ui.button(t("common.add")).clicked() && !new_option.trim().is_empty() {
                    outcome = Outcome::Then(Intent::AddOption {
                        conv: conv.clone(),
                        poll,
                        text: std::mem::take(new_option),
                    });
                }
            });
        }
        let me = state.account().map(|a| &a.user_id);
        ui.horizontal(|ui| {
            if ui.button(t("common.refresh")).clicked() {
                outcome = Outcome::Then(Intent::Refresh {
                    conv: conv.clone(),
                    poll,
                });
            }
            // The server checks who may lock (creator or admin); zalor offers it to the creator.
            if !p.closed
                && me == Some(&p.creator)
                && ui
                    .button(t("tools.lock_poll"))
                    .on_hover_text(t("tools.end_voting"))
                    .clicked()
            {
                outcome = Outcome::Then(Intent::Lock {
                    conv: conv.clone(),
                    poll,
                });
            }
        });
        outcome
    })
}

fn reminder_info(ui: &mut Ui, state: &State, conv: &ConvId, id: &str) -> Outcome {
    body(ui, |ui| {
        let board = state.group_tools().board(conv);
        if let Some(r) = board.and_then(|b| b.reminder(id)) {
            ui.label(RichText::new(&r.title).font(theme::semibold(15.0)));
        }
        match board.and_then(|b| b.responses.get(id)) {
            None => {
                ui.weak(t("common.loading"));
            }
            Some((accepted, declined)) => {
                for (title, list) in [
                    (t("tools.joined"), accepted),
                    (t("tools.declined"), declined),
                ] {
                    heading(ui, &format!("{title} ({})", list.len()));
                    for u in list {
                        ui.label(format!("   {}", state.display_name(u)));
                    }
                }
            }
        }
        if footer(ui, t("common.close")) == (false, false) {
            Outcome::Open
        } else {
            Outcome::Close
        }
    })
}

fn confirm_delete(ui: &mut Ui, conv: &ConvId, id: &str) -> Outcome {
    body(ui, |ui| {
        ui.label(t("tools.delete_reminder_q"));
        match footer(ui, t("common.delete")) {
            (true, _) => Outcome::Close,
            (_, true) => Outcome::Then(Intent::RemoveReminder {
                conv: conv.clone(),
                id: id.to_owned(),
            }),
            _ => Outcome::Open,
        }
    })
}

/// Shows `dialog`. Returns what it decided.
pub fn show(ctx: &Context, dialog: &mut ToolDialog, state: &State, now: Timestamp) -> Outcome {
    let (outcome, closed) = match dialog {
        ToolDialog::CreatePoll { conv, form } => modal::show(
            ctx,
            "zalor-create-poll",
            t("tools.create_poll"),
            440.0,
            true,
            |ui| poll_form(ui, form, conv, now),
        ),
        ToolDialog::Poll {
            conv,
            poll,
            new_option,
        } => modal::show(ctx, "zalor-poll", t("parts.poll"), 440.0, true, |ui| {
            poll_details(ui, state, conv, *poll, new_option, now)
        }),
        ToolDialog::Reminder { conv, form } => {
            let title = if form.editing.is_some() {
                t("tools.edit_reminder")
            } else {
                t("tools.create_reminder")
            };
            modal::show(ctx, "zalor-reminder", title, 440.0, true, |ui| {
                reminder_form(ui, form, conv, now)
            })
        }
        ToolDialog::ReminderInfo { conv, id } => modal::show(
            ctx,
            "zalor-reminder-info",
            t("model.reminder"),
            380.0,
            true,
            |ui| reminder_info(ui, state, conv, id),
        ),
        ToolDialog::ConfirmDelete { conv, id } => modal::show(
            ctx,
            "zalor-reminder-delete",
            t("tools.delete_reminder"),
            380.0,
            true,
            |ui| confirm_delete(ui, conv, id),
        ),
        ToolDialog::Note { conv, form } => {
            let title = if form.editing.is_some() {
                t("tools.edit_note")
            } else {
                t("tools.create_note")
            };
            modal::show(ctx, "zalor-note", title, 440.0, true, |ui| {
                note_form(ui, form, conv)
            })
        }
    };
    if closed && matches!(outcome, Outcome::Open) {
        Outcome::Close
    } else {
        outcome
    }
}
