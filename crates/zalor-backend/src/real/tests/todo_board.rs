//! What reminders read at sign-in: the board as stored here, without asking Zalo.

use zalo_client::api::todo::{DeleteTodo, VerifyTodos};
use zalor_model::{Task, TodoCommand, TodoStatus};

use super::*;
use crate::real::todo::todo_store::{self, Stored};

fn task(id: &str) -> Task {
    Task {
        id: id.into(),
        creator: UserId::new(UID),
        assignees: Vec::new(),
        watchers: Vec::new(),
        content: "x".into(),
        description: String::new(),
        due: Some(1),
        date_type: 0,
        status: TodoStatus::Waiting,
        updated: 0,
        conv: None,
        msg_id: None,
        schedule: None,
    }
}

#[test]
fn the_stored_board_is_read_at_sign_in_and_kept_in_step() {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start_with(
        Some(session),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
            http.route(&url::<GroupDelivered>(), |_| Ok(reply(ok(&json!("")))));
            http.route(&url::<SubtabSeen>(), |_| {
                Ok(reply(ok(&json!({"status": 0}))))
            });
            http.route(&url::<DeleteTodo>(), |_| Ok(reply(encrypted(&json!({})))));
        },
        |dir| {
            let mut stored = Stored::default();
            for id in ["1", "2"] {
                stored.tasks.insert(id.into(), task(id));
            }
            todo_store::save(dir, UID, &stored);
        },
    );
    h.run_until("the stored board", |s, _| s.todo().task("1").is_some());
    assert!(!h.state.todo().is_loaded(), "opening the board still reads");
    assert!(h.http.requests_to(&url::<VerifyTodos>()).is_empty());
    h.send(Command::Todo(TodoCommand::Delete { id: "1".into() }));
    h.run_until("deleted", |s, _| s.todo().task("1").is_none());
    let left = todo_store::load(h.dir.path(), UID).tasks;
    assert_eq!(left.keys().collect::<Vec<_>>(), ["2"]);
}
