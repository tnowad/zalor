//! Chat-list action calls (`api::chat_actions`): request shapes from the PC bundle.

use super::*;
use crate::api::chat_actions::*;

#[tokio::test]
async fn pin_and_unpin() {
    let call = UpdatePinned::pin(vec![prefixed(true, "55"), prefixed(false, "7")]);
    let (_, sent) = typed(&call, json!({})).await;
    expect::<UpdatePinned>(&sent, POST_Q, &["actionType", "conversations"]);
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("actionType"), Some(&json!(1)));
    assert_eq!(p.get("conversations"), Some(&json!(["g55", "u7"])));

    let (_, sent) = typed(&UpdatePinned::unpin(vec!["u7".into()]), json!({})).await;
    assert_eq!(sent.plain.unwrap().get("actionType"), Some(&json!(2)));
}

#[tokio::test]
async fn unread_marks_are_nested_json() {
    let add = AddUnreadMark {
        groups: vec![UnreadMarkRef {
            id: "55".into(),
            cli_msg_id: "9".into(),
            from_uid: "7".into(),
            ts: "1700000000000".into(),
        }],
        users: vec![],
    };
    let (_, sent) = typed(&add, json!({})).await;
    expect::<AddUnreadMark>(&sent, POST_Q, &["param"]);
    let inner: Value = serde_json::from_str(
        sent.plain
            .as_ref()
            .unwrap()
            .get("param")
            .unwrap()
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        inner,
        json!({"convsGroup": [{"id": "55", "cliMsgId": "9", "fromUid": "7",
                               "ts": "1700000000000"}],
               "convsUser": [], "imei": IMEI})
    );

    let remove = RemoveUnreadMark {
        groups: vec![],
        users: vec![RemovedMark {
            id: "7".into(),
            ts: 5,
        }],
    };
    let (_, sent) = typed(&remove, json!({})).await;
    expect::<RemoveUnreadMark>(&sent, POST_Q, &["param"]);
    let inner: Value = serde_json::from_str(
        sent.plain
            .as_ref()
            .unwrap()
            .get("param")
            .unwrap()
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        inner,
        json!({"convsGroup": [], "convsUser": ["7"], "convsGroupData": [],
               "convsUserData": [{"id": "7", "ts": 5}]})
    );
}

#[tokio::test]
async fn archive_update() {
    let call = UpdateArchived {
        ids: vec![ArchiveRef::new(true, "55"), ArchiveRef::new(false, "7")],
        version: 3,
        action_type: ARCHIVE_ADD,
    };
    let (r, sent) = typed(&call, json!({"version": 4, "needSync": true})).await;
    expect::<UpdateArchived>(&sent, POST_Q, &["ids", "version", "actionType", "imei"]);
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(
        p.get("ids"),
        Some(&json!([{"id": "55", "type": 1}, {"id": "7", "type": 0}]))
    );
    assert_eq!((r.version, r.need_sync), (4, true));
}

#[tokio::test]
async fn hide_sends_thread_lists_as_json_strings() {
    let call = UpdateHidden {
        add: vec![(true, "55".into())],
        del: vec![],
    };
    let (_, sent) = typed(&call, json!({})).await;
    expect::<UpdateHidden>(&sent, POST_Q, &["del_threads", "add_threads", "imei"]);
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("del_threads"), Some(&json!("[]")));
    assert_eq!(
        p.get("add_threads"),
        Some(&json!("[{\"is_group\":1,\"thread_id\":\"55\"}]"))
    );
}

#[tokio::test]
async fn delete_conversation_for_me() {
    let conver = DeleteMarker {
        owner_id: "7".into(),
        cli_msg_id: "11".into(),
        global_msg_id: "900".into(),
    };
    let user = DeleteUserConversation {
        to_id: "7".into(),
        cli_msg_id: "1700".into(),
        conver: conver.clone(),
    };
    let (_, sent) = typed(&user, json!({})).await;
    expect::<DeleteUserConversation>(
        &sent,
        POST_Q,
        &["toid", "cliMsgId", "conver", "onlyMe", "imei"],
    );
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("onlyMe"), Some(&json!(1)));
    assert_eq!(
        p.get("conver"),
        Some(&json!({"ownerId": "7", "cliMsgId": "11", "globalMsgId": "900"}))
    );

    let group = DeleteGroupConversation {
        grid: "55".into(),
        cli_msg_id: "1701".into(),
        conver,
    };
    let (_, sent) = typed(&group, json!({})).await;
    expect::<DeleteGroupConversation>(
        &sent,
        POST_Q,
        &["grid", "cliMsgId", "conver", "onlyMe", "imei"],
    );
}

#[tokio::test]
async fn labels_read_and_write() {
    let items = json!([
        {"id": 1, "text": "Công việc", "textKey": "", "conversations": ["g55", "7"],
         "color": "#FF5C5C", "offset": 0, "emoji": "", "createTime": 1_700_000_000_000_i64},
        {"id": 2, "text": "Việc cần làm", "textKey": "STR_LABEL_TODO", "conversations": [],
         "color": "#1E90FF", "offset": 1, "emoji": "", "createTime": "5"}
    ]);
    let data = json!({"labelData": items.to_string(), "version": 8, "lastUpdateTime": 1});
    let (r, sent) = typed(&GetLabels, data.clone()).await;
    expect::<GetLabels>(&sent, GET_Q, &["imei"]);
    assert_eq!(r.version, 8);
    assert_eq!(r.label_data.len(), 2);
    assert_eq!(r.label_data[0].conversations, ["g55", "7"]);
    assert_eq!(r.label_data[1].text_key, "STR_LABEL_TODO");

    let call = UpdateLabels {
        labels: r.label_data.0.clone(),
        version: r.version,
    };
    let (back, sent) = typed(&call, data).await;
    expect::<UpdateLabels>(&sent, POST_Q, &["labelData", "version", "imei"]);
    let p = sent.plain.as_ref().unwrap();
    let sent_items: Value =
        serde_json::from_str(p.get("labelData").unwrap().as_str().unwrap()).unwrap();
    assert_eq!(sent_items[0]["text"], "Công việc");
    assert_eq!(sent_items[0]["conversations"], json!(["g55", "7"]));
    assert_eq!(p.get("version"), Some(&json!(8)));
    assert_eq!(back.version, 8);
}

#[test]
fn controls_are_read() {
    let c = pin_change(&json!({"pinIds": ["g55", "u7", "x"], "action": 1, "ts": 5})).unwrap();
    assert_eq!(c.convs, [(true, "55".to_owned()), (false, "7".to_owned())]);
    assert!(c.pinned);
    assert!(
        !pin_change(&json!({"pinIds": ["u7"], "action": 2}))
            .unwrap()
            .pinned
    );
    assert!(pin_change(&json!({"pinIds": []})).is_none());

    let h = hidden_change(&json!({
        "add_items": [{"thread_id": "55", "is_group": 1}],
        "del_items": "[{\"thread_id\":\"7\",\"is_group\":0}]"
    }));
    assert_eq!(h.hide, [(true, "55".to_owned())]);
    assert_eq!(h.unhide, [(false, "7".to_owned())]);
}
