//! Polls, reminders and notes in the UI (`docs/re/group-tools.md`).
//!
//! [`GroupToolsUi`] owns the open tool dialog. The app calls [`GroupToolsUi::show`] once per
//! frame (dialogs, due-reminder cards, loading the board of the open conversation) and passes
//! the [`Intent`]s that the info-panel sections ([`cards::polls_section`],
//! [`cards::reminders_section`], [`cards::notes_section`]) and the message log return to
//! [`GroupToolsUi::handle`].
//!
//! The composer's "more" menu maps onto [`GroupToolsUi::open`]: `ComposerAction::CreatePoll`
//! → [`ToolKind::Poll`], `CreateReminder` → [`ToolKind::Reminder`], `CreateNote` →
//! [`ToolKind::Note`]. Polls and notes are refused outside groups, as Zalo PC only offers them
//! there.

pub mod board;
pub mod cards;
pub mod forms;
mod poll_form;
pub mod time;

use crate::components::icon_button::IconButton;
use crate::i18n::t;
use crate::tokens::{pad, radius, size, space};
use egui::{Align2, Context, RichText, vec2};
use zalor_model::group_tools::{Note, PollId, Reminder};
use zalor_model::{ConvId, Timestamp, ToolCommand};

use crate::model::ModelCore;
use crate::{icons, theme, time_fmt};

use forms::{NoteForm, Outcome, PollForm, ReminderForm};
use time::{Quick, TimeInput};

/// Which tool to create.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Poll,
    Reminder,
    Note,
}

/// An open tool dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolDialog {
    Board {
        conv: ConvId,
        view: board::BoardView,
    },
    CreatePoll {
        conv: ConvId,
        form: PollForm,
    },
    /// Poll details: voters, add an option, lock.
    Poll {
        conv: ConvId,
        poll: PollId,
        new_option: String,
    },
    Reminder {
        conv: ConvId,
        form: ReminderForm,
    },
    ReminderInfo {
        conv: ConvId,
        id: String,
    },
    ConfirmDelete {
        conv: ConvId,
        id: String,
    },
    Note {
        conv: ConvId,
        form: NoteForm,
    },
}

impl ToolDialog {
    pub fn create_poll(conv: &ConvId) -> Self {
        Self::CreatePoll {
            conv: conv.clone(),
            form: PollForm::default(),
        }
    }

    pub fn create_reminder(conv: &ConvId) -> Self {
        Self::Reminder {
            conv: conv.clone(),
            form: ReminderForm::default(),
        }
    }

    pub fn edit_reminder(conv: &ConvId, r: &Reminder) -> Self {
        Self::Reminder {
            conv: conv.clone(),
            form: ReminderForm {
                editing: Some((r.id.clone(), r.creator.clone())),
                title: r.title.clone(),
                emoji: r.emoji.clone(),
                time: TimeInput::at(r.start, Quick::Other),
                repeat: r.repeat,
                only_me: r.only_me,
                error: None,
            },
        }
    }

    pub fn create_note(conv: &ConvId) -> Self {
        Self::Note {
            conv: conv.clone(),
            form: NoteForm::default(),
        }
    }

    pub fn edit_note(conv: &ConvId, n: &Note) -> Self {
        Self::Note {
            conv: conv.clone(),
            form: NoteForm {
                editing: Some(n.id.clone()),
                text: n.title.clone(),
                pin: n.pinned,
                was_pinned: n.pinned,
                error: None,
            },
        }
    }
}

impl ToolDialog {
    /// The kind and conversation of a creation dialog (not an edit); `None` for the others.
    fn creates(&self) -> Option<(ToolKind, &ConvId)> {
        match self {
            Self::CreatePoll { conv, .. } => Some((ToolKind::Poll, conv)),
            Self::Reminder { conv, form } if form.editing.is_none() => {
                Some((ToolKind::Reminder, conv))
            }
            Self::Note { conv, form } if form.editing.is_none() => Some((ToolKind::Note, conv)),
            _ => None,
        }
    }
}

/// Whether the account may create a `kind` in `conv`: a group may reserve polls, and notes and
/// reminders, to its owner and admins (`lockCreatePoll`, `lockCreatePost`).
pub fn may_create(state: &zalor_model::State, kind: ToolKind, conv: &ConvId) -> bool {
    let action = match kind {
        ToolKind::Poll => zalor_model::group_admin::Action::CreatePoll,
        ToolKind::Note | ToolKind::Reminder => zalor_model::group_admin::Action::CreateNote,
    };
    state.may(conv, action)
}

