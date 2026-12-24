//! What a live `chat.todo` line means to the account, for its desktop notification (the PC
//! client's `generateMsg`: who did what to which task). The line carries the task as it is now;
//! what changed is read against the board as it was before the line.

use super::{Task, TaskCard, TodoStatus};
use crate::ids::UserId;

/// What the line's author did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    /// Made a task for the account (`STR_A_CREATE_YOUR_TASK`).
    Assigned,
    /// Asked for an update, "ding" (`STR_A_REMIND_YOU`).
    AskedUpdate,
    /// The task is due (`STR_TODO_COMPLETE_REMIND`).
    Due,
    /// A repeating reminder (`STR_TODO_REPEAT_REMIND`).
    Repeat,
    /// Accepted the task (`STR_A_RECEIVED_TASK`).
    Accepted,
    /// Completed it (`STR_A_DONE_TASK`).
    Completed,
    /// Reopened it (`STR_A_REOPEN_TASK`).
    Reopened,
    /// Deleted it (`STR_A_REMOVE_YOUR_TASK`).
    Deleted,
    Updated,
}

/// `author`'s line `card`, read against `old` (the task before the line).
pub fn line_kind(card: &TaskCard, author: &UserId, old: Option<&Task>) -> LineKind {
    match card.action.trim_start_matches("todo.") {
        "create" => LineKind::Assigned,
        "ding" => LineKind::AskedUpdate,
        "remind" => LineKind::Due,
        "repeat" | "daily_remind" => LineKind::Repeat,
        "delete" => LineKind::Deleted,
        _ => {
            let new = card.task.status_for(author);
            match old.map(|t| t.status_for(author)) {
                Some(before) if before == new => LineKind::Updated,
                Some(TodoStatus::Done) => LineKind::Reopened,
                _ if new == TodoStatus::Done => LineKind::Completed,
                Some(TodoStatus::Waiting) if new == TodoStatus::InProcess => LineKind::Accepted,
                _ => LineKind::Updated,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::Assignee;

    fn task(status: TodoStatus) -> Task {
        Task {
            id: "1".into(),
            assignees: vec![Assignee {
                user: UserId::new("bob"),
                status,
            }],
            ..Task::default()
        }
    }

    #[test]
    fn a_status_change_is_read_against_the_board() {
        use TodoStatus::{Done, InProcess, Waiting};
        let kind = |action: &str, old: Option<TodoStatus>, new| {
            let card = TaskCard {
                action: action.into(),
                task: task(new),
                names: Vec::new(),
            };
            line_kind(&card, &UserId::new("bob"), old.map(task).as_ref())
        };
        assert_eq!(kind("todo.create", None, Waiting), LineKind::Assigned);
        assert_eq!(
            kind("todo.update", Some(Waiting), InProcess),
            LineKind::Accepted
        );
        assert_eq!(
            kind("todo.update", Some(InProcess), Done),
            LineKind::Completed
        );
        assert_eq!(
            kind("todo.update", Some(Done), InProcess),
            LineKind::Reopened
        );
        assert_eq!(kind("todo.update", Some(Done), Done), LineKind::Updated);
        assert_eq!(kind("todo.ding", None, Waiting), LineKind::AskedUpdate);
    }
}
