//! The To-do board on [`State`] (`crate::todo`).

use super::State;
use crate::domain::{ConversationKind, MessageBody};
use crate::event::Command;
use crate::ids::{ConvId, Timestamp, UserId};
use crate::todo::{
    Assignee, MAX_DESCRIPTION, MAX_TITLE, NewTask, NewTaskProblem, TaskCard, TaskDraft,
    TodoCommand, TodoEvent, TodoNotice, TodoState, TodoStatus, check_new, check_reminder,
};

impl State {
    pub fn todo(&self) -> &TodoState {
        &self.todo
    }

    /// Reads the board when it has not been read yet. After a failed read nothing happens until
    /// `force` (the board's retry button), so a dead connection does not loop.
    pub fn request_todos(&mut self, force: bool) -> Option<Command> {
        self.account()?;
        if (self.todo.is_loaded() || self.todo.failed()) && !force {
            return None;
        }
        self.todo
            .begin_load()
            .then_some(Command::Todo(TodoCommand::Load))
    }

    /// The message to show once (the board's toast).
    pub fn take_todo_notice(&mut self) -> Option<TodoNotice> {
        self.todo.take_notice()
    }

    pub(super) fn apply_todo(&mut self, event: TodoEvent) {
        self.todo.apply(event);
    }

    /// A `chat.todo` line arrived live: keep the board in step (`processPersonalBoardEvents`).
    /// Reminders and dings change nothing on the board.
    pub(super) fn todo_line(&mut self, conv: &ConvId, card: &TaskCard) {
        let Some(me) = self.my_id().cloned() else {
            return;
        };
        let t = &card.task;
        let mine =
            t.creator == me || t.assignees.iter().any(|a| a.user == me) || t.watchers.contains(&me);
        if !mine {
            return;
        }
        if card.is_delete() {
            self.todo.apply(TodoEvent::Removed(t.id.clone()));
        } else if matches!(
            card.action.as_str(),
            "create" | "todo.create" | "update" | "todo.update"
        ) {
            let mut task = t.clone();
            // The line was met in this chat; keep the conversation the board already knew.
            task.conv = self
                .todo
                .task(&task.id)
                .and_then(|old| old.conv.clone())
                .or_else(|| task.conv.take())
                .or_else(|| Some(conv.clone()));
            self.todo.apply(TodoEvent::Changed(task));
        }
    }

    /// The people a task in `conv` can go to: the peer and the account in a 1-1 chat, the loaded
    /// members of a group (the editor's assignee list). The account comes first.
    pub fn task_people(&self, conv: &ConvId) -> Vec<UserId> {
        let Some(me) = self.my_id().cloned() else {
            return Vec::new();
        };
        let mut out = vec![me.clone()];
        match self.conversation(conv).map(|c| &c.kind) {
            Some(ConversationKind::Direct { peer }) => {
                if *peer != me {
                    out.push(peer.clone());
                }
            }
            Some(ConversationKind::Group { .. }) => {
                if let Some(m) = self.composer().members(conv) {
                    for u in &m.members {
                        if !out.contains(u) {
                            out.push(u.clone());
                        }
                    }
                }
            }
            None => {}
        }
        out
    }

    /// Makes a task in `conv`: the text is sent as a message there and the task is made from it
    /// (`SEND_MSG_AND_CREATE_TASK`). Says what is missing, as the editor does.
    pub fn create_task(
        &mut self,
        conv: &ConvId,
        draft: TaskDraft,
        now: Timestamp,
    ) -> Result<Command, NewTaskProblem> {
        check_new(&draft.text, draft.assignees.len(), draft.due, now.millis())?;
        check_reminder(draft.schedule.as_ref(), draft.due, now.millis())?;
        let Some(me) = self.my_id().cloned() else {
            return Err(NewTaskProblem::NoContent);
        };
        let title = crate::todo::clamp_title(&draft.text, MAX_TITLE);
        let body = MessageBody::Text(title.clone());
        let Some(local_id) = self.insert_pending(conv, body, now) else {
            return Err(NewTaskProblem::NoContent);
        };
        self.todo.begin_create();
        Ok(Command::Todo(TodoCommand::Create(NewTask {
            conv: conv.clone(),
            local_id,
            text: title,
            description: draft
                .description
                .trim()
                .chars()
                .take(MAX_DESCRIPTION)
                .collect(),
            self_only: draft.assignees.len() == 1 && draft.assignees[0] == me,
            assignees: draft.assignees,
            watchers: draft.watchers,
            due: draft.due,
            schedule: draft.schedule,
        })))
    }