/// Something the user asked for in a tool widget.
#[derive(Clone, PartialEq, Eq)]
pub enum Intent {
    Open(ToolDialog),
    Vote {
        conv: ConvId,
        poll: PollId,
        option: i64,
    },
    Unvote {
        conv: ConvId,
        poll: PollId,
    },
    AddOption {
        conv: ConvId,
        poll: PollId,
        text: String,
    },
    Refresh {
        conv: ConvId,
        poll: PollId,
    },
    Lock {
        conv: ConvId,
        poll: PollId,
    },
    Share {
        conv: ConvId,
        poll: PollId,
    },
    Respond {
        conv: ConvId,
        id: String,
        accept: bool,
    },
    RemoveReminder {
        conv: ConvId,
        id: String,
    },
    AddToCalendar {
        conv: ConvId,
        id: String,
    },
    /// Reload the board of `conv`.
    Reload {
        conv: ConvId,
    },
    /// Close the in-app card of a due reminder.
    DismissDue(usize),
}

zalo_redact::redacted_debug!(
    enum Intent {
        AddToCalendar,
        Share,
        Open,
        Vote,
        Unvote,
        AddOption,
        Refresh,
        Lock,
        Respond,
        RemoveReminder,
        Reload,
        DismissDue,
    }
);

/// The tool dialogs and the board loading of the open conversation.
#[derive(Default)]
pub struct GroupToolsUi {
    dialog: Option<ToolDialog>,
    /// The conversation whose board was asked for last.
    loaded_for: Option<ConvId>,
    /// Whether the "Create Poll" dialog's settings column was open when it was last shown: the
    /// next one opens the same way (kept for the session).
    poll_settings_open: bool,
}

impl GroupToolsUi {
    #[cfg_attr(not(test), expect(dead_code, reason = "for the composer and tests"))]
    pub fn dialog(&self) -> Option<&ToolDialog> {
        self.dialog.as_ref()
    }

    /// The open dialog, to fill in a form from a snapshot test.
    #[cfg(test)]
    pub(crate) fn dialog_mut(&mut self) -> Option<&mut ToolDialog> {
        self.dialog.as_mut()
    }

    /// Opens the creation dialog of `kind` for `conv` (the composer's "more" menu). Returns
    /// `false` (and opens nothing) for a poll or note outside a group.
    pub fn open(&mut self, core: &ModelCore, kind: ToolKind, conv: &ConvId) -> bool {
        let group = core
            .state()
            .conversation(conv)
            .is_some_and(zalor_model::Conversation::is_group);
        if !may_create(core.state(), kind, conv) {
            return false;
        }
        self.dialog = match kind {
            ToolKind::Poll if group => Some(self.new_poll_dialog(conv)),
            ToolKind::Note if group => Some(ToolDialog::create_note(conv)),
            ToolKind::Reminder => Some(ToolDialog::create_reminder(conv)),
            ToolKind::Poll | ToolKind::Note => return false,
        };
        true
    }

    /// A "Create Poll" dialog laid out as the last one was.
    fn new_poll_dialog(&self, conv: &ConvId) -> ToolDialog {
        let mut dialog = ToolDialog::create_poll(conv);
        if let ToolDialog::CreatePoll { form, .. } = &mut dialog {
            form.settings_open = self.poll_settings_open;
        }
        dialog
    }

    /// Runs `intent`.
    pub fn handle(&mut self, core: &mut ModelCore, intent: Intent) {
        let now = time_fmt::now();
        let me = core.state().account().map(|a| a.user_id.clone());
        let command = match intent {
            Intent::Open(dialog)
                if dialog
                    .creates()
                    .is_some_and(|(kind, conv)| !may_create(core.state(), kind, conv)) =>
            {
                None
            }
            Intent::Open(mut dialog) => {
                if let ToolDialog::CreatePoll { form, .. } = &mut dialog {
                    form.settings_open = self.poll_settings_open;
                }
                let follow = match &dialog {
                    ToolDialog::Poll { conv, poll, .. } => {
                        Some(zalor_model::Command::GroupTools(ToolCommand::RefreshPoll {
                            conv: conv.clone(),
                            poll: *poll,
                        }))
                    }
                    ToolDialog::ReminderInfo { conv, id } => Some(
                        zalor_model::Command::GroupTools(ToolCommand::LoadReminderResponses {
                            conv: conv.clone(),
                            id: id.clone(),
                        }),
                    ),
                    _ => None,
                };
                // Who has not voted needs the member list.
                if let ToolDialog::Poll { conv, .. } = &dialog {
                    let command = core.state_mut().request_group_members(conv);
                    core.dispatch_all(command);
                }
                self.dialog = Some(dialog);
                follow
            }
            Intent::Vote { conv, poll, option } => me.and_then(|me| {
                core.state_mut()
                    .group_tools_mut()
                    .vote(&me, &conv, poll, option, now)
            }),
            Intent::Unvote { conv, poll } => me.and_then(|me| {
                core.state_mut()
                    .group_tools_mut()
                    .unvote(&me, &conv, poll, now)
            }),
            Intent::AddOption { conv, poll, text } => core
                .state()
                .group_tools()
                .add_option(&conv, poll, &text, now),
            Intent::Refresh { conv, poll } => {
                Some(zalor_model::Command::GroupTools(ToolCommand::RefreshPoll {
                    conv,
                    poll,
                }))
            }
            Intent::Lock { conv, poll } => {
                Some(zalor_model::Command::GroupTools(ToolCommand::LockPoll {
                    conv,
                    poll,
                }))
            }
            Intent::Share { conv, poll } => {
                Some(zalor_model::Command::GroupTools(ToolCommand::SharePoll {
                    conv,
                    poll,
                }))
            }
            Intent::Respond { conv, id, accept } => core
                .state_mut()
                .group_tools_mut()
                .respond(&conv, &id, accept),
            Intent::RemoveReminder { conv, id } => core
                .state_mut()
                .group_tools_mut()
                .remove_reminder(&conv, &id),
            Intent::AddToCalendar { conv, id } => {
                add_to_calendar(core, &conv, &id, now);
                None
            }
            Intent::Reload { conv } => core.state_mut().group_tools_mut().load(&conv, true),
            Intent::DismissDue(i) => {
                core.state_mut().group_tools_mut().dismiss_due(i);
                None
            }
        };
        core.dispatch_all(command);
    }

