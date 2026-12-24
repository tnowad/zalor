//! The To-do board on the state: making a task, status changes and live `chat.todo` lines.

use crate::*;

fn me() -> UserId {
    UserId::new("me")
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        ConvId::new("a"),
        ConversationKind::Direct {
            peer: UserId::new("bob"),
        },
        "Bob",
    )]));
    s
}

fn task(id: &str, creator: &str, mine: TodoStatus) -> Task {
    Task {
        id: id.into(),
        creator: UserId::new(creator),
        assignees: vec![Assignee {
            user: me(),
            status: mine,
        }],
        content: format!("task {id}"),
        ..Task::default()
    }
}

fn draft(text: &str, assignees: &[&str]) -> TaskDraft {
    TaskDraft {
        text: text.into(),
        assignees: assignees.iter().map(|u| UserId::new(*u)).collect(),
        ..TaskDraft::default()
    }
}

#[test]
fn the_board_is_read_once_unless_forced() {
    let mut s = state();
    assert_eq!(
        s.request_todos(false),
        Some(Command::Todo(TodoCommand::Load))
    );
    // A read is under way.
    assert_eq!(s.request_todos(false), None);
    s.apply(ClientEvent::Todo(TodoEvent::Synced {
        tasks: vec![],
        deleted: vec![],
    }));
    assert_eq!(s.request_todos(false), None);
    assert!(s.request_todos(true).is_some());
}

#[test]
fn a_failed_read_is_not_tried_again_until_asked() {
    let mut s = state();
    assert!(s.request_todos(false).is_some());
    s.apply(ClientEvent::Todo(TodoEvent::SyncFailed));
    assert_eq!(s.request_todos(false), None);
    assert!(s.request_todos(true).is_some());
}

#[test]
fn people_of_a_one_to_one_chat_are_me_and_the_peer() {
    let s = state();
    assert_eq!(
        s.task_people(&ConvId::new("a")),
        vec![me(), UserId::new("bob")]
    );
}

#[test]
fn a_task_sends_its_text_and_asks_the_service() {
    let mut s = state();
    let conv = ConvId::new("a");
    let now = Timestamp(1_000);
    assert_eq!(
        s.create_task(&conv, draft("  ", &["me"]), now),
        Err(NewTaskProblem::NoContent)
    );
    assert_eq!(
        s.create_task(&conv, draft("buy milk", &[]), now),
        Err(NewTaskProblem::NoAssignee)
    );
    let mut late = draft("buy milk", &["me"]);
    late.due = Some(5);
    assert_eq!(
        s.create_task(&conv, late, now),
        Err(NewTaskProblem::DueInPast)
    );
    let Ok(Command::Todo(TodoCommand::Create(new))) =
        s.create_task(&conv, draft("buy milk", &["me"]), now)
    else {
        panic!("not created");
    };
    assert!(new.self_only);
    assert_eq!(new.text, "buy milk");
    // The pending message row is the task's text.
    let rows = s.messages(&conv).unwrap();
    assert!(rows.by_local_id(new.local_id).is_some());
    assert!(s.todo().is_creating());
    let Ok(Command::Todo(TodoCommand::Create(new))) =
        s.create_task(&conv, draft("ask", &["me", "bob"]), now)
    else {
        panic!("not created");
    };
    assert!(!new.self_only);
}

#[test]
fn completing_a_task_shows_at_once() {
    let mut s = state();
    s.apply(ClientEvent::Todo(TodoEvent::Synced {
        tasks: vec![task("1", "bob", TodoStatus::InProcess)],
        deleted: vec![],
    }));
    let now = Timestamp(2_000);
    assert_eq!(
        s.set_task_status("1", TodoStatus::Done, now),
        Some(Command::Todo(TodoCommand::SetStatus {
            id: "1".into(),
            status: TodoStatus::Done
        }))
    );
    assert_eq!(
        s.todo().task("1").unwrap().status_for(&me()),
        TodoStatus::Done
    );
    // Already done: nothing to ask.
    assert_eq!(s.set_task_status("1", TodoStatus::Done, now), None);
    assert_eq!(s.set_task_status("zzz", TodoStatus::Done, now), None);
}

#[test]
fn only_the_creator_deletes_and_reminds() {
    let mut s = state();
    s.apply(ClientEvent::Todo(TodoEvent::Synced {
        tasks: vec![
            task("1", "bob", TodoStatus::InProcess),
            task("2", "me", TodoStatus::InProcess),
        ],
        deleted: vec![],
    }));
    assert_eq!(s.delete_task("1"), None);
    assert!(s.delete_task("2").is_some());
    assert_eq!(s.remind_task("1"), None);
    assert!(s.remind_task("2").is_some());
}

#[test]
fn a_live_task_line_updates_the_board_but_history_does_not() {
    let mut s = state();
    let conv = ConvId::new("a");
    let card = |action: &str, status: TodoStatus| {
        MessageBody::Task(Box::new(TaskCard {
            action: action.into(),
            task: task("9", "bob", status),
            names: Vec::new(),
        }))
    };
    let incoming = |id: &str, body| IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new("bob"),
        ts: Timestamp(10),
        body,
        reactions: Reactions::default(),
    };
    // Old lines of the history do not touch the board.
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages: vec![incoming("1", card("todo.create", TodoStatus::Waiting))],
        has_older: false,
    });
    assert!(s.todo().task("9").is_none());
    s.apply(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: incoming("2", card("todo.create", TodoStatus::Waiting)),
    });
    assert_eq!(s.todo().task("9").unwrap().status, TodoStatus::Waiting);
    s.apply(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: incoming("3", card("todo.remind", TodoStatus::Done)),
    });
    assert_eq!(s.todo().task("9").unwrap().status, TodoStatus::Waiting);
    s.apply(ClientEvent::MessageReceived {
        conv,
        message: incoming("4", card("todo.delete", TodoStatus::Waiting)),
    });
    assert!(s.todo().task("9").is_none());
}

#[test]
fn only_the_creator_edits_and_only_a_real_change_goes_out() {
    let mut s = state();
    let mut mine = task("1", "me", TodoStatus::InProcess);
    mine.due = Some(10);
    s.apply(ClientEvent::Todo(TodoEvent::Synced {
        tasks: vec![mine, task("2", "bob", TodoStatus::Waiting)],
        deleted: vec![],
    }));
    let now = Timestamp(1000);
    let mut same = draft("task 1", &["me"]);
    same.due = Some(10);
    // A due time that was not touched may be past; nothing else changed.
    assert_eq!(
        s.edit_task("1", same.clone(), now),
        Err(NewTaskProblem::Same)
    );
    assert!(s.edit_task("2", draft("x", &["me"]), now).is_err());

    same.text = "new text".into();
    let command = s.edit_task("1", same, now).unwrap();
    assert!(matches!(command, Command::Todo(TodoCommand::Update(t)) if t.content == "new text"));
    assert_eq!(s.todo().task("1").unwrap().content, "new text");
    s.apply(ClientEvent::Todo(TodoEvent::Failed {
        id: Some("1".into()),
        notice: TodoNotice::UpdateFailed,
    }));
    assert_eq!(s.todo().task("1").unwrap().content, "task 1");

    let mut late = draft("task 1", &["me"]);
    late.due = Some(5000);
    late.schedule = Some(Schedule::new(6000, 0, 0, TaskRepeat::Daily));
    assert_eq!(
        s.edit_task("1", late, now),
        Err(NewTaskProblem::ReminderAfterDue)
    );
}
