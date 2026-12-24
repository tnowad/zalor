//! The personal To-do board: tasks assigned to and by the account (`docs/re/todo.md`).
//!
//! Follows the PC client's task model (`classifyTodoItem`, `getAllTodos`/`__verifyTodoInternal`,
//! the board screen's `onUpdateList`): which tab a task is on, which section of the tab, and how
//! the status moves (a task starts "open" for an assignee, is accepted, completed and reopened).

use std::collections::BTreeMap;

use crate::ids::{ConvId, UserId};

mod line;
mod schedule;
pub use line::{LineKind, line_kind};
pub use schedule::{Schedule, TaskRepeat};

/// `TODO_STATUS`: an assignee's (or the task's) progress.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TodoStatus {
    /// Assigned, not accepted yet (`WAITING_FOR_RESPONSE`, "Open").
    #[default]
    Waiting,
    /// Accepted and being worked on (`IN_PROCESS`).
    InProcess,
    /// Finished (`DONE`).
    Done,
}

impl TodoStatus {
    pub const fn wire(self) -> i64 {
        match self {
            Self::Waiting => -1,
            Self::InProcess => 0,
            Self::Done => 1,
        }
    }

    pub const fn from_wire(v: i64) -> Self {
        match v {
            0 => Self::InProcess,
            1.. => Self::Done,
            _ => Self::Waiting,
        }
    }
}

/// `MAX_TODO_CONTENT`: the longest task title.
pub const MAX_TITLE: usize = 2000;
/// `MAX_TODO_DESCRIPTION`.
pub const MAX_DESCRIPTION: usize = 100;

/// One assignee and their progress.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Assignee {
    pub user: UserId,
    pub status: TodoStatus,
}

/// A task.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Task {
    pub id: String,
    pub creator: UserId,
    pub assignees: Vec<Assignee>,
    pub watchers: Vec<UserId>,
    pub content: String,
    pub description: String,
    /// Due time in Unix milliseconds.
    pub due: Option<i64>,
    pub date_type: i64,
    pub status: TodoStatus,
    /// Last change, Unix milliseconds.
    pub updated: i64,
    /// The conversation the task belongs to, when known.
    pub conv: Option<ConvId>,
    /// The message it was made from.
    pub msg_id: Option<String>,
    /// The reminder and its repeat.
    #[serde(default)]
    pub schedule: Option<Schedule>,
}

zalo_redact::redacted_debug!(struct Task { creator, due, date_type, updated, conv });

/// What a task is to one user (`classifyTodoItem`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about one task"
)]
pub struct Class {
    pub creator: bool,
    pub assignee: bool,
    pub watcher: bool,
    /// The user's own status is done.
    pub completed: bool,
    pub not_received: bool,
    pub received: bool,
    /// The due time has passed (also true for a finished task: check [`Self::completed`]).
    pub expired: bool,
}

impl Task {
    /// The user's status on the task: their own as an assignee, else the task's.
    pub fn status_for(&self, me: &UserId) -> TodoStatus {
        self.assignees
            .iter()
            .find(|a| &a.user == me)
            .map_or(self.status, |a| a.status)
    }

    /// `classifyTodoItem(task, me)`, with `now` in Unix milliseconds.
    pub fn class(&self, me: &UserId, now: i64) -> Class {
        let status = self.status_for(me);
        Class {
            creator: &self.creator == me,
            assignee: self.assignees.iter().any(|a| &a.user == me),
            watcher: self.watchers.contains(me),
            completed: status == TodoStatus::Done,
            not_received: status == TodoStatus::Waiting,
            received: status == TodoStatus::InProcess,
            expired: self.due.is_some_and(|d| d > 0 && now > d),
        }
    }

    /// The task is not finished.
    pub fn is_open(&self) -> bool {
        self.status != TodoStatus::Done
    }
}

/// A board tab (`TODO_TAB_INDEX`): "Assigned" (tasks the user made), "Received" (tasks for the
/// user) and "Follow" (tasks the user is a follower of).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    Assigned,
    #[default]
    Received,
    Follow,
}

/// A section of a tab (`TODO_SECTION_INDEX_V2`): the "Doing" and "Completed" sub-tabs, and the
/// three filters of the "more" menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Section {
    /// Not completed: open and accepted, overdue ones last.
    #[default]
    Doing,
    Done,
    Overdue,
    /// Not accepted by the user yet ("Open").
    NotReceived,
    /// Accepted and not completed ("Accepted").
    Accepted,
}

/// The counts the board's sub-tabs and menu show for one tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Not completed and not overdue.
    pub doing: usize,
    pub overdue: usize,
    pub done: usize,
    pub not_received: usize,
    pub accepted: usize,
}