    /// Per frame: loads the open conversation's board when it changes, shows the dialog and the
    /// due-reminder cards.
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        let active = core.state().active().cloned();
        if active != self.loaded_for {
            if let Some(conv) = &active {
                let command = core.state_mut().group_tools_mut().load(conv, false);
                core.dispatch_all(command);
            }
            self.loaded_for = active;
        }
        if let Some(dialog) = &mut self.dialog {
            let keep_open = matches!(dialog, ToolDialog::Poll { .. } | ToolDialog::Board { .. });
            let outcome = forms::show(ctx, dialog, core.state(), time_fmt::now());
            if let ToolDialog::CreatePoll { form, .. } = dialog {
                self.poll_settings_open = form.settings_open;
            }
            match outcome {
                Outcome::Open => {}
                Outcome::Close => self.dialog = None,
                Outcome::Send(command) => {
                    self.dialog = None;
                    core.dispatch(command);
                }
                Outcome::Then(intent) => {
                    if !keep_open || matches!(intent, Intent::Lock { .. }) {
                        self.dialog = None;
                    }
                    self.handle(core, intent);
                }
            }
        }
        if let Some(intent) = due_cards(ctx, core) {
            self.handle(core, intent);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn add_to_calendar(core: &ModelCore, conv: &ConvId, id: &str, now: Timestamp) {
    let board = core.state().group_tools().board(conv);
    let Some(r) = board.and_then(|b| b.reminder(id)) else {
        return;
    };
    // A phone's calendar is asked to add it, and shows it before saving.
    if let Some(platform) = crate::platform::get() {
        let rule = r.repeat.rule();
        platform.add_to_calendar(&crate::platform::CalendarEvent {
            title: r.title.clone(),
            begin_ms: r.start.millis(),
            repeat: rule
                .strip_prefix("RRULE:")
                .map(|rule| rule.trim_end_matches(';').to_owned()),
        });
        return;
    }
    let ics = r.to_ics(time::utc_offset_s(), now);
    if let Err(e) = crate::files::open_calendar_file(&ics) {
        log::warn!("could not write the calendar file: {e}");
    }
}

#[cfg(target_arch = "wasm32")]
fn add_to_calendar(_: &ModelCore, _: &ConvId, _: &str, _: Timestamp) {}

/// Cards for due reminders, bottom right, until dismissed.
fn due_cards(ctx: &Context, core: &ModelCore) -> Option<Intent> {
    let due = core.state().group_tools().due();
    if due.is_empty() {
        return None;
    }
    let mut out = None;
    egui::Area::new(egui::Id::unique("zalor-due-reminders"))
        .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -16.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let p = theme::palette(ui);
            for (i, d) in due.iter().enumerate().rev().take(3) {
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke((1.0, p.divider))
                    .corner_radius(radius::CARD)
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(pad::L)
                    .show(ui, |ui| {
                        let room = ui.ctx().content_rect().width() - 56.0;
                        ui.set_width(280.0_f32.min(room));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{} {}", icons::BELL, t("model.reminder")))
                                    .font(theme::semibold(size::ICON_SMALL))
                                    .color(p.primary),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let close = IconButton::new(icons::X, t("common.close"));
                                    if close.show(ui).clicked() {
                                        out = Some(Intent::DismissDue(i));
                                    }
                                },
                            );
                        });
                        let emoji = if d.emoji.is_empty() { "⏰" } else { &d.emoji };
                        ui.label(format!("{emoji} {}", d.title));
                        let place = core
                            .state()
                            .conversation(&d.conv)
                            .map_or(d.conv.as_str(), |c| c.name.as_str());
                        crate::components::note::muted(
                            ui,
                            format!("{place} · {}", time::when(d.at)),
                        );
                    });
                ui.add_space(space::S);
            }
        });
    out
}

/// The time the widgets compare against.
pub fn now() -> Timestamp {
    time_fmt::now()
}

#[cfg(test)]
mod tests;
