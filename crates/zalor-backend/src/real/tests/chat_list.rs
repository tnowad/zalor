//! Chat-list actions against the scripted server: pin, mark unread, archive, hide, delete,
//! labels, and the controls of the account's other devices (`docs/re/chat-list-actions.md`).

use zalo_client::api::chat_actions::{
    AddUnreadMark, DeleteGroupConversation, DeleteUserConversation, RemoveUnreadMark,
    UpdateArchived, UpdateHidden, UpdateLabels, UpdatePinned,
};
use zalor_model::{HiddenPin, ListCommand, ListEvent};

use super::*;

fn control(conn: &ServerConn, act_type: &str, act: &str, data: &Value) {
    assert!(conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": act_type, "act": act, "data": data.to_string()}}]}),
    ));
}

fn settled(events: &[ClientEvent]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, ClientEvent::List(ListEvent::Settled { .. })))
        .count()
}

fn empty() -> String {
    encrypted(&json!({}))
}

#[test]
fn pin_sends_the_prefixed_id_and_keeps_the_pin() {
    let (mut h, _conn) = restored();
    h.http.push_ok(&url::<UpdatePinned>(), 200, &empty());
    let command = h
        .state
        .pin_conversation(&g1(), true, Timestamp(1_900_000_000_000))
        .unwrap();
    assert!(h.state.conversation(&g1()).unwrap().is_pinned());
    h.send(command);
    h.run_until("the answer", |_, seen| settled(seen) == 1);
    let sent = h.requests_to(&url::<UpdatePinned>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["actionType"], 1);
    assert_eq!(p["conversations"], json!(["gg1"]));
    assert!(h.state.conversation(&g1()).unwrap().is_pinned());
    assert_eq!(h.state.last_error(), None);
}

#[test]
fn a_refused_pin_is_rolled_back_with_the_error() {
    let (mut h, _conn) = restored();
    h.http.push_ok(&url::<UpdatePinned>(), 200, &api_error(160));
    let command = h
        .state
        .pin_conversation(&u3(), true, Timestamp(1_900_000_000_000))
        .unwrap();
    h.send(command);
    h.run_until("the answer", |_, seen| settled(seen) == 1);
    assert!(!h.state.conversation(&u3()).unwrap().is_pinned());
    assert!(h.state.last_error().is_some());
    let sent = h.requests_to(&url::<UpdatePinned>(), 1);
    assert_eq!(params(&sent[0])["conversations"], json!(["uu3"]));
}

#[test]
fn mark_unread_and_read_use_the_nested_param() {
    let (mut h, _conn) = restored();
    h.http.push_ok(&url::<AddUnreadMark>(), 200, &empty());
    h.http.push_ok(&url::<RemoveUnreadMark>(), 200, &empty());
    // The 1-1 thread is read: mark it unread by hand, then read again.
    h.state.apply(ClientEvent::UnreadCleared { conv: u3() });
    let command = h.state.mark_unread(&u3(), true).unwrap();
    h.send(command);
    h.run_until("marked", |_, seen| settled(seen) == 1);
    let sent = h.requests_to(&url::<AddUnreadMark>(), 1);
    let inner: Value = serde_json::from_str(params(&sent[0])["param"].as_str().unwrap()).unwrap();
    assert_eq!(inner["convsGroup"], json!([]));
    assert_eq!(inner["convsUser"][0]["id"], "u3");
    assert_eq!(inner["convsUser"][0]["fromUid"], "u3");
    assert_eq!(inner["convsUser"][0]["cliMsgId"], "0");
    assert!(inner["imei"].is_string());

    let command = h.state.mark_unread(&u3(), false).unwrap();
    h.send(command);
    h.run_until("read", |_, seen| settled(seen) == 2);
    let sent = h.requests_to(&url::<RemoveUnreadMark>(), 1);
    let inner: Value = serde_json::from_str(params(&sent[0])["param"].as_str().unwrap()).unwrap();
    assert_eq!(inner["convsUser"], json!(["u3"]));
    assert_eq!(inner["convsUserData"][0]["id"], "u3");
}

