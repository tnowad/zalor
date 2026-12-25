//! The To-do board: the "To-do" rail section and the "Assign task" dialog (docs/re/todo.md).
//!
//! The board takes the chat list's place, as the original's `TODO_TAB` does:
//!
//! - Three tabs, `STR_I_ASSIGNED` (tasks the user made), `STR_TO_DO` (tasks for the user) and
//!   `STR_GROUP_TASK` (tasks the user follows); under them the sub-tabs `STR_NOT_COMPLETED` and
//!   `STR_COMPLETED_2` with their counts, and a menu with the filters `STR_OVERDUE_N`,
//!   `STR_NOT_RECEIVE_N` and `STR_RECEIVED_N` (`onUpdateList`, `getView`).
//! - Newest change first. An empty list says `STR_TODO_EMPTY_SCREEN_*` and `STR_TODO_LIST_EMPTY`,
//!   with "Assign task" on the first tab (`getEmptyUI`).
//! - A row opens to its actions: Accept (`STR_TODO_RECEIVE_TASK`), Complete
//!   (`STR_COMPLETE_TASK`), Reopen (`STR_REOPEN_TASK_ASSIGNEE`), Remind (`STR_REMIND_1`, the
//!   creator's), Jump to message and Delete (the creator's, after a confirmation).
//!
//! The "Assign task" dialog follows the editor's checks: content, an assignee and a due time not
//! in the past (`onConfirm`, `generateError`).

mod agenda;
pub(crate) mod calendar;

use calendar::DueFilter;

use crate::components::radio::Radio;
use crate::components::scroll::finger_scroll;
use crate::components::text_area::TextArea;
use crate::components::when_field::{self, WhenField};
use crate::tokens::text;
use chrono::{Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike};
use egui::{Context, RichText, Role, ScrollArea, Sense, Ui, WidgetInfo};
use zalor_model::todo::{Section, Tab};
use zalor_model::{
    ConvId, MsgId, NewTaskProblem, Schedule, State, Task, TaskDraft, TaskRepeat, TodoNotice,
    TodoStatus, UserId,
};

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{self, Choice, ConfirmDialog, Footer};
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{focus_ring, loading, menu_body, radio, section, tabs, touch_rows};
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::tokens::{radius, size, space};
use crate::{input_mode, modal, theme, time_fmt};

/// What the user asked the board to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenChat {
    pub conv: ConvId,
    /// The message the task was made from.
    pub msg: Option<MsgId>,
}

/// How long a toast stays.
/// Below this height under the title the whole board scrolls, not the rows alone.
const SHORT_PANE: f32 = 520.0;

const FLASH_SECONDS: f64 = 4.0;

/// The due date choices of the editor (`TODO_DATE_TYPE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DueChoice {
    #[default]
    None,
    Today,
    Tomorrow,
    NextWeek,
    Custom,
}

/// What is wrong with the editor's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Problem {
    Task(NewTaskProblem),
    NoConversation,
    BadDate,
}

/// The "Assign task" dialog's input.
#[derive(Default)]
struct Editor {
    conv: Option<ConvId>,
    text: String,
    description: String,
    assignees: Vec<UserId>,
    followers: Vec<UserId>,
    due: DueChoice,
    custom: String,
    problem: Option<Problem>,
    /// The conversation whose members were asked for.
    asked: Option<ConvId>,
    /// The conversation the assignee default was set for.
    seeded: Option<ConvId>,
    /// The task being edited, as it was (`None` for a new one).
    editing: Option<Task>,
    /// The reminder's time as typed; empty for none.
    remind: String,
    repeat: TaskRepeat,
}

zalo_redact::redacted_debug!(struct Editor { conv, asked, seeded });

/// The two sides of the section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    Tasks,
    Agenda,
}

/// The board's own state.
#[derive(Debug)]
pub struct TodoUi {
    /// "Catch up" was asked for.
    catch_up: bool,
    view: View,
    agenda: agenda::AgendaUi,
    tab: Tab,
    section: Section,
    selected: Option<String>,
    editor: Option<Editor>,
    confirm_delete: Option<String>,
    flash: Option<(String, f64)>,
    /// "Search To-Do" (`STR_SEARCH_TODO`).
    search: String,
    due: DueFilter,
    /// The month view, with its chosen day.
    month: Option<NaiveDate>,
}

impl Default for TodoUi {
    fn default() -> Self {
        Self {
            catch_up: false,
            view: View::default(),
            agenda: agenda::AgendaUi::default(),
            tab: Tab::Received,
            section: Section::Doing,
            selected: None,
            editor: None,
            confirm_delete: None,
            flash: None,
            search: String::new(),
            due: DueFilter::Any,
            month: None,
        }
    }
}

