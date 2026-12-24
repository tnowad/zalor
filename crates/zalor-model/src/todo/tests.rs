use super::*;

fn me() -> UserId {
    UserId::new("1")
}

fn task(id: &str, creator: &str, assignees: &[(&str, TodoStatus)], due: Option<i64>) -> Task {
    Task {
        id: id.into(),
        creator: UserId::new(creator),
        assignees: assignees
            .iter()
            .map(|(u, s)| Assignee {
                user: UserId::new(*u),
                status: *s,
            })
            .collect(),
        content: format!("task {id}"),
        due,
        updated: id.parse().unwrap_or(0),
        ..Task::default()
    }
}

fn state(tasks: Vec<Task>) -> TodoState {
    let mut s = TodoState::default();
    s.apply(TodoEvent::Synced {
        tasks,
        deleted: vec![],
    });
    s
}

#[test]
fn status_wire_round_trips() {
    for s in [TodoStatus::Waiting, TodoStatus::InProcess, TodoStatus::Done] {
        assert_eq!(TodoStatus::from_wire(s.wire()), s);
    }
}

#[test]
fn classify_follows_the_pc_client() {
    let now = 1_000;
    let t = task(
        "5",
        "1",
        &[("1", TodoStatus::InProcess), ("2", TodoStatus::Waiting)],
        Some(500),
    );
    let c = t.class(&me(), now);
    assert!(c.creator && c.assignee && c.received && c.expired);
    assert!(!c.completed && !c.not_received);
    // A task with no due date is never expired; zero or negative is "none" too.
    assert!(!task("6", "1", &[], Some(-1)).class(&me(), now).expired);
    assert!(!task("6", "1", &[], None).class(&me(), now).expired);
    // A creator who is no assignee sees the task's own status.
    let mut t = task("7", "1", &[("2", TodoStatus::Waiting)], None);
    t.status = TodoStatus::Done;
    assert!(t.class(&me(), now).completed);
}

#[test]
fn tabs_and_sections() {
    let now = 1_000;
    let s = state(vec![
        task("1", "2", &[("1", TodoStatus::Waiting)], Some(5_000)),
        task("2", "2", &[("1", TodoStatus::InProcess)], Some(10)),
        task("3", "2", &[("1", TodoStatus::Done)], None),
        task("4", "1", &[("2", TodoStatus::Waiting)], None),
        Task {
            watchers: vec![me()],
            ..task("5", "2", &[("3", TodoStatus::InProcess)], None)
        },
    ]);
    let ids = |tab, section| -> Vec<String> {
        s.view(tab, section, &me(), now)
            .iter()
            .map(|t| t.id.clone())
            .collect()
    };
    // Newest change first.
    assert_eq!(ids(Tab::Received, Section::Doing), ["2", "1"]);
    assert_eq!(ids(Tab::Received, Section::Done), ["3"]);
    assert_eq!(ids(Tab::Received, Section::Overdue), ["2"]);
    assert_eq!(ids(Tab::Received, Section::NotReceived), ["1"]);
    assert_eq!(ids(Tab::Received, Section::Accepted), ["2"]);
    assert_eq!(ids(Tab::Assigned, Section::Doing), ["4"]);
    assert_eq!(ids(Tab::Follow, Section::Doing), ["5"]);
    let n = s.counts(Tab::Received, &me(), now, |_| true);
    assert_eq!(
        n,
        Counts {
            doing: 1,
            overdue: 1,
            done: 1,
            not_received: 1,
            accepted: 1
        }
    );
    assert_eq!(n.open(), 2);
    assert_eq!(s.open_for(&me()), 2);
}

#[test]
fn a_status_change_shows_at_once_and_is_undone_on_failure() {
    let mut s = state(vec![task("1", "2", &[("1", TodoStatus::InProcess)], None)]);
    assert!(
        s.set_status_local("1", TodoStatus::Done, &me(), 99)
            .is_some()
    );
    assert_eq!(s.task("1").unwrap().status_for(&me()), TodoStatus::Done);
    s.apply(TodoEvent::Failed {
        id: Some("1".into()),
        notice: TodoNotice::UpdateFailed,
    });
    assert_eq!(
        s.task("1").unwrap().status_for(&me()),
        TodoStatus::InProcess
    );
    assert_eq!(s.take_notice(), Some(TodoNotice::UpdateFailed));
    assert_eq!(s.take_notice(), None);
    assert!(
        s.set_status_local("nope", TodoStatus::Done, &me(), 1)
            .is_none()
    );
}

#[test]
fn a_missing_task_is_dropped_when_the_service_says_so() {
    let mut s = state(vec![task("1", "2", &[("1", TodoStatus::Waiting)], None)]);
    s.apply(TodoEvent::Failed {
        id: Some("1".into()),
        notice: TodoNotice::NotFound,
    });
    assert!(s.task("1").is_none());
}

#[test]
fn sync_adds_replaces_and_removes() {
    let mut s = state(vec![
        task("1", "2", &[("1", TodoStatus::Waiting)], None),
        task("2", "2", &[("1", TodoStatus::Waiting)], None),
    ]);
    assert!(s.is_loaded());
    let mut changed = task("1", "2", &[("1", TodoStatus::Done)], None);
    changed.content = "new".into();
    s.apply(TodoEvent::Synced {
        tasks: vec![changed],
        deleted: vec!["2".into()],
    });
    assert_eq!(s.len(), 1);
    assert_eq!(s.task("1").unwrap().content, "new");
    s.apply(TodoEvent::Removed("1".into()));
    assert!(s.is_empty());
}

#[test]
fn a_failed_load_is_marked_until_the_next_try() {
    let mut s = TodoState::default();
    assert!(s.begin_load());
    assert!(!s.begin_load());
    s.apply(TodoEvent::SyncFailed);
    assert!(s.failed() && !s.is_loaded() && !s.is_loading());
    assert!(s.begin_load());
    assert!(!s.failed());
}

#[test]
fn new_task_checks_in_the_editors_order() {
    assert_eq!(check_new("  ", 1, None, 0), Err(NewTaskProblem::NoContent));
    assert_eq!(check_new("a", 0, None, 0), Err(NewTaskProblem::NoAssignee));
    assert_eq!(
        check_new("a", 1, Some(5), 10),
        Err(NewTaskProblem::DueInPast)
    );
    assert_eq!(check_new("a", 1, Some(15), 10), Ok(()));
    assert_eq!(check_new("a", 1, None, 10), Ok(()));
}

#[test]
fn long_titles_are_cut_with_dots() {
    assert_eq!(clamp_title(" abc ", 10), "abc");
    assert_eq!(clamp_title("abcdefghij", 8), "abcde...");
}

#[test]
fn created_task_sets_the_notice_and_ends_the_wait() {
    let mut s = TodoState::default();
    s.begin_create();
    assert!(s.is_creating());
    s.apply(TodoEvent::Created(task(
        "9",
        "1",
        &[("1", TodoStatus::InProcess)],
        None,
    )));
    assert!(!s.is_creating());
    assert_eq!(s.take_notice(), Some(TodoNotice::Created));
}

#[test]
fn the_server_can_turn_the_feature_off() {
    let mut s = TodoState::default();
    assert!(s.is_enabled(), "unknown counts as on");
    s.apply(TodoEvent::Enabled(false));
    assert!(!s.is_enabled());
    s.apply(TodoEvent::Enabled(true));
    assert!(s.is_enabled());
}