impl Counts {
    /// The "Doing" sub-tab: `sectionDoingCount + sectionExpiredCount`.
    pub fn open(&self) -> usize {
        self.doing + self.overdue
    }
}

/// Whether `class` puts a task on `tab`.
fn on_tab(tab: Tab, c: Class) -> bool {
    match tab {
        Tab::Assigned => c.creator,
        Tab::Received => c.assignee,
        Tab::Follow => c.watcher,
    }
}

/// The tasks and the load state.
#[derive(Clone, Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent load flags")]
pub struct TodoState {
    tasks: BTreeMap<String, Task>,
    /// The board has been read (even if empty).
    loaded: bool,
    loading: bool,
    failed: bool,
    notice: Option<TodoNotice>,
    /// Tasks whose status change is on its way, with the status to go back to if it fails.
    reverting: BTreeMap<String, Task>,
    /// A task being made from a message: how it is going.
    creating: bool,
    /// The server turned the feature off (`task_setting.enable_feature` is not 1): the PC client
    /// shows no To-do entry. Unknown counts as on.
    disabled: bool,
    /// `task_setting.enable_repeat == 1`: the editor offers the reminder.
    repeat: bool,
}

zalo_redact::redacted_debug!(struct TodoState { loaded, loading, failed, creating, disabled, repeat });

/// Why a board action failed, and its message in the PC client's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoNotice {
    /// A task was made (`STR_CREATE_TODO_SUCCESS`).
    Created,
    /// `STR_TODO_TOAST_CANNOT_CREATE_TASK` (error 166).
    CannotAssign,
    /// `STR_TODO_TOAST_CREATE_TASK_FAILED` (112 or anything else).
    CreateFailed,
    /// `STR_TODO_TOAST_CREATE_TASK_FAILED_MSG`: the message could not be sent.
    CreateSendFailed,
    /// `STR_TODO_TOAST_NOT_FOUND_TODO` (212).
    NotFound,
    /// `STR_TODO_TOAST_NOT_AUTH` (166).
    NotAllowed,
    /// `STR_UPDATE_TODO_FAILED`.
    UpdateFailed,
    /// `STR_TODO_TOAST_DONE_TASK`.
    Done,
    /// `STR_YOU_RECEIVED_TASK`.
    Accepted,
    /// `STR_YOU_REOPEN_TASK`.
    Reopened,
    /// `STR_UPDATE_TODO_SUCCESS`.
    Updated,
    /// `STR_TIP_YOU_REMINDED`.
    Reminded,
}

/// What the real client reports back.
#[derive(Clone, PartialEq, Eq)]
pub enum TodoEvent {
    /// The board as this computer last saw it, shown to reminders until the board is read.
    Stored(Vec<Task>),
    /// Tasks read from the service (`updated` replace or add, `deleted` go).
    Synced {
        tasks: Vec<Task>,
        deleted: Vec<String>,
    },
    SyncFailed,
    /// Whether the account has the feature (`task_setting.enable_feature == 1`).
    Enabled(bool),
    /// A task was made by this account.
    Created(Task),
    /// A task changed: an answer of the service or a `chat.todo` line from the realtime channel.
    Changed(Task),
    Removed(String),
    /// An action failed: `id` is the task, when there is one (its optimistic change is undone).
    Failed {
        id: Option<String>,
        notice: TodoNotice,
    },
    /// Whether the account may set a repeating reminder (`task_setting.enable_repeat == 1`).
    Repeat(bool),
    /// Say something small to the user (reminded).
    Notice(TodoNotice),
}

zalo_redact::redacted_debug!(
    enum TodoEvent {
        Stored,
        Synced,
        SyncFailed,
        Enabled,
        Removed,
        Failed,
        Repeat,
        Notice,
    },
    nested { Created, Changed }
);

/// What the UI asks of the service.
#[derive(Clone, PartialEq, Eq)]
pub enum TodoCommand {
    /// Read the board (`todo/verify`, paged).
    Load,
    /// Send `text` to `conv` and make a task of the message (the PC client's
    /// `SEND_MSG_AND_CREATE_TASK`).
    Create(NewTask),
    /// The account's own status on a task: accept, complete or reopen.
    SetStatus {
        id: String,
        status: TodoStatus,
    },
    Delete {
        id: String,
    },
    /// The creator's edit of a task (`todo/update`), as it should be afterwards.
    Update(Box<Task>),
    /// "Remind": asks the assignees to update (`todo/ding`).
    Remind {
        id: String,
    },
}

