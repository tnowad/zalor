//! The creation and edit dialogs, laid out like Zalo PC's (`docs/re/group-tools.md` §2–4):
//!
//! - "Create Poll": see [`super::poll_form`] (question, options, and the settings column the gear
//!   opens).
//! - "Create reminder" / "Edit reminder": content, time chips (15 min, 30 min, 9:00 tomorrow,
//!   other), repeat.
//! - "Create note" / "Edit note": content (3000 characters) and "Pin to the top of the chat".

use crate::components::scroll::finger_scroll;
use crate::components::tabs;
use crate::i18n::{t, tf};
use crate::tokens::pad;
use egui::{Context, RichText, Ui};
use zalor_model::group_tools::{
    Poll, PollDraft, ReminderDraft, Repeat, TOPIC_MAX_TEXT, clean_note, weekday,
};
use zalor_model::{Command, ConvId, State, Timestamp, ToolCommand, UserId};

use super::cards::{PollAction, poll_widget};
use super::poll_form;
use super::time::{Quick, TimeInput};
use super::{Intent, ToolDialog};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, Footer};
use crate::components::dropdown::Dropdown;
use crate::components::loading;
use crate::components::text_area::TextArea;
use crate::components::text_field::TextField;
use crate::components::{radio, section, touch_rows};
use crate::tokens::{space, text};
use crate::{modal, theme};

/// The poll creation form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollForm {
    pub draft: PollDraft,
    pub has_deadline: bool,
    pub deadline: TimeInput,
    /// The right column (deadline and settings) is open: the gear in the footer.
    pub settings_open: bool,
    /// The month the deadline calendar shows (`None`: the picked date's, else this one).
    pub picker_month: Option<(i32, u32)>,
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
            settings_open: false,
            picker_month: None,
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
        let draft = draft
            .cleaned(now)
            .map_err(|e| crate::system_line::draft_error(&e))?;
        Ok(Command::GroupTools(ToolCommand::CreatePoll {
            conv: conv.clone(),
            draft,
        }))
    }
}

/// The reminder form (create or edit).
#[derive(Clone, PartialEq, Eq)]
pub struct ReminderForm {
    /// `(id, creator)` when editing.
    pub editing: Option<(String, UserId)>,
    pub title: String,
    /// Kept from the reminder (PC's dialog has no emoji picker; new ones get ⏰).
    pub emoji: String,
    pub time: TimeInput,
    pub repeat: Repeat,
    /// Groups only: nobody else is reminded.
    pub only_me: bool,
    pub error: Option<String>,
}

zalo_redact::redacted_debug!(
    struct ReminderForm {}
);

impl Default for ReminderForm {
    fn default() -> Self {
        Self {
            editing: None,
            title: String::new(),
            emoji: "⏰".to_owned(),
            time: TimeInput::default(),
            repeat: Repeat::None,
            only_me: false,
            error: None,
        }
    }
}

impl ReminderForm {
    pub fn submit(&self, conv: &ConvId, now: Timestamp) -> Result<Command, String> {
        let at = self.time.resolve(now).ok_or(t("tools.err_time"))?;
        match self.repeat {
            Repeat::WeeklyOn(0) => return Err(t("tools.err_days").to_owned()),
            // Its rule is not known, so saving would change it.
            Repeat::Custom => return Err(t("tools.err_custom").to_owned()),
            _ => {}
        }
        let draft = ReminderDraft {
            title: self.title.clone(),
            emoji: self.emoji.clone(),
            at,
            repeat: self.repeat,
            only_me: self.only_me,
        }
        .cleaned(now)
        .map_err(|e| crate::system_line::draft_error(&e))?;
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
#[derive(Clone, Default, PartialEq, Eq)]
pub struct NoteForm {
    pub editing: Option<String>,
    pub text: String,
    pub pin: bool,
    /// The pin state when the dialog opened (an edit sends a pin change only if it changed).
    pub was_pinned: bool,
    pub error: Option<String>,
}

zalo_redact::redacted_debug!(struct NoteForm { was_pinned });

impl NoteForm {
    pub fn submit(&self, conv: &ConvId) -> Result<Command, String> {
        let text = clean_note(&self.text).map_err(|e| crate::system_line::draft_error(&e))?;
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
    section::title(ui, text);
}

fn error(ui: &mut Ui, error: Option<&String>) {
    if let Some(e) = error {
        crate::components::note::error(ui, e);
    }
}

/// Cancel and the main button, right-aligned. Returns `(cancel, submit)`.
fn footer(ui: &mut Ui, submit: &str) -> (bool, bool) {
    let choice = Footer::new(submit).show(ui);
    (
        choice == Some(Choice::Cancel),
        choice == Some(Choice::Confirm),
    )
}

fn body<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::same(pad::XL))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::M;
            // Chips and the other egui widgets without a component.
            touch_rows(ui);
            f(ui)
        })
        .inner
}