/// The toast for `notice`: the PC client's own texts.
fn notice_text(notice: TodoNotice) -> &'static str {
    match notice {
        TodoNotice::Created => t("todo.toast.created"),
        TodoNotice::CannotAssign => t("todo.toast.cannot_assign"),
        TodoNotice::CreateFailed => t("todo.toast.create_failed"),
        TodoNotice::CreateSendFailed => t("todo.toast.send_failed"),
        TodoNotice::NotFound => t("todo.toast.not_found"),
        TodoNotice::NotAllowed => t("todo.toast.not_allowed"),
        TodoNotice::UpdateFailed => t("todo.toast.update_failed"),
        TodoNotice::Done => t("todo.toast.done"),
        TodoNotice::Accepted => t("todo.toast.accepted"),
        TodoNotice::Reopened => t("todo.toast.reopened"),
        TodoNotice::Reminded => t("todo.toast.reminded"),
        TodoNotice::Updated => t("todo.toast.updated"),
    }
}

/// The problem's text in the editor.
fn problem_text(problem: Problem) -> &'static str {
    match problem {
        Problem::Task(NewTaskProblem::NoContent) => t("todo.err.content"),
        Problem::Task(NewTaskProblem::NoAssignee) => t("todo.err.assignee"),
        Problem::Task(NewTaskProblem::DueInPast) => t("todo.err.past"),
        Problem::Task(NewTaskProblem::ReminderInPast) => t("todo.err.remind_past"),
        Problem::Task(NewTaskProblem::ReminderAfterDue) => t("todo.err.remind_after_due"),
        Problem::Task(NewTaskProblem::Same) => t("todo.err.same"),
        Problem::NoConversation => t("todo.err.conv"),
        Problem::BadDate => t("when.bad"),
    }
}

fn local_ms(at: NaiveDateTime) -> Option<i64> {
    Local
        .from_local_datetime(&at)
        .single()
        .map(|d| d.timestamp_millis())
}

/// End of the day `date` (23:59), the time the quick choices stand for. The original's
/// `TODAY`/`TOMORROW`/`NEXT_WEEK` times were not read; this is zalor's choice.
fn end_of_day(date: NaiveDate) -> Option<i64> {
    local_ms(date.and_time(NaiveTime::from_hms_opt(23, 59, 0)?))
}

/// The due time of `choice` in Unix milliseconds, `Err` for text that is no date.
fn due_ms(choice: DueChoice, custom: &str, today: NaiveDate) -> Result<Option<i64>, ()> {
    match choice {
        DueChoice::None => Ok(None),
        DueChoice::Today => Ok(end_of_day(today)),
        DueChoice::Tomorrow => Ok(end_of_day(today + Duration::days(1))),
        DueChoice::NextWeek => Ok(end_of_day(today + Duration::days(7))),
        // A day typed without a time is due at its end, as the quick choices are.
        DueChoice::Custom => {
            let now = chrono::Local::now().naive_local();
            NaiveTime::from_hms_opt(23, 59, 0)
                .and_then(|end| when_field::read(custom, now, end))
                .and_then(local_ms)
                .map(Some)
                .ok_or(())
        }
    }
}

fn parse_time(text: &str) -> Option<i64> {
    let now = chrono::Local::now().naive_local();
    let nine = NaiveTime::from_hms_opt(9, 0, 0)?;
    when_field::read(text, now, nine).and_then(local_ms)
}

fn typed(ms: i64) -> String {
    time_fmt::local_naive(zalor_model::Timestamp(ms)).map_or_else(String::new, when_field::written)
}

/// `text` as a time, keeping `old` (with its seconds) while the text still says it.
fn keep_or_parse(text: &str, old: Option<i64>) -> Option<i64> {
    match old {
        // However the same time is written.
        Some(ms) if parse_time(text) == parse_time(&typed(ms)) => Some(ms),
        _ => parse_time(text),
    }
}

/// The reminder the editor's two fields say; `old` is the edited task's, kept as it is (cron
/// text and all) while neither field changes it. `Err` for text that is no date.
fn schedule_of(
    remind: &str,
    repeat: TaskRepeat,
    old: Option<&Schedule>,
) -> Result<Option<Schedule>, ()> {
    if remind.trim().is_empty() {
        return Ok(None);
    }
    let start = keep_or_parse(remind, old.map(|s| s.start)).ok_or(())?;
    if let Some(old) = old.filter(|o| o.start == start && o.repeat() == repeat) {
        return Ok(Some(old.clone()));
    }
    let at = time_fmt::local_naive(zalor_model::Timestamp(start)).ok_or(())?;
    Ok(Some(Schedule::new(start, at.hour(), at.minute(), repeat)))
}

/// Whether a task matches the search box: its text, description or a person on it.
fn matches(state: &State, task: &Task, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let has = |s: &str| s.to_lowercase().contains(&query);
    has(&task.content)
        || has(&task.description)
        || has(state.display_name(&task.creator))
        || task
            .assignees
            .iter()
            .any(|a| has(state.display_name(&a.user)))
}

fn clock(ms: i64) -> String {
    time_fmt::local_naive(zalor_model::Timestamp(ms))
        .map_or_else(String::new, |d| crate::locale_fmt::date_clock(&d))
}

fn status_text(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Waiting => t("todo.status.open"),
        TodoStatus::InProcess => t("todo.status.accepted"),
        TodoStatus::Done => t("todo.status.done"),
    }
}