zalo_redact::redacted_debug!(
    enum TodoCommand {
        Load,
        SetStatus,
        Delete,
        Remind,
    },
    nested { Create, Update }
);

/// What the editor collects for a task.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TaskDraft {
    pub text: String,
    pub description: String,
    pub assignees: Vec<UserId>,
    pub watchers: Vec<UserId>,
    /// Due time, Unix milliseconds.
    pub due: Option<i64>,
    /// The reminder.
    pub schedule: Option<Schedule>,
}

zalo_redact::redacted_debug!(struct TaskDraft { due });

/// A task to make. `local_id` is the pending message row that carries the task's text.
#[derive(Clone, PartialEq, Eq)]
pub struct NewTask {
    pub conv: ConvId,
    pub local_id: crate::ids::LocalId,
    pub text: String,
    pub description: String,
    pub assignees: Vec<UserId>,
    pub watchers: Vec<UserId>,
    pub due: Option<i64>,
    pub schedule: Option<Schedule>,
    /// The creator is the only assignee: the task starts accepted.
    pub self_only: bool,
}

zalo_redact::redacted_debug!(struct NewTask { conv, local_id, due, self_only });

/// Why a new task cannot be made yet (the editor's checks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewTaskProblem {
    /// `STR_TODO_ERROR_NO_CONTENT`.
    NoContent,
    /// `STR_TODO_ERROR_NO_ASSIGNEE`.
    NoAssignee,
    /// `STR_ERR_TIME_IN_PAST`.
    DueInPast,
    /// The reminder is in the past.
    ReminderInPast,
    /// The reminder is after the due time (the editor's `maxValidTimeValue`).
    ReminderAfterDue,
    /// Nothing was changed (`STR_SAME_TODO`).
    Same,
}

/// The editor's checks of a reminder against the due time.
pub fn check_reminder(
    schedule: Option<&Schedule>,
    due: Option<i64>,
    now: i64,
) -> Result<(), NewTaskProblem> {
    let Some(s) = schedule else {
        return Ok(());
    };
    if s.start < now {
        return Err(NewTaskProblem::ReminderInPast);
    }
    if due.is_some_and(|d| s.start > d) {
        return Err(NewTaskProblem::ReminderAfterDue);
    }
    Ok(())
}

/// The editor's checks: content, an assignee and a due time that is not in the past.
pub fn check_new(
    text: &str,
    assignees: usize,
    due: Option<i64>,
    now: i64,
) -> Result<(), NewTaskProblem> {
    if text.trim().is_empty() {
        return Err(NewTaskProblem::NoContent);
    }
    if assignees == 0 {
        return Err(NewTaskProblem::NoAssignee);
    }
    if due.is_some_and(|d| d < now) {
        return Err(NewTaskProblem::DueInPast);
    }
    Ok(())
}

/// A title at most `MAX_TODO_CONTENT` characters, cut with "..." (`getTodoMsg`'s slice).
pub fn clamp_title(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(3)).collect();
    cut.push_str("...");
    cut
}

impl TodoState {
    /// False when the server turned the To-do feature off for the account.
    pub fn is_enabled(&self) -> bool {
        !self.disabled
    }

    /// Whether the editor offers a reminder and repeat.
    pub fn can_repeat(&self) -> bool {
        self.repeat
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn is_creating(&self) -> bool {
        self.creating
    }

    /// Every task read, in no particular order of meaning.
    pub fn all(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values()
    }

    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.get(id)
    }

    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// The message to show once, if there is one.
    pub fn take_notice(&mut self) -> Option<TodoNotice> {
        self.notice.take()
    }

    pub(crate) fn begin_load(&mut self) -> bool {
        if self.loading {
            return false;
        }
        self.loading = true;
        self.failed = false;
        true
    }

    /// Says `notice` once (the toast of an action that went well).
    pub(crate) fn say(&mut self, notice: TodoNotice) {
        self.notice = Some(notice);
    }

