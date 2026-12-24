//! The scripted backend's To-do board: a few tasks, and the board's actions answered at once.

use std::sync::Arc;

use zalor_model::{
    Assignee, ClientEvent, ConvId, Task, TodoCommand, TodoEvent, TodoNotice, TodoStatus, UserId,
};

use crate::fake::Shared;

const ME: &str = "u-me";

fn user(id: &str) -> UserId {
    UserId::new(id)
}

fn sample(id: &str, creator: &str, assignees: &[(&str, TodoStatus)], text: &str) -> Task {
    Task {
        id: id.to_owned(),
        creator: user(creator),
        assignees: assignees
            .iter()
            .map(|(u, s)| Assignee {
                user: user(u),
                status: *s,
            })
            .collect(),
        content: text.to_owned(),
        updated: i64::from(id.parse::<i32>().unwrap_or(0)),
        ..Task::default()
    }
}

pub(super) fn command(shared: &Arc<Shared>, command: TodoCommand) {
    if command == TodoCommand::Load {
        shared.emit(ClientEvent::Todo(TodoEvent::Repeat(true)));
    }
    let event = match command {
        TodoCommand::Update(task) => TodoEvent::Changed(*task),
        TodoCommand::Load => TodoEvent::Synced {
            tasks: vec![
                sample(
                    "1",
                    "u-1",
                    &[(ME, TodoStatus::Waiting)],
                    "Gửi báo cáo tuần cho chị Lan",
                ),
                sample(
                    "2",
                    ME,
                    &[("u-1", TodoStatus::InProcess)],
                    "Đặt phòng họp cho buổi chiều",
                ),
                sample("3", "u-1", &[(ME, TodoStatus::Done)], "Mua sữa"),
            ],
            deleted: Vec::new(),
        },
        TodoCommand::Create(new) => {
            let mut t = sample("100", ME, &[], &new.text);
            t.assignees = new
                .assignees
                .iter()
                .map(|u| Assignee {
                    user: u.clone(),
                    status: if new.self_only && u.as_str() == ME {
                        TodoStatus::InProcess
                    } else {
                        TodoStatus::Waiting
                    },
                })
                .collect();
            t.watchers = new.watchers;
            t.description = new.description;
            t.due = new.due;
            t.schedule = new.schedule;
            t.conv = Some::<ConvId>(new.conv.clone());
            t.updated = i64::MAX / 2;
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
            shared.emit(ClientEvent::SendAcked {
                server_id: shared.server_id(&new.conv),
                conv: new.conv,
                local_id: new.local_id,
                ts: zalor_model::Timestamp(ts),
            });
            TodoEvent::Created(t)
        }
        // The optimistic copy stands.
        TodoCommand::SetStatus { .. } => return,
        TodoCommand::Delete { id } => TodoEvent::Removed(id),
        TodoCommand::Remind { .. } => TodoEvent::Notice(TodoNotice::Reminded),
    };
    shared.emit(ClientEvent::Todo(event));
}