/// The names of `users`, comma separated.
fn names(state: &State, users: impl Iterator<Item = UserId>) -> String {
    users
        .map(|u| state.display_name(&u).to_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The empty-list text of `tab` and `section` (`getEmptyUI`); none for the filters.
fn empty_text(tab: Tab, section: Section) -> Option<&'static str> {
    let n = match section {
        Section::Doing => 1,
        Section::Done => 2,
        Section::Overdue => 3,
        _ => return None,
    };
    Some(match (tab, n) {
        (Tab::Assigned, 1) => t("todo.empty.assigned.1"),
        (Tab::Assigned, 2) => t("todo.empty.assigned.2"),
        (Tab::Assigned, _) => t("todo.empty.assigned.3"),
        (Tab::Received, 1) => t("todo.empty.received.1"),
        (Tab::Received, 2) => t("todo.empty.received.2"),
        (Tab::Received, _) => t("todo.empty.received.3"),
        (Tab::Follow, 1) => t("todo.empty.follow.1"),
        (Tab::Follow, 2) => t("todo.empty.follow.2"),
        (Tab::Follow, _) => t("todo.empty.follow.3"),
    })
}

impl TodoUi {
    /// Opens the editor in `conv` (the open chat, when there is one).
    pub fn open_editor(&mut self, conv: Option<ConvId>) {
        self.editor = Some(Editor {
            conv,
            ..Editor::default()
        });
    }

    /// Opens the editor on a message's text (its menu's "Assign task"), with `assignees`
    /// already ticked (empty: the account, as for a blank task).
    pub fn open_editor_with(&mut self, conv: ConvId, text: String, assignees: Vec<UserId>) {
        let seeded = (!assignees.is_empty()).then(|| conv.clone());
        self.editor = Some(Editor {
            conv: Some(conv),
            text,
            assignees,
            seeded,
            ..Editor::default()
        });
    }

    /// Opens the editor on a task of the account's own.
    fn open_edit(&mut self, task: Task) {
        self.editor = Some(Editor {
            conv: task.conv.clone(),
            text: task.content.clone(),
            description: task.description.clone(),
            assignees: task.assignees.iter().map(|a| a.user.clone()).collect(),
            followers: task.watchers.clone(),
            due: if task.due.is_some() {
                DueChoice::Custom
            } else {
                DueChoice::None
            },
            custom: task.due.map(typed).unwrap_or_default(),
            remind: task
                .schedule
                .as_ref()
                .map(|s| typed(s.start))
                .unwrap_or_default(),
            repeat: task
                .schedule
                .as_ref()
                .map(Schedule::repeat)
                .unwrap_or_default(),
            // The conversation's defaults must not replace the task's people.
            seeded: task.conv.clone(),
            editing: Some(task),
            ..Editor::default()
        });
    }

    pub(crate) fn take_catch_up(&mut self) -> bool {
        std::mem::take(&mut self.catch_up)
    }

    #[cfg(test)]
    pub(crate) fn show_agenda(&mut self) {
        self.view = View::Agenda;
    }

    /// The board, in the chat list's place. Returns the chat to open, if a row asked for it.
    pub fn pane(&mut self, ui: &mut Ui, core: &mut ModelCore) -> Option<OpenChat> {
        if let Some(command) = core.state_mut().request_todos(false) {
            core.dispatch(command);
        }
        self.take_notice(ui.ctx(), core);
        let p = theme::palette(ui);
        let now = time_fmt::now().millis();
        let mut open = None;
        ui.add_space(space::XXS);
        let in_agenda = self.view == View::Agenda;
        section::header(ui, t("todo.title"), |ui| {
            let label = if in_agenda {
                t("agenda.new")
            } else {
                t("todo.assign")
            };
            if Button::primary(label).show(ui).clicked() {
                if in_agenda {
                    self.agenda.new_reminder();
                } else {
                    let conv = core.state().active().cloned();
                    self.open_editor(conv);
                }
            }
        });
        let views = [
            (View::Tasks, t("agenda.tasks_view")),
            (View::Agenda, t("agenda.view")),
        ];
        tabs::show(ui, "todo-view", &views, &mut self.view);
        if let Some((text, until)) = &self.flash {
            if ui.input(|i| i.time) < *until {
                ui.label(RichText::new(text).small().color(p.primary));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(500));
            } else {
                self.flash = None;
            }
        }
        ui.add_space(space::S);
        if self.view == View::Agenda {
            let scrolled = ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.agenda.show(ui, core));
            finger_scroll(ui, &scrolled);
            let asked = scrolled.inner;
            self.catch_up |= asked.catch_up;
            if let Some(task) = asked
                .task
                .and_then(|id| core.state().todo().task(&id).cloned())
            {
                self.open_edit(task);
            }
            return asked.open;
        }
        // A short window (a phone held sideways) has no room for rows under fixed controls:
        // there everything below the title scrolls together.
        if ui.available_height() < SHORT_PANE * theme::text_scale() {
            let scrolled = ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.board(ui, core, now, false));
            finger_scroll(ui, &scrolled);
            open = scrolled.inner.or(open);
        } else {
            open = self.board(ui, core, now, true).or(open);
        }
        open
    }

    /// The tabs, search and options over the tasks, which scroll on their own when `scrolls`.
    fn board(
        &mut self,
        ui: &mut Ui,
        core: &mut ModelCore,
        now: i64,
        scrolls: bool,
    ) -> Option<OpenChat> {
        self.tabs(ui, core.state(), now);
        ui.add_space(space::S);
        TextField::search("todo-search", &mut self.search)
            .hint(t("todo.search"))
            .style(FieldStyle::Filled)
            .show(ui);
        ui.add_space(space::S);
        self.options(ui, core);
        self.list(ui, core, now, scrolls)
    }

    /// The due filter, the month view and the reminder switch.
    fn options(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        ui.horizontal_wrapped(|ui| {
            if self.month.is_none() {
                let choices = DueFilter::ALL.map(|f| (f, f.label()));
                Dropdown::new("todo-due-filter", t("todo.filter")).show(
                    ui,
                    &choices,
                    &mut self.due,
                );
            }
            let label = if self.month.is_some() {
                t("todo.view.list")
            } else {
                t("todo.view.calendar")
            };
            if Button::secondary(label).show(ui).clicked() {
                self.month = self.month.xor(Some(calendar::today()));
                self.selected = None;
            }
            let on = !core.state().organizer().task_reminders_off;
            let id = egui::Id::unique("todo-remind");
            if Checkbox::new(id, on, t("todo.remind_me"))
                .show(ui)
                .clicked()
            {
                core.state_mut().organize(|o| {
                    o.task_reminders_off = on;
                    true
                });
                core.reschedule();
            }
            if let Some(limit) = reminder_limit(cfg!(target_os = "android")) {
                ui.label(
                    egui::RichText::new(limit)
                        .weak()
                        .size(crate::theme::scaled(text::CAPTION)),
                );
            }
        });
        ui.add_space(space::S);
    }

    /// Moves a pending notice of the model into a toast.
    fn take_notice(&mut self, ctx: &Context, core: &mut ModelCore) {
        if let Some(notice) = core.state_mut().take_todo_notice() {
            let until = ctx.input(|i| i.time) + FLASH_SECONDS;
            self.flash = Some((notice_text(notice).to_owned(), until));
            ctx.request_repaint();
        }
    }

    fn tabs(&mut self, ui: &mut Ui, state: &State, now: i64) {
        let Some(me) = state.account().map(|a| a.user_id.clone()) else {
            return;
        };
        let all = [
            (Tab::Assigned, t("todo.tab.assigned")),
            (Tab::Received, t("todo.tab.received")),
            (Tab::Follow, t("todo.tab.follow")),
        ];
        if tabs::show(ui, "todo-tabs", &all, &mut self.tab) {
            self.section = Section::Doing;
            self.selected = None;
        }
        let counts = state
            .todo()
            .counts(self.tab, &me, now, |task| shown(state, task));
        let doing = format!("{}: {}", t("todo.sub.doing"), counts.open());
        let done = format!("{}: {}", t("todo.sub.done"), counts.done);
        let subs = [
            (Section::Doing, doing.as_str()),
            (Section::Done, done.as_str()),
        ];
        let height = input_mode::target(ui.ctx(), size::TABS);
        ui.horizontal(|ui| {
            // The menu of the filters at the right, the two sections in what is left.
            let width = ui.available_width() - size::TOUCH_TARGET - ui.spacing().item_spacing.x;
            ui.allocate_ui(egui::vec2(width, height), |ui| {
                tabs::show(ui, "todo-sections", &subs, &mut self.section);
            });
            let more = IconButton::new(crate::icons::CARET_DOWN, t("common.more"))
                .size(size::TABS)
                .show(ui);
            egui::Popup::menu(&more).show(|ui| {
                menu_body(ui, |ui| {
                    self.filter_entries(ui, counts.overdue, counts.not_received, counts.accepted);
                });
            });
        });
    }

    /// The filters behind the sub-tabs' caret.
    fn filter_entries(&mut self, ui: &mut Ui, overdue: usize, open: usize, accepted: usize) {
        for (section, label) in [
            (
                Section::Overdue,
                tf("todo.more.overdue", &[("n", &overdue.to_string())]),
            ),
            (
                Section::NotReceived,
                tf("todo.more.open", &[("n", &open.to_string())]),
            ),
            (
                Section::Accepted,
                tf("todo.more.accepted", &[("n", &accepted.to_string())]),
            ),
        ] {
            let id = egui::Id::unique(("todo-section", &label));
            if Radio::new(id, self.section == section, &label)
                .show(ui)
                .clicked()
            {
                self.section = section;
                ui.close();
            }
        }
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        core: &mut ModelCore,
        now: i64,
        scrolls: bool,
    ) -> Option<OpenChat> {
        let me = core.state().account().map(|a| a.user_id.clone())?;
        let todo = core.state().todo();
        if todo.failed() {
            crate::components::note::error(ui, t("todo.load_failed"));
            if Button::secondary(t("common.retry")).show(ui).clicked()
                && let Some(c) = core.state_mut().request_todos(true)
            {
                core.dispatch(c);
            }
            return None;
        }
        if !todo.is_loaded() {
            loading::show(ui, Some(t("todo.loading")));
            return None;
        }
        // The month view shows open and finished tasks alike.
        let sections = if self.month.is_some() {
            &[Section::Doing, Section::Done][..]
        } else {
            std::slice::from_ref(&self.section)
        };
        let today = calendar::today();
        let mut tasks: Vec<Task> = sections
            .iter()
            .flat_map(|section| todo.view(self.tab, *section, &me, now))
            .filter(|task| shown(core.state(), task))
            .filter(|task| matches(core.state(), task, &self.search))
            .filter(|task| self.month.is_some() || self.due.admits(task.due, today))
            .cloned()
            .collect();
        if tasks.is_empty() && self.month.is_none() {
            self.empty(ui);
            return None;
        }
        let mut open = None;
        let mut commands = Vec::new();
        let mut rows = |ui: &mut Ui| {
            if let Some(day) = &mut self.month {
                let days: Vec<_> = tasks
                    .iter()
                    .filter_map(|t| t.due.and_then(calendar::day_of))
                    .collect();
                calendar::show(ui, day, |d| Some(days.iter().filter(|x| **x == d).count()));
                let day = *day;
                tasks.retain(|t| t.due.and_then(calendar::day_of) == Some(day));
                ui.separator();
                if tasks.is_empty() {
                    EmptyState::new(t("todo.day.empty")).show(ui);
                }
            }
            for task in &tasks {
                self.row(ui, core.state(), task, &me, now, &mut open, &mut commands);
                ui.separator();
            }
        };
        if scrolls {
            let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, rows);
            finger_scroll(ui, &scrolled);
        } else {
            rows(ui);
        }
        for command in commands {
            match command {
                Act::Status(id, status) => {
                    let c = core
                        .state_mut()
                        .set_task_status(&id, status, time_fmt::now());
                    core.dispatch_all(c);
                }
                Act::Remind(id) => {
                    let c = core.state_mut().remind_task(&id);
                    core.dispatch_all(c);
                }
                Act::Delete(id) => self.confirm_delete = Some(id),
                Act::Edit(id) => {
                    if let Some(task) = core.state().todo().task(&id) {
                        self.open_edit(task.clone());
                    }
                }
            }
        }
        open
    }

    fn empty(&self, ui: &mut Ui) {
        match empty_text(self.tab, self.section) {
            Some(text) => EmptyState::new(text).detail(t("todo.empty")).show(ui),
            None => EmptyState::new(t("todo.empty")).show(ui),
        }
    }

    #[expect(clippy::too_many_arguments, reason = "one row and what it reports")]
    fn row(
        &mut self,
        ui: &mut Ui,
        state: &State,
        task: &Task,
        me: &UserId,
        now: i64,
        open: &mut Option<OpenChat>,
        commands: &mut Vec<Act>,
    ) {
        let p = theme::palette(ui);
        let class = task.class(me, now);
        let selected = self.selected.as_deref() == Some(task.id.as_str());
        // The whole summary opens and closes the task.
        let summary = ui.scope(|ui| {
            ui.style_mut().interaction.selectable_labels = false;
            ui.set_width(ui.available_width());
            ui.set_min_height(input_mode::target(ui.ctx(), 0.0));
            let title = RichText::new(&task.content)
                .font(theme::semibold(text::SMALL))
                .color(p.text);
            ui.add(egui::Label::new(title).wrap());
            ui.horizontal_wrapped(|ui| {
                let status = task.status_for(me);
                let color = match status {
                    TodoStatus::Done => p.primary,
                    _ => p.text_secondary,
                };
                ui.label(RichText::new(status_text(status)).small().color(color));
                if let Some(due) = task.due {
                    let late = class.expired && !class.completed;
                    let text = tf("todo.row.due", &[("when", &clock(due))]);
                    let color = if late { p.error } else { p.text_secondary };
                    ui.label(RichText::new(text).small().color(color));
                }
            });
            let who = if class.creator {
                let list = names(state, task.assignees.iter().map(|a| a.user.clone()));
                tf("todo.row.assignees", &[("names", &list)])
            } else {
                tf(
                    "todo.row.from",
                    &[("name", state.display_name(&task.creator))],
                )
            };
            ui.label(RichText::new(who).small().color(p.text_secondary));
        });
        let rect = summary.response.rect;
        let id = ui.scope_id().with(("todo-row", &task.id));
        let head = ui
            .interact(rect, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        head.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &task.content));
        focus_ring(ui, &head, rect, radius::SMALL, p.primary);
        if head.clicked() {
            self.selected = if selected {
                None
            } else {
                Some(task.id.clone())
            };
        }
        if !selected {
            return;
        }
        if !task.description.is_empty() {
            ui.label(RichText::new(&task.description).small().color(p.text));
        }
        let mine = task.status_for(me);
        ui.horizontal_wrapped(|ui| {
            touch_rows(ui);
            let acts = self.tab != Tab::Follow && (class.assignee || class.creator);
            if acts
                && class.assignee
                && mine == TodoStatus::Waiting
                && Button::primary(t("todo.btn.accept")).show(ui).clicked()
            {
                commands.push(Act::Status(task.id.clone(), TodoStatus::InProcess));
            }
            if acts && mine != TodoStatus::Done {
                if Button::secondary(t("todo.btn.complete")).show(ui).clicked() {
                    commands.push(Act::Status(task.id.clone(), TodoStatus::Done));
                }
            } else if acts && Button::secondary(t("todo.btn.reopen")).show(ui).clicked() {
                commands.push(Act::Status(task.id.clone(), TodoStatus::InProcess));
            }
            if class.creator
                && task.is_open()
                && Button::secondary(t("todo.btn.remind")).show(ui).clicked()
            {
                commands.push(Act::Remind(task.id.clone()));
            }
            if let Some(conv) = &task.conv
                && Button::secondary(t("todo.btn.jump")).show(ui).clicked()
            {
                *open = Some(OpenChat {
                    conv: conv.clone(),
                    msg: task.msg_id.clone().map(MsgId::new),
                });
            }
            if class.creator && Button::secondary(t("todo.btn.edit")).show(ui).clicked() {
                commands.push(Act::Edit(task.id.clone()));
            }
            if class.creator && Button::danger(t("todo.btn.delete")).show(ui).clicked() {
                commands.push(Act::Delete(task.id.clone()));
            }
        });
    }

    /// The editor and the delete confirmation.
    pub fn dialogs(&mut self, ctx: &Context, core: &mut ModelCore) {
        self.take_notice(ctx, core);
        self.delete_dialog(ctx, core);
        self.editor_dialog(ctx, core);
        self.agenda.dialogs(ctx, core);
    }

    fn delete_dialog(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some(id) = self.confirm_delete.clone() else {
            return;
        };
        let (choice, ()) = ConfirmDialog::new(
            "zalor-todo-delete",
            t("todo.btn.delete"),
            t("todo.btn.delete"),
        )
        .danger()
        .width(380.0)
        .show(ctx, |ui| {
            ui.label(t("todo.delete.confirm"));
        });
        if choice == Some(Choice::Confirm) {
            let c = core.state_mut().delete_task(&id);
            core.dispatch_all(c);
        }
        if choice.is_some() {
            self.confirm_delete = None;
        }
    }

    #[expect(clippy::too_many_lines, reason = "one dialog, one pass")]
    fn editor_dialog(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some(mut ed) = self.editor.take() else {
            return;
        };
        if ed.conv.is_none() && ed.editing.is_none() {
            let state = core.state();
            ed.conv = state
                .conversations()
                .find(|c| !state.is_hidden(&c.id))
                .map(|c| c.id.clone());
        }
        if ed.asked != ed.conv {
            ed.asked.clone_from(&ed.conv);
            if let Some(conv) = &ed.conv {
                let c = core.state_mut().request_group_members(conv);
                core.dispatch_all(c);
            }
        }
        if ed.seeded != ed.conv {
            // The account is the default assignee until another is picked.
            ed.seeded.clone_from(&ed.conv);
            ed.assignees = core
                .state()
                .account()
                .map(|a| vec![a.user_id.clone()])
                .unwrap_or_default();
            ed.followers.clear();
        }
        let mut people = ed
            .conv
            .as_ref()
            .map(|c| core.state().task_people(c))
            .unwrap_or_default();
        for user in ed.assignees.iter().chain(&ed.followers) {
            if !people.contains(user) {
                people.push(user.clone());
            }
        }
        let convs: Vec<(ConvId, String)> = core
            .state()
            .conversations()
            .filter(|c| !core.state().is_hidden(&c.id))
            .take(100)
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect();
        let state = core.state();
        let mut submit = false;
        let mut cancel = false;
        let (choice, closed) = modal::show_form(
            ctx,
            "zalor-todo-editor",
            if ed.editing.is_some() {
                t("todo.editor.edit_title")
            } else {
                t("todo.editor.title")
            },
            460.0,
            true,
            &mut ed,
            |ui, ed| {
                dialog::body(ui, |ui| {
                    // An existing task stays in its chat.
                    ui.label(RichText::new(t("todo.editor.chat")).small());
                    let options: Vec<(Option<ConvId>, &str)> = convs
                        .iter()
                        .map(|(id, name)| (Some(id.clone()), name.as_str()))
                        .collect();
                    Dropdown::new("todo-conv", t("todo.editor.chat"))
                        .full_width()
                        .enabled(ed.editing.is_none())
                        .show(ui, &options, &mut ed.conv);
                    ui.add_space(space::M);
                    let hint = t("todo.editor.text_hint");
                    TextArea::new("todo-text", hint, &mut ed.text)
                        .hint(hint)
                        .show(ui);
                    if let Some(conv) = &ed.conv {
                        crate::e2ee::copy_line(ui, state, conv, "e2ee.copy_task");
                    }
                    ui.add_space(space::XS);
                    TextField::new("todo-description", &mut ed.description)
                        .hint(t("todo.editor.desc_hint"))
                        .char_limit(zalor_model::todo::MAX_DESCRIPTION)
                        .show(ui);
                    ui.add_space(space::M);
                    people_picker(
                        ui,
                        state,
                        t("todo.field.assignee"),
                        &people,
                        &mut ed.assignees,
                    );
                    people_picker(
                        ui,
                        state,
                        t("todo.field.followers"),
                        &people,
                        &mut ed.followers,
                    );
                    ui.add_space(space::XS);
                    ui.label(RichText::new(t("todo.field.due")).small());
                    let choices = [
                        (DueChoice::None, t("todo.due.none")),
                        (DueChoice::Today, t("todo.due.today")),
                        (DueChoice::Tomorrow, t("todo.due.tomorrow")),
                        (DueChoice::NextWeek, t("todo.due.next_week")),
                        (DueChoice::Custom, t("todo.due.custom")),
                    ];
                    radio::show(ui, "todo-due", &choices, &mut ed.due);
                    if ed.due == DueChoice::Custom
                        && let Some(end) = NaiveTime::from_hms_opt(23, 59, 0)
                    {
                        WhenField::time("todo-due-custom", &mut ed.custom)
                            .usual(end)
                            .show(ui);
                    }
                    if state.todo().can_repeat() || !ed.remind.is_empty() {
                        ui.add_space(space::XS);
                        ui.label(RichText::new(t("todo.field.remind")).small());
                        WhenField::time("todo-remind", &mut ed.remind).show(ui);
                        ui.add_enabled_ui(!ed.remind.trim().is_empty(), |ui| {
                            let repeats = [
                                (TaskRepeat::None, t("todo.repeat.none")),
                                (TaskRepeat::Daily, t("todo.repeat.daily")),
                                (TaskRepeat::Weekly, t("todo.repeat.weekly")),
                                (TaskRepeat::Monthly, t("todo.repeat.monthly")),
                            ];
                            radio::show(ui, "todo-repeat", &repeats, &mut ed.repeat);
                        });
                    }
                    if let Some(problem) = ed.problem {
                        ui.add_space(space::XS);
                        crate::components::note::error(ui, problem_text(problem));
                    }
                });
            },
            |ui, ed| {
                let label = if ed.editing.is_some() {
                    t("common.save")
                } else {
                    t("todo.assign")
                };
                Footer::new(label)
                    .enabled(!state.todo().is_creating())
                    .show(ui)
            },
        );
        match choice {
            Some(Choice::Confirm) => submit = true,
            Some(Choice::Cancel) => cancel = true,
            None => {}
        }
        if closed || cancel {
            return;
        }
        if submit {
            match Self::submit(core, &ed) {
                Ok(()) => return,
                Err(problem) => ed.problem = Some(problem),
            }
        }
        self.editor = Some(ed);
    }

    /// Sends the editor's task. `Err` says what is wrong; `Ok` closes the dialog.
    fn submit(core: &mut ModelCore, ed: &Editor) -> Result<(), Problem> {
        let today = time_fmt::local_date(time_fmt::now()).unwrap_or_default();
        let old = ed.editing.as_ref();
        let due = match (ed.due, old.and_then(|t| t.due)) {
            (DueChoice::Custom, was) => {
                Some(keep_or_parse(&ed.custom, was).ok_or(Problem::BadDate)?)
            }
            (choice, _) => due_ms(choice, &ed.custom, today).map_err(|()| Problem::BadDate)?,
        };
        let schedule = schedule_of(&ed.remind, ed.repeat, old.and_then(|t| t.schedule.as_ref()))
            .map_err(|()| Problem::BadDate)?;
        let draft = TaskDraft {
            text: ed.text.clone(),
            description: ed.description.clone(),
            assignees: ed.assignees.clone(),
            watchers: ed.followers.clone(),
            due,
            schedule,
        };
        let now = time_fmt::now();
        let command = if let Some(task) = old {
            core.state_mut().edit_task(&task.id, draft, now)
        } else {
            let conv = ed.conv.clone().ok_or(Problem::NoConversation)?;
            core.state_mut().create_task(&conv, draft, now)
        }
        .map_err(Problem::Task)?;
        core.dispatch(command);
        Ok(())
    }
}