/// What a dialog decided this frame.
#[derive(Default)]
pub enum Outcome {
    #[default]
    Open,
    Close,
    /// Send this and close.
    Send(Command),
    /// Close and do this.
    Then(Intent),
}

/// What a repeat is called.
pub fn repeat_label(r: Repeat) -> &'static str {
    t(match r {
        Repeat::None => "tools.rep_none",
        Repeat::Daily => "tools.rep_daily",
        Repeat::Weekly => "tools.rep_weekly",
        Repeat::WeeklyOn(_) => "tools.rep_weekly_days",
        Repeat::Monthly => "tools.rep_monthly",
        Repeat::Yearly => "tools.rep_yearly",
        Repeat::Custom => "tools.rep_custom",
    })
}

/// The short weekday names, Monday first.
pub const WEEKDAY_KEYS: [&str; 7] = [
    "tools.wd_mon",
    "tools.wd_tue",
    "tools.wd_wed",
    "tools.wd_thu",
    "tools.wd_fri",
    "tools.wd_sat",
    "tools.wd_sun",
];

/// The icons a reminder can have; the first is Zalo PC's.
const EMOJI: [&str; 8] = ["⏰", "🎂", "🎉", "📅", "💼", "🍜", "⚽", "💊"];

fn repeat_row(ui: &mut Ui, form: &mut ReminderForm, start: Option<Timestamp>) {
    // By kind: which weekdays are ticked does not make it another repeat.
    let options = Repeat::ALL.map(|r| (std::mem::discriminant(&r), repeat_label(r)));
    let mut kind = std::mem::discriminant(&form.repeat);
    if Dropdown::new("reminder-repeat", t("tools.repeat")).show(ui, &options, &mut kind)
        && let Some(r) = Repeat::ALL
            .into_iter()
            .find(|r| std::mem::discriminant(r) == kind)
    {
        form.repeat = match (r, start) {
            // The start's own day is picked already.
            (Repeat::WeeklyOn(_), Some(at)) => {
                Repeat::WeeklyOn(1 << weekday(at, super::time::utc_offset_s()))
            }
            _ => r,
        };
    }
    if let Repeat::WeeklyOn(days) = form.repeat {
        ui.horizontal_wrapped(|ui| {
            for (i, key) in WEEKDAY_KEYS.iter().enumerate() {
                let id = egui::Id::unique(("reminder-weekday", i));
                if Checkbox::new(id, days & (1 << i) != 0, t(key))
                    .show(ui)
                    .clicked()
                {
                    form.repeat = Repeat::WeeklyOn(days ^ (1 << i));
                }
            }
        });
    }
}

fn reminder_form(
    ui: &mut Ui,
    state: &State,
    form: &mut ReminderForm,
    conv: &ConvId,
    group: bool,
    now: Timestamp,
) {
    body(ui, |ui| {
        heading(ui, t("tools.content"));
        TextArea::new("reminder-title", t("tools.content"), &mut form.title)
            .hint(t("tools.enter_content_link"))
            .char_limit(TOPIC_MAX_TEXT)
            .show(ui);
        crate::e2ee::copy_line(ui, state, conv, "e2ee.copy_reminder");
        heading(ui, t("tools.select_time"));
        form.time.show(ui, "reminder-time");
        let at = form.time.resolve(now);
        if let Some(at) = at {
            crate::components::note::muted(ui, super::time::when(at));
        }
        if let Some(note) = super::time::zone_note(super::time::utc_offset_s()) {
            crate::components::note::muted(ui, note);
        }
        heading(ui, t("tools.repeat"));
        repeat_row(ui, form, at);
        heading(ui, t("tools.icon"));
        let icons = EMOJI.map(|e| (e, e));
        let mut icon = EMOJI
            .into_iter()
            .find(|e| *e == form.emoji)
            .unwrap_or_default();
        if tabs::show_wrapped(ui, "reminder-icon", &icons, &mut icon) {
            icon.clone_into(&mut form.emoji);
        }
        if group {
            heading(ui, t("tools.audience"));
            let audience = [(false, t("tools.everyone")), (true, t("tools.only_me"))];
            radio::show(ui, "reminder-audience", &audience, &mut form.only_me);
        }
        error(ui, form.error.as_ref());
    });
}