#[test]
fn archive_reads_the_version_then_moves_the_chat() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<ListArchived>(),
        200,
        &encrypted(&json!({"items": [], "version": 5})),
    );
    h.http.push_ok(
        &url::<UpdateArchived>(),
        200,
        &encrypted(&json!({"version": 6})),
    );
    let command = h.state.archive_conversation(&g1(), true).unwrap();
    assert_eq!(h.state.conversation(&g1()).unwrap().tab, ChatTab::Other);
    h.send(command);
    h.run_until("archived", |_, seen| settled(seen) == 1);
    let sent = h.requests_to(&url::<UpdateArchived>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["ids"], json!([{"id": "g1", "type": 1}]));
    assert_eq!(
        (p["version"].as_i64(), p["actionType"].as_i64()),
        (Some(5), Some(0))
    );
    assert_eq!(h.state.conversation(&g1()).unwrap().tab, ChatTab::Other);
}

#[test]
fn hiding_needs_a_pin_and_rolls_back_without_one() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<ListHidden>(),
        200,
        &encrypted(&json!({"pin": null, "threads": []})),
    );
    let command = h.state.hide_conversation(&u3(), true).unwrap();
    assert!(h.state.is_hidden(&u3()));
    h.send(command);
    h.run_until("refused", |_, seen| settled(seen) == 1);
    assert!(!h.state.is_hidden(&u3()));
    assert!(h.state.last_error().unwrap().contains("PIN"));
    assert!(h.http.requests_to(&url::<UpdateHidden>()).is_empty());

    h.state.dismiss_error();
    h.http.push_ok(
        &url::<ListHidden>(),
        200,
        &encrypted(&json!({"pin": "abc123", "threads": []})),
    );
    h.http.push_ok(&url::<UpdateHidden>(), 200, &empty());
    let command = h.state.hide_conversation(&u3(), true).unwrap();
    h.send(command);
    h.run_until("hidden", |_, seen| settled(seen) == 2);
    assert!(h.state.is_hidden(&u3()));
    let sent = h.requests_to(&url::<UpdateHidden>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["del_threads"], "[]");
    assert_eq!(
        serde_json::from_str::<Value>(p["add_threads"].as_str().unwrap()).unwrap(),
        json!([{"thread_id": "u3", "is_group": 0}])
    );
}

#[test]
fn delete_names_the_last_message_it_knows() {
    let (mut h, _conn) = restored();
    h.http
        .push_ok(&url::<DeleteGroupConversation>(), 200, &empty());
    let command = h.state.delete_conversation(&g1()).unwrap();
    assert!(h.state.conversation(&g1()).is_none());
    h.send(command);
    h.run_until("deleted", |_, seen| settled(seen) == 1);
    assert!(h.state.conversation(&g1()).is_none());
    let sent = h.requests_to(&url::<DeleteGroupConversation>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["grid"], "g1");
    assert_eq!(p["onlyMe"], 1);
    assert_eq!(
        p["conver"],
        json!({"ownerId": "u2", "cliMsgId": "1", "globalMsgId": "50"})
    );
}

/// A chat nobody opened in zalor: the newest message comes from `get-last-msgs`.
#[test]
fn delete_of_an_unopened_chat_asks_the_server_for_its_newest_message() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<GetLastMsgs>(),
        200,
        &ok(&json!({"msgs": [
            {"msgId": "55", "cliMsgId": "4", "uidFrom": "u3", "idTo": UID, "msgType": "webchat",
             "content": "older", "ts": "1700000000055"},
            {"msgId": "60", "cliMsgId": "2", "uidFrom": "u3", "idTo": UID, "msgType": "webchat",
             "content": "hi", "ts": "1700000000060"}]})),
    );
    h.http
        .push_ok(&url::<DeleteUserConversation>(), 200, &empty());
    let command = h.state.delete_conversation(&u3()).unwrap();
    h.send(command);
    h.run_until("deleted", |_, seen| settled(seen) == 1);
    assert!(h.state.conversation(&u3()).is_none());
    let sent = h.requests_to(&url::<DeleteUserConversation>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["toid"], "u3");
    assert_eq!(p["onlyMe"], 1);
    assert_eq!(
        p["conver"],
        json!({"ownerId": "u3", "cliMsgId": "2", "globalMsgId": "60"})
    );
}