/// One more thing the board's rows ask for, applied after the list is drawn.
enum Act {
    Status(String, TodoStatus),
    Remind(String),
    Delete(String),
    Edit(String),
}

/// A labelled list of `people` with a checkbox each; `chosen` is the ticked ones.
fn people_picker(
    ui: &mut Ui,
    state: &State,
    title: &str,
    people: &[UserId],
    chosen: &mut Vec<UserId>,
) {
    let summary = tf("todo.editor.people", &[("n", &chosen.len().to_string())]);
    touch_rows(ui);
    egui::CollapsingHeader::new(format!("{title} ({summary})"))
        .id_salt(title)
        .default_open(true)
        .show(ui, |ui| {
            let scrolled = ScrollArea::vertical()
                .id_salt(title)
                .max_height(120.0)
                .show(ui, |ui| {
                    for user in people {
                        let on = chosen.contains(user);
                        let id = ui.scope_id().with((title, user));
                        if Checkbox::new(id, on, state.display_name(user))
                            .show_row(ui, None)
                            .clicked()
                        {
                            if on {
                                chosen.retain(|u| u != user);
                            } else {
                                chosen.push(user.clone());
                            }
                        }
                    }
                });
            finger_scroll(ui, &scrolled);
        });
}

/// Whether the board may list and count `task`: not one from a hidden chat.
fn shown(state: &State, task: &Task) -> bool {
    !task.conv.as_ref().is_some_and(|c| state.is_hidden(c))
}