fn note_form(ui: &mut Ui, state: &State, form: &mut NoteForm, conv: &ConvId) {
    body(ui, |ui| {
        heading(ui, t("tools.content"));
        TextArea::new("note-text", t("tools.content"), &mut form.text)
            .hint(t("tools.enter_content"))
            .char_limit(TOPIC_MAX_TEXT)
            .rows(6)
            .show(ui);
        crate::e2ee::copy_line(ui, state, conv, "e2ee.copy_note");
        let id = egui::Id::unique("note-pin");
        if Checkbox::new(id, form.pin, t("tools.pin_top"))
            .show(ui)
            .clicked()
        {
            form.pin = !form.pin;
        }
        error(ui, form.error.as_ref());
    });
}

/// "Not voted yet (n)", folded, when the voters are known and the member list may be seen.
fn not_voted(ui: &mut Ui, state: &State, conv: &ConvId, poll: &Poll) {
    let members = state
        .composer()
        .members(conv)
        .filter(|_| state.may(conv, zalor_model::group_admin::Action::ViewMembers));
    let Some(missing) = members.and_then(|m| poll.not_voted(&m.members)) else {
        return;
    };
    if missing.is_empty() {
        return;
    }
    ui.add_space(space::S);
    let title = tf("tools.not_voted", &[("n", &missing.len().to_string())]);
    egui::CollapsingHeader::new(title)
        .id_salt("poll-not-voted")
        .show(ui, |ui| {
            for v in missing {
                ui.label(state.display_name(v));
            }
        });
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
            crate::components::note::muted(ui, t("tools.poll_not_loaded"));
            return Outcome::Open;
        };
        let mut outcome = Outcome::Open;
        let scrolled = egui::ScrollArea::vertical()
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
                    crate::components::note::muted(ui, t("tools.voters_hidden"));
                } else if p.results().visible {
                    for o in &p.options {
                        ui.label(
                            RichText::new(format!("{} · {}", o.content, o.votes))
                                .font(theme::semibold(text::SMALL)),
                        );
                        if o.voters.is_empty() {
                            crate::components::note::muted(ui, t("common.nobody"));
                        }
                        for v in &o.voters {
                            ui.label(format!("   {}", state.display_name(v)));
                        }
                    }
                } else {
                    crate::components::note::muted(ui, t("tools.vote_to_see"));
                }
                not_voted(ui, state, conv, p);
            });
        finger_scroll(ui, &scrolled);
        if p.allow_add && p.is_open(now) {
            let mut pressed = false;
            ui.horizontal(|ui| {
                let width = ui.available_width() - 96.0;
                ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                    TextField::new("poll-new-option", new_option)
                        .hint(t("tools.add_option"))
                        .show(ui);
                });
                pressed = Button::secondary(t("common.add")).show(ui).clicked();
            });
            if pressed && !new_option.trim().is_empty() {
                outcome = Outcome::Then(Intent::AddOption {
                    conv: conv.clone(),
                    poll,
                    text: std::mem::take(new_option),
                });
            }
        }
        let me = state.account().map(|a| &a.user_id);
        ui.horizontal_wrapped(|ui| {
            if Button::secondary(t("common.refresh")).show(ui).clicked() {
                outcome = Outcome::Then(Intent::Refresh {
                    conv: conv.clone(),
                    poll,
                });
            }
            if p.joined && p.is_open(now) && Button::secondary(t("tools.unvote")).show(ui).clicked()
            {
                outcome = Outcome::Then(super::cards::poll_intent(conv, poll, PollAction::Unvote));
            }
            if !p.closed
                && crate::front::one_press(&Button::secondary(t("tools.send_again")).show(ui))
            {
                outcome = Outcome::Then(Intent::Share {
                    conv: conv.clone(),
                    poll,
                });
            }
            // The server checks who may lock (creator or admin); zalor offers it to the creator.
            if !p.closed
                && me == Some(&p.creator)
                && Button::secondary(t("tools.lock_poll"))
                    .show(ui)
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

fn reminder_info(ui: &mut Ui, state: &State, conv: &ConvId, id: &str) {
    body(ui, |ui| {
        let board = state.group_tools().board(conv);
        if let Some(r) = board.and_then(|b| b.reminder(id)) {
            ui.label(RichText::new(&r.title).font(theme::semibold(text::SUBTITLE)));
        }
        match board.and_then(|b| b.responses.get(id)) {
            None => loading::show(ui, Some(t("common.loading"))),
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
    });
}

fn confirm_delete(ui: &mut Ui, conv: &ConvId, id: &str) -> Outcome {
    body(ui, |ui| {
        ui.label(t("tools.delete_reminder_q"));
        ui.add_space(space::M);
        match Footer::new(t("common.delete")).danger().flush().show(ui) {
            Some(Choice::Cancel) => Outcome::Close,
            Some(Choice::Confirm) => Outcome::Then(Intent::RemoveReminder {
                conv: conv.clone(),
                id: id.to_owned(),
            }),
            None => Outcome::Open,
        }
    })
}

/// The reminder form over its buttons.
fn reminder_dialog(
    ctx: &Context,
    state: &State,
    form: &mut ReminderForm,
    conv: &ConvId,
    group: bool,
    now: Timestamp,
) -> (Outcome, bool) {
    let (title, label) = if form.editing.is_some() {
        (t("tools.edit_reminder"), t("tools.save_changes"))
    } else {
        (t("tools.create_reminder"), t("tools.create_reminder"))
    };
    let (pressed, closed) = modal::show_form(
        ctx,
        "zalor-reminder",
        title,
        440.0,
        true,
        &mut *form,
        |ui, form| reminder_form(ui, state, form, conv, group, now),
        |ui, _| footer(ui, label),
    );
    let mut error = form.error.take();
    let outcome = decide(pressed, &mut error, || form.submit(conv, now));
    form.error = error;
    (outcome, closed)
}

/// The note form over its buttons.
fn note_dialog(
    ctx: &Context,
    state: &State,
    form: &mut NoteForm,
    conv: &ConvId,
) -> (Outcome, bool) {
    let (title, label) = if form.editing.is_some() {
        (t("tools.edit_note"), t("common.save"))
    } else {
        (t("tools.create_note"), t("tools.create_note"))
    };
    let (pressed, closed) = modal::show_form(
        ctx,
        "zalor-note",
        title,
        440.0,
        true,
        &mut *form,
        |ui, form| note_form(ui, state, form, conv),
        |ui, _| footer(ui, label),
    );
    let mut error = form.error.take();
    let outcome = decide(pressed, &mut error, || form.submit(conv));
    form.error = error;
    (outcome, closed)
}

/// What a form's `(cancel, submit)` buttons come to; a form that cannot be sent says why.
fn decide(
    pressed: (bool, bool),
    error: &mut Option<String>,
    submit: impl FnOnce() -> Result<Command, String>,
) -> Outcome {
    match pressed {
        (true, _) => Outcome::Close,
        (_, true) => submit().map_or_else(
            |e| {
                *error = Some(e);
                Outcome::Open
            },
            Outcome::Send,
        ),
        _ => Outcome::Open,
    }
}

/// Shows `dialog`. Returns what it decided.
pub fn show(ctx: &Context, dialog: &mut ToolDialog, state: &State, now: Timestamp) -> Outcome {
    let (outcome, closed) = match dialog {
        ToolDialog::Board { conv, view } => modal::show(
            ctx,
            "zalor-board",
            t("info.group_board"),
            480.0,
            true,
            |ui| {
                body(ui, |ui| {
                    super::board::show(ui, view, state, conv, now)
                        .into_iter()
                        .next()
                        .map_or(Outcome::Open, Outcome::Then)
                })
            },
        ),
        ToolDialog::CreatePoll { conv, form } => modal::show_form(
            ctx,
            "zalor-create-poll",
            t("tools.poll_dialog"),
            poll_form::width(form.settings_open),
            true,
            form,
            |ui, form| {
                poll_form::show(ui, form, now);
                crate::e2ee::copy_line(ui, state, conv, "e2ee.copy_poll");
            },
            |ui, form| poll_form::buttons(ui, form, conv, now),
        ),
        ToolDialog::Poll {
            conv,
            poll,
            new_option,
        } => modal::show(ctx, "zalor-poll", t("parts.poll"), 440.0, true, |ui| {
            poll_details(ui, state, conv, *poll, new_option, now)
        }),
        ToolDialog::Reminder { conv, form } => {
            let group = state
                .conversation(conv)
                .is_some_and(zalor_model::Conversation::is_group);
            reminder_dialog(ctx, state, form, conv, group, now)
        }
        ToolDialog::ReminderInfo { conv, id } => {
            let (pressed, closed) = modal::show_form(
                ctx,
                "zalor-reminder-info",
                t("model.reminder"),
                380.0,
                true,
                &mut (),
                |ui, ()| reminder_info(ui, state, conv, id),
                |ui, ()| Footer::new(t("common.close")).show(ui).is_some(),
            );
            let outcome = if pressed {
                Outcome::Close
            } else {
                Outcome::Open
            };
            (outcome, closed)
        }
        ToolDialog::ConfirmDelete { conv, id } => modal::show(
            ctx,
            "zalor-reminder-delete",
            t("tools.delete_reminder"),
            380.0,
            true,
            |ui| confirm_delete(ui, conv, id),
        ),
        ToolDialog::Note { conv, form } => note_dialog(ctx, state, form, conv),
    };
    if closed && matches!(outcome, Outcome::Open) {
        Outcome::Close
    } else {
        outcome
    }
}