    pub(crate) fn begin_create(&mut self) {
        self.creating = true;
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The tasks of `tab` in `section` for `me`, newest change first (`onUpdateList`).
    pub fn view(&self, tab: Tab, section: Section, me: &UserId, now: i64) -> Vec<&Task> {
        let mut out: Vec<&Task> = self
            .tasks
            .values()
            .filter(|t| {
                let c = t.class(me, now);
                on_tab(tab, c) && Self::in_section(section, c)
            })
            .collect();
        out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
        out
    }

    fn in_section(section: Section, c: Class) -> bool {
        let open = !c.completed;
        match section {
            Section::Doing => open && (c.received || c.not_received),
            Section::Done => c.completed,
            Section::Overdue => open && c.expired,
            Section::NotReceived => c.not_received,
            Section::Accepted => c.received,
        }
    }

    /// The counts of `tab` (the sub-tab labels and the menu), over the tasks `shown` lets
    /// through.
    pub fn counts(&self, tab: Tab, me: &UserId, now: i64, shown: impl Fn(&Task) -> bool) -> Counts {
        let mut n = Counts::default();
        for t in self.tasks.values().filter(|t| shown(t)) {
            let c = t.class(me, now);
            if !on_tab(tab, c) {
                continue;
            }
            if c.completed {
                n.done += 1;
                continue;
            }
            if c.expired {
                n.overdue += 1;
            } else if c.received || c.not_received {
                n.doing += 1;
            }
            if c.not_received {
                n.not_received += 1;
            }
            if c.received {
                n.accepted += 1;
            }
        }
        n
    }

    /// Open tasks assigned to `me` (the badge the PC client keeps on the Received tab).
    pub fn open_for(&self, me: &UserId) -> usize {
        self.tasks
            .values()
            .filter(|t| {
                t.assignees.iter().any(|a| &a.user == me) && t.status_for(me) != TodoStatus::Done
            })
            .count()
    }

    /// Shows `status` for `me` on task `id` at once, remembering the old task for
    /// [`Self::revert`]. `None` when the task is unknown.
    pub(crate) fn set_status_local(
        &mut self,
        id: &str,
        status: TodoStatus,
        me: &UserId,
        now: i64,
    ) -> Option<()> {
        let task = self.tasks.get_mut(id)?;
        self.reverting
            .entry(id.to_owned())
            .or_insert_with(|| task.clone());
        task.status = status;
        task.updated = now;
        for a in &mut task.assignees {
            if &a.user == me {
                a.status = status;
            }
        }
        Some(())
    }

    /// Shows an edited task at once, remembering the old one for [`Self::revert`].
    pub(crate) fn replace_local(&mut self, task: Task) {
        if let Some(old) = self.tasks.insert(task.id.clone(), task.clone()) {
            self.reverting.entry(task.id).or_insert(old);
        }
    }

    /// Takes back the optimistic change of `id`.
    fn revert(&mut self, id: &str) {
        if let Some(old) = self.reverting.remove(id) {
            self.tasks.insert(id.to_owned(), old);
        }
    }

    pub(crate) fn apply(&mut self, event: TodoEvent) {
        match event {
            TodoEvent::Synced { tasks, deleted } => {
                self.loading = false;
                self.loaded = true;
                self.failed = false;
                for id in deleted {
                    self.tasks.remove(&id);
                }
                for t in tasks {
                    self.tasks.insert(t.id.clone(), t);
                }
            }
            TodoEvent::Stored(tasks) => {
                // Never over what was read or changed since.
                if !self.loaded {
                    for t in tasks {
                        self.tasks.entry(t.id.clone()).or_insert(t);
                    }
                }
            }
            TodoEvent::Enabled(on) => self.disabled = !on,
            TodoEvent::Repeat(on) => self.repeat = on,
            TodoEvent::SyncFailed => {
                self.loading = false;
                self.failed = true;
            }
            TodoEvent::Created(t) => {
                self.creating = false;
                self.notice = Some(TodoNotice::Created);
                self.tasks.insert(t.id.clone(), t);
            }
            TodoEvent::Changed(t) => {
                self.reverting.remove(&t.id);
                self.tasks.insert(t.id.clone(), t);
            }
            TodoEvent::Removed(id) => {
                self.reverting.remove(&id);
                self.tasks.remove(&id);
            }
            TodoEvent::Failed { id, notice } => {
                self.creating = false;
                if let Some(id) = id {
                    self.revert(&id);
                    if notice == TodoNotice::NotFound {
                        self.tasks.remove(&id);
                    }
                }
                self.notice = Some(notice);
            }
            TodoEvent::Notice(n) => self.notice = Some(n),
        }
    }
}

/// A `chat.todo` line in a chat: what it says and the task it is about (`addTodoMsg`).
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TaskCard {
    /// `todo.create`, `todo.update`, `todo.delete`, `todo.remind` and so on.
    pub action: String,
    pub task: Task,
    /// The assignees' names as far as they are known (same order as `task.assignees`; empty
    /// when none is).
    #[serde(default)]
    pub names: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct TaskCard {}
);

impl TaskCard {
    /// The task was deleted or the line says so.
    pub fn is_delete(&self) -> bool {
        matches!(self.action.as_str(), "delete" | "todo.delete")
    }
}

#[cfg(test)]
mod tests;