/// An unopened group (no message of it came with the chat list): a one-message history page
/// names the newest message.
#[test]
fn delete_of_an_unopened_group_fetches_a_one_message_page() {
    let (mut h, _conn) = restored();
    let g2 = ConvId::new("g:g2");
    h.state.apply(ClientEvent::ConversationsLoaded(vec![
        zalor_model::Conversation::new(
            g2.clone(),
            zalor_model::ConversationKind::Group { member_count: 4 },
            "Nhóm hai",
        ),
    ]));
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &ok(&json!({"groupMsgs": [
            {"msgId": "77", "cliMsgId": "8", "uidFrom": "u2", "idTo": "g2", "msgType": "webchat",
             "content": "newest", "ts": "1700000000077"}], "more": 0})),
    );
    h.http
        .push_ok(&url::<DeleteGroupConversation>(), 200, &empty());
    let command = h.state.delete_conversation(&g2).unwrap();
    h.send(command);
    h.run_until("deleted", |_, seen| settled(seen) == 1);
    let page = h.requests_to(&url::<GetGroupRecent>(), 1);
    assert_eq!(params(&page[0])["count"], 1);
    let sent = h.requests_to(&url::<DeleteGroupConversation>(), 1);
    assert_eq!(
        params(&sent[0])["conver"],
        json!({"ownerId": "u2", "cliMsgId": "8", "globalMsgId": "77"})
    );
}

/// Nothing to name: the row comes back with the reason.
#[test]
fn delete_without_any_message_is_refused_and_restored() {
    let (mut h, _conn) = restored();
    h.http
        .push_ok(&url::<GetLastMsgs>(), 200, &ok(&json!({"msgs": []})));
    let command = h.state.delete_conversation(&u3()).unwrap();
    h.send(command);
    h.run_until("refused", |_, seen| settled(seen) == 1);
    assert!(h.state.conversation(&u3()).is_some());
    assert!(h.state.last_error().is_some());
}

fn label_data(conversations: &Value) -> Value {
    json!({"labelData": json!([
        {"id": 1, "text": "Công việc", "textKey": "", "conversations": conversations,
         "color": "#E55039", "offset": 0, "emoji": "", "createTime": 1}
    ]).to_string(), "version": 4, "lastUpdateTime": 9})
}

#[test]
fn labels_load_assign_and_save_the_whole_list() {
    let (mut h, _conn) = restored();
    h.set_labels(label_data(&json!([])));
    h.send(h.state.load_labels());
    h.run_until("the labels", |s, _| s.labels().len() == 1);
    assert_eq!(h.state.labels()[0].display_name(), "Công việc");

    let mut saved = label_data(&json!(["gg1", "u3"]));
    saved["version"] = json!(5);
    h.http
        .push_ok(&url::<UpdateLabels>(), 200, &encrypted(&saved));
    let command = h.state.assign_label(&g1(), Some(1)).unwrap();
    assert_eq!(h.state.label_of(&g1()).unwrap().id, 1);
    h.send(command);
    h.run_until("saved", |_, seen| {
        seen.iter().any(|e| {
            matches!(
                e,
                ClientEvent::List(ListEvent::LabelsSaved { version: 5, .. })
            )
        })
    });
    let sent = h.requests_to(&url::<UpdateLabels>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["version"], 4);
    let items: Value = serde_json::from_str(p["labelData"].as_str().unwrap()).unwrap();
    assert_eq!(items[0]["conversations"], json!(["gg1"]));
    assert_eq!(items[0]["id"], 1);
    // The next save carries the version the server gave.
    let Some(Command::List(ListCommand::SaveLabels { version, .. })) =
        h.state.assign_label(&u3(), Some(1))
    else {
        panic!("a save");
    };
    assert_eq!(version, 5);
}

#[test]
fn a_refused_label_save_rolls_back_and_reloads_the_server_list() {
    let (mut h, _conn) = restored();
    h.set_labels(label_data(&json!([])));
    h.send(h.state.load_labels());
    h.run_until("the labels", |s, _| s.labels().len() == 1);
    h.http.push_ok(&url::<UpdateLabels>(), 200, &api_error(112));
    // Another device changed them meanwhile: that is what the reload reads.
    h.set_labels(label_data(&json!(["u3"])));
    let command = h.state.assign_label(&g1(), Some(1)).unwrap();
    h.send(command);
    // The reload brings what the other device did.
    h.run_until("reloaded", |s, _| s.label_of(&u3()).is_some());
    assert!(h.state.label_of(&g1()).is_none());
    assert!(h.state.last_error().is_some());
}