    /// The creator's edit of task `id` to what `draft` says, shown at once and taken back if the
    /// service refuses. Times that were not changed may be in the past (the editor only checks
    /// the ones the user picked).
    pub fn edit_task(
        &mut self,
        id: &str,
        draft: TaskDraft,
        now: Timestamp,
    ) -> Result<Command, NewTaskProblem> {
        let me = self.my_id().cloned();
        let Some(old) = self
            .todo
            .task(id)
            .filter(|t| Some(&t.creator) == me.as_ref())
            .cloned()
        else {
            return Err(NewTaskProblem::Same);
        };
        let now = now.millis();
        let due = draft.due.filter(|d| Some(*d) != old.due);
        check_new(&draft.text, draft.assignees.len(), due, now)?;
        if draft.schedule != old.schedule {
            check_reminder(draft.schedule.as_ref(), draft.due, now)?;
        }
        let mut new = old.clone();
        new.content = crate::todo::clamp_title(&draft.text, MAX_TITLE);
        new.description = draft
            .description
            .trim()
            .chars()
            .take(MAX_DESCRIPTION)
            .collect();
        new.assignees = draft
            .assignees
            .iter()
            .map(|u| Assignee {
                user: u.clone(),
                status: old
                    .assignees
                    .iter()
                    .find(|a| &a.user == u)
                    .map_or(TodoStatus::Waiting, |a| a.status),
            })
            .collect();
        new.watchers = draft.watchers;
        new.due = draft.due;
        new.schedule = draft.schedule;
        if new == old {
            return Err(NewTaskProblem::Same);
        }
        if new.due != old.due {
            // `TODO_DATE_TYPE`: none, or a date picked by hand.
            new.date_type = if new.due.is_some() { 5 } else { 0 };
        }
        new.updated = now;
        self.todo.replace_local(new.clone());
        self.todo.say(TodoNotice::Updated);
        Ok(Command::Todo(TodoCommand::Update(Box::new(new))))
    }

    /// The account's own status on a task: shown at once, taken back if the service refuses.
    pub fn set_task_status(
        &mut self,
        id: &str,
        status: TodoStatus,
        now: Timestamp,
    ) -> Option<Command> {
        let me = self.my_id()?.clone();
        let task = self.todo.task(id)?;
        if task.status_for(&me) == status {
            return None;
        }
        let before = task.status_for(&me);
        self.todo.set_status_local(id, status, &me, now.millis())?;
        self.todo.say(match (before, status) {
            (_, TodoStatus::Done) => TodoNotice::Done,
            (TodoStatus::Waiting, _) => TodoNotice::Accepted,
            _ => TodoNotice::Reopened,
        });
        Some(Command::Todo(TodoCommand::SetStatus {
            id: id.to_owned(),
            status,
        }))
    }

    /// Deletes a task of the account's own making.
    pub fn delete_task(&mut self, id: &str) -> Option<Command> {
        let me = self.my_id()?;
        (self.todo.task(id)?.creator == *me)
            .then(|| Command::Todo(TodoCommand::Delete { id: id.to_owned() }))
    }

    /// "Remind": asks the assignees of an open task for an update (the creator's button).
    pub fn remind_task(&mut self, id: &str) -> Option<Command> {
        let me = self.my_id()?;
        let t = self.todo.task(id)?;
        (t.creator == *me && t.is_open())
            .then(|| Command::Todo(TodoCommand::Remind { id: id.to_owned() }))
    }
}

impl State {
    pub fn auto_replies(&self) -> &crate::auto_reply::AutoReplies {
        &self.auto_replies
    }

    /// Reads, saves or deletes auto-replies; `None` while another call is on its way or nobody
    /// is signed in.
    pub fn auto_reply(&mut self, command: crate::auto_reply::AutoReplyCommand) -> Option<Command> {
        self.account()?;
        self.auto_replies.begin(command).map(Command::AutoReply)
    }
}