/// What the to-do reminders cannot do here: on Android nothing runs them once zalor is closed.
fn reminder_limit(android: bool) -> Option<&'static str> {
    android.then(|| t("todo.remind_android"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 17).unwrap()
    }

    #[test]
    fn quick_due_dates_end_the_day() {
        let today = due_ms(DueChoice::Today, "", day()).unwrap().unwrap();
        let tomorrow = due_ms(DueChoice::Tomorrow, "", day()).unwrap().unwrap();
        let week = due_ms(DueChoice::NextWeek, "", day()).unwrap().unwrap();
        assert!(tomorrow > today && week > tomorrow);
        assert_eq!(due_ms(DueChoice::None, "", day()), Ok(None));
    }

    #[test]
    fn a_custom_due_date_is_read_in_local_time() {
        let ms = due_ms(DueChoice::Custom, " 2027-01-02 08:30 ", day())
            .unwrap()
            .unwrap();
        let back = Local.timestamp_millis_opt(ms).single().unwrap();
        assert_eq!(
            back.format("%Y-%m-%d %H:%M").to_string(),
            "2027-01-02 08:30"
        );
        assert_eq!(due_ms(DueChoice::Custom, "soon", day()), Err(()));
    }

    #[test]
    fn an_untouched_reminder_keeps_the_services_cron_text() {
        let old = Schedule {
            start: parse_time("2027-01-02 08:30").unwrap() + 12_000,
            cron: "0 30 8 ? * MON,FRI * | w 2".into(),
        };
        let same = schedule_of("2027-01-02 08:30", TaskRepeat::Weekly, Some(&old));
        assert_eq!(same, Ok(Some(old.clone())));
        let daily = schedule_of("2027-01-02 08:30", TaskRepeat::Daily, Some(&old))
            .unwrap()
            .unwrap();
        assert_eq!(daily.cron, "0 30 8 * * ? * | d 1");
        assert_eq!(schedule_of(" ", TaskRepeat::Daily, Some(&old)), Ok(None));
        assert_eq!(schedule_of("soon", TaskRepeat::None, None), Err(()));
    }

    #[test]
    fn empty_boards_say_what_the_list_will_hold() {
        assert!(empty_text(Tab::Received, Section::Doing).is_some());
        assert!(empty_text(Tab::Assigned, Section::Overdue).is_some());
        assert!(empty_text(Tab::Follow, Section::Accepted).is_none());
    }
}