#[test]
fn other_devices_pins_and_label_changes_arrive_as_controls() {
    let (mut h, conn) = restored();
    control(
        &conn,
        "pinned_convers",
        "update",
        &json!({"pinIds": ["gg1", "uu3"], "action": 1, "ts": 1_900_000_000_000_i64}),
    );
    h.run_until("pinned", |s, _| {
        s.conversation(&g1()).unwrap().is_pinned() && s.conversation(&u3()).unwrap().is_pinned()
    });
    control(
        &conn,
        "pinned_convers",
        "update",
        &json!({"pinIds": ["uu3"], "action": 2, "ts": 1_900_000_000_001_i64}),
    );
    h.run_until("unpinned", |s, _| {
        !s.conversation(&u3()).unwrap().is_pinned()
    });
    assert!(h.state.conversation(&g1()).unwrap().is_pinned());

    h.set_labels(label_data(&json!(["gg1"])));
    control(&conn, "label_convers", "update", &json!({}));
    h.run_until("the labels", |s, _| s.label_of(&g1()).is_some());
}

#[test]
fn other_devices_archive_and_unread_marks_reread_the_server_lists() {
    let (mut h, conn) = restored();
    h.http.push_ok(
        &url::<ListArchived>(),
        200,
        &encrypted(&json!({"items": [{"id": "u3", "type": 0}], "version": 2})),
    );
    control(
        &conn,
        "archived_chat",
        "update",
        &json!({"version": 2, "items": [{"id": "u3", "type": 0}]}),
    );
    h.run_until("archived", |s, _| {
        s.conversation(&u3()).unwrap().tab == ChatTab::Other
    });
    assert_eq!(h.state.conversation(&g1()).unwrap().tab, ChatTab::Focused);

    h.http.push_ok(
        &url::<GetUnreadMarks>(),
        200,
        &encrypted(
            &json!({"data": json!({"convsGroup": [{"id": "g1"}], "convsUser": []})
            .to_string(), "status": 0}),
        ),
    );
    control(&conn, "mark_unread", "add", &json!({}));
    h.run_until("marked", |s, _| {
        s.conversation(&g1()).unwrap().marked_unread
    });
}

#[test]
fn other_devices_hide_and_unhide() {
    let (mut h, conn) = restored();
    control(
        &conn,
        "hidden_chat",
        "add_remove",
        &json!({"add_items": [{"thread_id": "u3", "is_group": 0}], "del_items": []}),
    );
    h.run_until("hidden", |s, _| s.is_hidden(&u3()));
    assert!(
        h.state
            .chat_list(ChatTab::Focused)
            .iter()
            .all(|e| !matches!(e, ListEntry::Conversation(c) if c.id == u3()))
    );
    control(
        &conn,
        "hidden_chat",
        "add_remove",
        &json!({"add_items": [], "del_items": [{"thread_id": "u3", "is_group": 0}]}),
    );
    h.run_until("shown", |s, _| !s.is_hidden(&u3()));
}

#[test]
fn stored_history_is_searchable() {
    // Nothing is stored: the search answers with no hits (and the model keeps the query).
    let (mut h, _conn) = restored();
    let command = h
        .state
        .search_stored("báo cáo", &zalor_model::search_filter::Filter::default())
        .unwrap();
    h.send(command);
    h.run_until("the answer", |s, _| s.stored_hits().is_some());
    let (query, hits) = h.state.stored_hits().unwrap();
    assert_eq!(query, "báo cáo");
    assert!(hits.is_empty());
}

/// A hidden-list call that fails, or answers something unreadable, is not "nothing is hidden":
/// on a start without a stored set no chat is shown, and the user can ask again.
#[test]
fn a_failed_hidden_list_fetch_reveals_no_chat() {
    for answer in [api_error(160), encrypted(&json!({"threads": 7}))] {
        let device = device();
        let session = stored_session(&device);
        let mut h = Harness::start(Some(session), &device, |http| {
            me_reply(http);
            http.push_ok(&url::<ListHidden>(), 200, &answer);
            chat_replies_after_hidden(http);
        });
        h.run_until("the chat list", |s, _| s.conversations().len() == 2);
        assert!(h.state.hidden_check_failed());
        assert!(!h.state.hidden_known());
        assert!(h.state.chat_list(ChatTab::Focused).is_empty());
        assert!(h.state.is_hidden(&u3()));
        assert_eq!(h.state.total_unread(), 0);

        // Asking again, with an answer this time.
        h.http.push_ok(
            &url::<ListHidden>(),
            200,
            &encrypted(&json!({"pin": null, "threads": [{"thread_id": "u3", "is_group": 0}]})),
        );
        chat_replies_after_hidden(&h.http);
        let command = h.state.retry_hidden().unwrap();
        assert!(!h.state.hidden_check_failed(), "asking");
        h.send(command);
        h.run_until("the hidden chats", |s, _| s.hidden_known());
        assert!(h.state.is_hidden(&u3()));
        assert!(!h.state.is_hidden(&g1()));
    }
}

