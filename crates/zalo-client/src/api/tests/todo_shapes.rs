//! To-do board calls (`api::todo`): request shapes from the PC bundle.

use super::*;
use crate::api::todo::*;

fn new_todo() -> NewTodo {
    NewTodo {
        content: "Mua sữa".into(),
        description: String::new(),
        assignees: vec!["111".into(), "222".into()],
        watchers: vec![],
        due_date: 1_800_000_000_000,
        date_default_type: DATE_CUSTOM,
        status: STATUS_WAITING,
        to_uid: "999".into(),
        is_group: true,
        msg_id: "7001".into(),
        cli_msg_id: "7002".into(),
        owner: "111".into(),
        schedule: None,
        src: SRC_EMPTY_SCREEN,
    }
}

#[tokio::test]
async fn create_posts_the_task_with_json_texts() {
    let call = CreateTodo(new_todo());
    let (r, sent) = typed(
        &call,
        json!({"id": 55, "creator": "111", "status": -1,
        "assignees": [{"userId": "111", "status": 0}, {"userId": "222", "status": -1}],
        "content": "Mua sữa", "dueDate": 1_800_000_000_000_i64,
        "extra": "{\"toUid\":\"999\",\"isGroup\":true,\"msgId\":\"7001\"}"}),
    )
    .await;
    expect::<CreateTodo>(
        &sent,
        POST_Q,
        &[
            "assignees",
            "dueDate",
            "content",
            "description",
            "extra",
            "dateDefaultType",
            "status",
            "watchers",
            "schedule",
            "src",
            "imei",
        ],
    );
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("assignees"), Some(&json!("[\"111\",\"222\"]")));
    assert_eq!(p.get("watchers"), Some(&json!("[]")));
    assert_eq!(p.get("schedule"), Some(&Value::Null));
    assert_eq!(p.get("src"), Some(&json!(3)));
    let extra: Value = serde_json::from_str(p.get("extra").unwrap().as_str().unwrap()).unwrap();
    assert_eq!(extra["msgId"], json!("7001"));
    assert_eq!(extra["isGroup"], json!(true));
    assert_eq!(extra["message"], json!("Mua sữa"));
    assert_eq!(r.id, "55");
    assert_eq!(r.to_uid, "999");
    assert!(r.is_group);
    assert_eq!(r.assignees[1].status, STATUS_WAITING);
}

#[tokio::test]
async fn status_delete_get_and_ding_send_the_id() {
    let (_, sent) = typed(
        &SetTodoStatus {
            id: "55".into(),
            status: STATUS_DONE,
        },
        json!({}),
    )
    .await;
    expect::<SetTodoStatus>(&sent, GET_Q, &["id", "status", "imei"]);
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("id"), Some(&json!(55)));
    assert_eq!(p.get("status"), Some(&json!(1)));

    let (_, sent) = typed(&DeleteTodo { id: "55".into() }, json!({})).await;
    expect::<DeleteTodo>(&sent, GET_Q, &["id"]);

    let (_, sent) = typed(&GetTodo { id: "55".into() }, json!({"id": 55})).await;
    expect::<GetTodo>(&sent, GET_Q, &["id", "imei"]);

    let (_, sent) = typed(&DingTodo { id: "55".into() }, json!({})).await;
    expect::<DingTodo>(&sent, GET_Q, &["taskIds"]);
    assert_eq!(sent.plain.unwrap().get("taskIds"), Some(&json!([55])));
}

#[tokio::test]
async fn verify_pages_by_scroll_id_and_reads_updated_and_deleted() {
    let call = VerifyTodos {
        scroll_id: String::new(),
        last_updated: 0,
    };
    let (r, sent) = typed(
        &call,
        json!({"scrollId": "abc", "timestamp": 1_700_000_000_000_i64,
               "updated": [{"id": "1", "creator": "5", "content": "a", "status": 0,
                            "assignees": ["5"], "watchers": [{"id": "6"}]}],
               "deleted": [{"id": "2", "ts": 3}, "4", 9]}),
    )
    .await;
    expect::<VerifyTodos>(&sent, GET_Q, &["scrollId", "lastUpdatedTime", "imei"]);
    assert_eq!(r.scroll_id, "abc");
    assert_eq!(r.updated.len(), 1);
    assert_eq!(r.updated[0].assignees[0].user_id, "5");
    assert_eq!(r.updated[0].assignees[0].status, 0);
    assert_eq!(r.updated[0].watchers, vec!["6".to_owned()]);
    assert_eq!(r.deleted, vec!["2".to_owned(), "4".into(), "9".into()]);
}

#[test]
fn a_task_reads_loose_shapes() {
    // Assignees keyed by user id, due date under the snake_case name, numbers as strings.
    let t = TodoItem::from_value(&json!({
        "id": "8", "creator": 5, "status": "1",
        "assignees": {"5": {"status": 1}},
        "due_date": "1800000000000", "date_default_type": 5,
        "extra": {"toUid": "77", "isGroup": 1, "msgId": 12},
        "schedule": {"startTime": 1, "repeat": "x"},
    }))
    .unwrap();
    assert_eq!(t.creator, "5");
    assert_eq!(t.assignees[0].status, 1);
    assert_eq!(t.due_date, 1_800_000_000_000);
    assert!(t.is_group);
    assert_eq!(t.msg_id, "12");
    assert!(t.schedule.is_some());
    assert!(TodoItem::from_value(&json!({"content": "no id"})).is_none());
}