#[cfg(test)]
mod calendar_tests {
    use zalor_model::{ClientEvent, Task, TodoEvent, TodoStatus};

    use super::*;

    #[test]
    fn the_month_view_fits_a_finger() {
        let (model, _commands) = crate::responsive_tests::signed_in_model();
        let mut core = model.lock();
        let tasks = (0..3)
            .map(|n| Task {
                id: n.to_string(),
                creator: UserId::new("boss"),
                assignees: vec![zalor_model::Assignee {
                    user: UserId::new("me"),
                    status: TodoStatus::Waiting,
                }],
                watchers: Vec::new(),
                content: "Chuẩn bị báo cáo cuối năm cho cả phòng".into(),
                description: String::new(),
                due: Some(time_fmt::now().millis()),
                date_type: 0,
                status: TodoStatus::Waiting,
                updated: 0,
                conv: None,
                msg_id: None,
                schedule: None,
            })
            .collect();
        core.state_mut().apply(ClientEvent::Todo(TodoEvent::Synced {
            tasks,
            deleted: Vec::new(),
        }));
        let mut todo = TodoUi {
            month: Some(calendar::today()),
            ..TodoUi::default()
        };
        crate::responsive_tests::fits_a_finger("to-do month", |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 12)))
                .show(ui, |ui| {
                    todo.pane(ui, &mut core);
                });
        });
    }
}

#[cfg(test)]
mod limit_tests {
    #[test]
    fn only_android_says_that_reminders_need_zalor_open() {
        assert!(super::reminder_limit(false).is_none());
        let said = super::reminder_limit(true).unwrap();
        assert!(said.contains("zalor"), "{said}");
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn deleting_a_task_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut todo = TodoUi {
            confirm_delete: Some("t".into()),
            ..TodoUi::default()
        };
        fits_a_finger("zalor-todo-delete", |ui| {
            todo.delete_dialog(ui.ctx(), &mut core);
        });
    }
}