/// While nothing says which chats are hidden the client keeps asking by itself.
#[test]
fn the_hidden_chats_are_asked_for_again_without_the_user() {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start(Some(session), &device, |http| {
        me_reply(http);
        http.push_ok(&url::<ListHidden>(), 200, &api_error(160));
        chat_replies_after_hidden(http);
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert!(h.state.hidden_check_failed());
    h.http.push_ok(
        &url::<ListHidden>(),
        200,
        &encrypted(&json!({"pin": null, "threads": [{"thread_id": "u3", "is_group": 0}]})),
    );
    h.run_until("the hidden chats", |s, _| s.hidden_known());
    assert!(!h.state.hidden_withheld());
    assert!(h.state.is_hidden(&u3()));
    assert!(!h.state.is_hidden(&g1()));
}

/// An account that never hid anything may answer without data, or with data that says nothing:
/// that is "none hidden", not an answer that could not be read.
#[test]
fn an_empty_hidden_list_answer_means_nothing_is_hidden() {
    for data in [
        json!(null),
        json!({}),
        json!(""),
        json!([]),
        json!({"pin": null, "threads": null}),
    ] {
        let device = device();
        let session = stored_session(&device);
        let mut h = Harness::start(Some(session), &device, |http| {
            me_reply(http);
            http.push_ok(&url::<ListHidden>(), 200, &encrypted(&data));
            chat_replies_after_hidden(http);
        });
        h.run_until("the chat list", |s, _| {
            s.conversations().len() == 2 && s.hidden_known()
        });
        assert!(!h.state.hidden_withheld(), "{data}");
        assert!(!h.state.is_hidden(&u3()), "{data}");
        h.run_until("the PIN", |s, _| *s.hidden_pin() == HiddenPin::NotSet);
    }
}

/// The hidden chats are asked for first: a rejected session ends the load right there.
#[test]
fn a_rejected_session_asks_nothing_after_the_hidden_chats() {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start(Some(session), &device, |http| {
        me_reply(http);
        http.push_ok(&url::<ListHidden>(), 200, &api_error(102));
    });
    h.run_until("the failure", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::Error { message } if message.starts_with("Could not load"))
        })
    });
    assert!(h.http.requests_to(&url::<GetGroupList>()).is_empty());
    assert!(h.http.requests_to(&url::<GetLastMsgs>()).is_empty());
}

/// The PIN comes with the hidden set, so it can be asked for even when a later call fails.
#[test]
fn the_pin_is_known_with_the_hidden_set_although_the_list_fails() {
    let device = device();
    let session = stored_session(&device);
    let hash = zalor_model::pin_hash("1234");
    let answer = encrypted(&json!({"pin": hash, "threads": []}));
    let mut h = Harness::start(Some(session), &device, |http| {
        me_reply(http);
        http.push_ok(&url::<ListHidden>(), 200, &answer);
        http.push_ok(&url::<GetGroupList>(), 200, &api_error(160));
    });
    h.run_until("the PIN", |s, _| s.is_hidden_pin("1234"));
    assert!(h.state.hidden_known());
}

/// "Delete all" of a folder asks for many at once; the server gets a few at a time.
#[test]
fn many_deletes_reach_the_server_a_few_at_a_time() {
    let (mut h, _conn) = restored();
    let delete = h.state.delete_conversation(&g1()).unwrap();
    let to = url::<DeleteGroupConversation>();
    h.http
        .route(&to, |_| Ok(reply(encrypted(&json!({"status": 0})))));
    let held: Vec<_> = (0..6).map(|_| h.http.hold(&to)).collect();
    for _ in 0..6 {
        h.send(delete.clone());
    }
    h.requests_to(&to, 4);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(h.http.requests_to(&to).len(), 4);
    drop(held);
    h.requests_to(&to, 6);
}
