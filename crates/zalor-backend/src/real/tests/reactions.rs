//! Reactions, pins, sending and presence.

use super::*;
use zalor_model::outbox::OutboxCommand;

// --- reactions and pins (docs/re/reactions-and-pins.md) ---------------------------------------

/// A server refusal with `code`.
pub(super) fn api_error(code: i64) -> String {
    json!({"error_code": code, "error_message": "refused"}).to_string()
}

/// The row id of message `id` in `conv`.
pub(super) fn row(h: &Harness, conv: &ConvId, id: &str) -> u64 {
    h.state
        .messages(conv)
        .and_then(|w| w.by_server_id(&MsgId::new(id)))
        .map(|m| m.uid)
        .expect("message loaded")
}

/// `user`'s reactions on message `id` of `conv`, as `(emoji, count)`.
pub(super) fn reactions_of(h: &Harness, conv: &ConvId, id: &str, user: &str) -> Vec<(String, u32)> {
    h.state
        .messages(conv)
        .and_then(|w| w.by_server_id(&MsgId::new(id)))
        .map(|m| {
            m.reactions
                .of_user(&UserId::new(user))
                .into_iter()
                .map(|(e, n)| (e.to_owned(), n))
                .collect()
        })
        .unwrap_or_default()
}

/// The `message` JSON of the first `react_list` item of a reaction request.
pub(super) fn react_message(req: &HttpRequest) -> Value {
    let p = params(req);
    serde_json::from_str(p["react_list"][0]["message"].as_str().unwrap()).unwrap()
}

pub(super) fn push_reaction(
    conn: &ServerConn,
    id: &str,
    from: &str,
    target: &str,
    icon: &str,
    r_type: i64,
) {
    let content = json!({"rMsg": [{"gMsgID": target, "cMsgID": 1, "msgType": 2}],
                         "rIcon": icon, "rType": r_type, "source": 6});
    assert!(conn.push(
        612,
        0,
        &json!({"lastActionId": id, "reacts": [], "reactGroups": [
            {"msgId": id, "cliMsgId": "9", "uidFrom": from, "idTo": "g1",
             "msgType": "chat.reaction", "content": content.to_string(), "ts": "1800000000100"}
        ]}),
    ));
}

#[test]
fn reactions_are_sent_with_the_message_type_and_follow_realtime() {
    let (mut h, conn) = restored();
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": "70", "cliMsgId": "1700000000001", "uidFrom": "u5", "idTo": "g1",
             "dName": "Năm", "msgType": "chat.photo",
             "content": {"title": "", "href": "https://x/p.jpg"}, "ts": "1800000000070"},
        ]}),
    );
    h.run_until("the photo", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("70")).is_some())
    });
    let uid = row(&h, &g1(), "70");

    // Optimistic: the model shows it before the server answers.
    h.http.push_ok(
        &url::<GroupReact>(),
        200,
        &encrypted(&json!({"msgIds": [70]})),
    );
    let command = h.state.react(&g1(), uid, Some("❤")).unwrap();
    assert_eq!(
        reactions_of(&h, &g1(), "70", UID),
        vec![("❤".to_owned(), 1)]
    );
    h.send(command);
    let sent = h.requests_to(&url::<GroupReact>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["grid"], "g1");
    let m = react_message(&sent[0]);
    assert_eq!(m["rIcon"], "/-heart");
    assert_eq!(m["rType"], 5);
    assert_eq!(m["rMsg"][0]["gMsgID"], "70");
    assert_eq!(m["rMsg"][0]["cMsgID"], 1_700_000_000_001_u64);
    // The photo's client type, from the stored message.
    assert_eq!(m["rMsg"][0]["msgType"], 2);

    // The echo of the own reaction settles it; someone else's adds; a repeat is dropped.
    push_reaction(&conn, "r1", "0", "70", "/-heart", 5);
    push_reaction(&conn, "r2", "u6", "70", ":>", 0);
    push_reaction(&conn, "r2", "u6", "70", ":>", 0);
    h.run_until("u6's reaction", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("70")))
            .is_some_and(|m| m.reactions.total() >= 2)
    });
    push_reaction(&conn, "r3", "u6", "70", ":-h", 20);
    h.run_until("u6's second reaction", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("70")))
            .is_some_and(|m| m.reactions.total() >= 3)
    });
    assert_eq!(
        reactions_of(&h, &g1(), "70", UID),
        vec![("❤".to_owned(), 1)]
    );
    let mut theirs = reactions_of(&h, &g1(), "70", "u6");
    theirs.sort();
    assert_eq!(theirs, vec![("😆".to_owned(), 1), ("😡".to_owned(), 1)]);

    // A refusal rolls the optimistic reaction back and says why.
    h.http.push_ok(&url::<GroupReact>(), 200, &api_error(112));
    let command = h.state.react(&g1(), uid, Some("😮")).unwrap();
    h.send(command);
    h.run_until("the rollback", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::ReactionFailed { .. }))
    });
    assert_eq!(
        reactions_of(&h, &g1(), "70", UID),
        vec![("❤".to_owned(), 1)]
    );
    assert!(h.state.last_error().unwrap().contains("Could not react"));

    // Taking back sends rType -1; a removal from u6 clears theirs.
    h.http
        .push_ok(&url::<GroupReact>(), 200, &encrypted(&json!({})));
    let command = h.state.react(&g1(), uid, None).unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<GroupReact>(), 3);
    let m = react_message(&sent[2]);
    assert_eq!(
        (m["rIcon"].as_str(), m["rType"].as_i64()),
        (Some(""), Some(-1))
    );
    assert!(reactions_of(&h, &g1(), "70", UID).is_empty());
    push_reaction(&conn, "r4", "u6", "70", "", -1);
    h.run_until("u6's removal", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("70")))
            .is_some_and(|m| m.reactions.is_empty())
    });
}

#[test]
fn one_to_one_reactions_use_the_message_call() {
    let (mut h, conn) = restored();
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "80", "cliMsgId": "3", "uidFrom": "u3", "idTo": "0",
            "msgType": "webchat", "content": "tin riêng", "ts": "1800000000080"}]}),
    );
    h.run_until("the 1-1 message", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("80")).is_some())
    });
    h.http
        .push_ok(&url::<React>(), 200, &encrypted(&json!({"msgIds": [80]})));
    let uid = row(&h, &u3(), "80");
    let command = h.state.react(&u3(), uid, Some("👍")).unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<React>(), 1);
    assert_eq!(params(&sent[0])["toid"], "u3");
    let m = react_message(&sent[0]);
    assert_eq!(
        (m["rIcon"].as_str(), m["rType"].as_i64()),
        (Some("/-strong"), Some(3))
    );
    assert_eq!(m["rMsg"][0]["msgType"], 1);

    // A message the backend never saw cannot be reacted to: rolled back with the reason.
    h.send(Command::React {
        conv: u3(),
        msg: MsgId::new("999"),
        emoji: Some("👍".into()),
    });
    h.run_until("the failure", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::ReactionFailed { reason, .. } if reason.contains("not loaded"))
        })
    });
}

/// A pinned-message topic as the server sends it.
pub(super) fn topic(id: &str, msg: &str, title: &str) -> Value {
    json!({"id": id, "type": 2, "creatorId": "u5", "createTime": 1_900_000_000_000_i64,
           "params": json!({"client_msg_id": "1", "global_msg_id": msg, "senderUid": "u5",
                            "senderName": "Năm", "title": title, "msg_type": 1}).to_string()})
}

pub(super) fn pinned_ids(h: &Harness, conv: &ConvId) -> Vec<String> {
    h.state
        .pins(conv)
        .map(|b| {
            b.items()
                .iter()
                .map(|p| p.msg.as_str().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn group_control(conn: &ServerConn, act: &str, data: &Value) {
    assert!(conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": "group", "act": act, "data": data.to_string()}}]}),
    ));
}

#[test]
#[allow(clippy::too_many_lines)] // one scenario, step by step
fn group_pins_load_pin_unpin_and_follow_realtime() {
    let (mut h, conn) = restored();
    *h.group_pins.lock().unwrap() = json!({
        "items": [topic("t1", "48", "older pin"),
                  {"id": "n1", "type": 0, "params": "{\"title\":\"a note\"}"}],
        "boardVersion": 7, "pinLimit": 10
    });
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": "70", "cliMsgId": "1700000000001", "uidFrom": "u5", "idTo": "g1",
             "dName": "Năm", "msgType": "webchat", "content": "pin me", "ts": "1800000000070"},
        ]}),
    );
    h.run_until("the message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("70")).is_some())
    });
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &encrypted(&json!(json!({"hasMore": 0, "groupMsgs": []}).to_string())),
    );
    open(&mut h, &g1());
    // The history too: it takes its answer from the same queue as the pin below.
    h.run_until("the pins", |s, seen| {
        s.pins(&g1()).is_some_and(zalor_model::PinBoard::is_loaded)
            && seen.iter().any(|e| {
                matches!(
                    e,
                    ClientEvent::HistoryLoaded { .. } | ClientEvent::HistoryUnavailable { .. }
                )
            })
    });
    // A pinned note is on the board too.
    assert_eq!(pinned_ids(&h, &g1()), vec!["48", "topic:0:n1:"]);
    let pin = &h.state.pins(&g1()).unwrap().items()[0];
    assert_eq!(pin.preview, "older pin");
    assert_eq!(pin.sender, UserId::new("u5"));
    assert_eq!(pin.pinned_by, Some(UserId::new("u5")));
    let list = h.requests_to(&url::<GetGroupPins>(), 1);
    assert_eq!(params(&list[0])["groupId"], "g1");

    // Pin: createv2 with the message's params; the answer's topic goes on top.
    h.http.push_ok(
        &url::<PinGroupMessage>(),
        200,
        &encrypted(&topic("t2", "70", "pin me")),
    );
    let uid = row(&h, &g1(), "70");
    let command = h.state.set_pinned(&g1(), uid, true).unwrap();
    h.send(command);
    h.run_until("pinned", |s, _| s.is_pinned(&g1(), &MsgId::new("70")));
    assert_eq!(pinned_ids(&h, &g1()), vec!["70", "48", "topic:0:n1:"]);
    let sent = h.requests_to(&url::<PinGroupMessage>(), 1);
    let p = params(&sent[0]);
    assert_eq!(
        (p["grid"].as_str(), p["type"].as_i64()),
        (Some("g1"), Some(2))
    );
    let topic_params: Value = serde_json::from_str(p["params"].as_str().unwrap()).unwrap();
    assert_eq!(topic_params["global_msg_id"], "70");
    assert_eq!(topic_params["title"], "pin me");
    assert_eq!(topic_params["msg_type"], 1);

    // Unpin with a stale board version: the board is reloaded and the call retried once.
    *h.group_pins.lock().unwrap() = json!({
        "items": [topic("t2", "70", "pin me"), topic("t1", "48", "older pin")],
        "boardVersion": 9, "pinLimit": 10
    });
    h.http.push_ok(
        &url::<UnpinGroupTopic>(),
        200,
        &api_error(INVALID_BOARD_VERSION),
    );
    h.http
        .push_ok(&url::<UnpinGroupTopic>(), 200, &encrypted(&json!({})));
    let command = h.state.set_pinned(&g1(), uid, false).unwrap();
    h.send(command);
    h.run_until("unpinned", |s, _| !s.is_pinned(&g1(), &MsgId::new("70")));
    let sent = h.requests_to(&url::<UnpinGroupTopic>(), 2);
    let retry = params(&sent[1]);
    assert_eq!(retry["topic"]["topicId"], "t2");
    assert_eq!(retry["topic"]["topicType"], 2);
    assert_eq!(retry["boardVersion"], 9);

    // Realtime: pinned elsewhere, then unpinned elsewhere.
    group_control(
        &conn,
        "new_pin_topic",
        &json!({"groupId": "g1", "topic": topic("t3", "71", "from the phone"),
                "oldBoardVersion": 9, "boardVersion": 10}),
    );
    h.run_until("the realtime pin", |s, _| {
        s.is_pinned(&g1(), &MsgId::new("71"))
    });
    assert_eq!(pinned_ids(&h, &g1()), vec!["71", "48"]);
    group_control(
        &conn,
        "unpin_topic",
        &json!({"groupId": "g1", "topic": {"id": "t3", "type": 2},
                "oldBoardVersion": 10, "boardVersion": 11}),
    );
    h.run_until("the realtime unpin", |s, _| {
        !s.is_pinned(&g1(), &MsgId::new("71"))
    });
    assert_eq!(pinned_ids(&h, &g1()), vec!["48"]);

    // A full board: the pin fails with a readable reason and the board stays.
    h.http
        .push_ok(&url::<PinGroupMessage>(), 200, &api_error(268));
    let command = h.state.set_pinned(&g1(), uid, true).unwrap();
    h.send(command);
    h.run_until("the failure", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::PinFailed { .. }))
    });
    assert!(h.state.last_error().unwrap().contains("full"));
    assert_eq!(pinned_ids(&h, &g1()), vec!["48"]);
}

#[test]
fn one_to_one_pins_use_the_friend_board() {
    let (mut h, conn) = restored();
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "80", "cliMsgId": "3", "uidFrom": "u3", "idTo": "0",
            "msgType": "webchat", "content": "tin riêng", "ts": "1800000000080"}]}),
    );
    h.run_until("the 1-1 message", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("80")).is_some())
    });
    open(&mut h, &u3());
    h.run_until("the empty board", |s, _| {
        s.pins(&u3()).is_some_and(zalor_model::PinBoard::is_loaded)
    });
    h.http.push_ok(
        &url::<zalo_client::api::pins::PinFriendMessage>(),
        200,
        &encrypted(&json!({"data": {"id": "f1", "type": 2,
            "params": "{\"global_msg_id\":\"80\",\"senderUid\":\"u3\",\"title\":\"tin riêng\",\"msg_type\":1}"},
            "version": 3})),
    );
    let uid = row(&h, &u3(), "80");
    let command = h.state.set_pinned(&u3(), uid, true).unwrap();
    h.send(command);
    h.run_until("pinned", |s, _| s.is_pinned(&u3(), &MsgId::new("80")));
    assert_eq!(h.state.pins(&u3()).unwrap().items()[0].preview, "tin riêng");

    h.http
        .push_ok(&url::<UnpinFriendTopics>(), 200, &encrypted(&json!({})));
    let command = h.state.set_pinned(&u3(), uid, false).unwrap();
    h.send(command);
    h.run_until("unpinned", |s, _| !s.is_pinned(&u3(), &MsgId::new("80")));
    let sent = h.requests_to(&url::<UnpinFriendTopics>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["conversationId"], "u3");
    assert_eq!(p["topics"][0]["topicId"], "f1");
    assert_eq!(p["version"], 3);
}

/// Opening a group asks for its pinned messages and its group tools together; both read one
/// `board/pin/list`: the pinned message reaches the pin banner, the pinned note its flag.
#[test]
fn group_open_fetches_the_pin_board_once() {
    use zalo_client::api::group_tools::{ListBoard, ListGroupReminders};
    use zalor_model::{ToolCommand, ToolEvent};
    let (mut h, _conn) = restored();
    *h.group_pins.lock().unwrap() = json!({
        "items": [topic("t1", "48", "a pinned message"),
                  {"id": 5, "type": 0, "params": "{\"title\":\"a note\"}"}],
        "boardVersion": 3, "pinLimit": 10
    });
    h.http.push_ok(
        &url::<ListBoard>(),
        200,
        &encrypted(&json!({"count": 1, "items": [
            {"boardType": 1, "data": {"id": 5, "type": 0, "creatorId": "u5",
                                      "params": "{\"title\":\"a note\"}"}},
        ]})),
    );
    h.http
        .push_ok(&url::<ListGroupReminders>(), 200, &encrypted(&json!("[]")));
    h.send(Command::LoadPins { conv: g1() });
    h.send(Command::GroupTools(ToolCommand::Load { conv: g1() }));
    h.run_until("pins and tools", |s, seen| {
        s.pins(&g1()).is_some_and(zalor_model::PinBoard::is_loaded)
            && seen
                .iter()
                .any(|e| matches!(e, ClientEvent::GroupTools(ToolEvent::Loaded { .. })))
    });
    assert_eq!(pinned_ids(&h, &g1()), vec!["48", "topic:0:5:"]);
    let board = h.state.group_tools().board(&g1()).unwrap();
    assert!(
        board.notes.iter().any(|n| n.id == "5" && n.pinned),
        "{board:?}"
    );
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(h.http.requests_to(&url::<GetGroupPins>()).len(), 1);
}

/// A pinned poll is listed, and is unpinned as a poll topic.
#[test]
fn a_pinned_poll_is_listed_and_unpinned() {
    let (mut h, _conn) = restored();
    *h.group_pins.lock().unwrap() = json!({
        "items": [{"id": "t9", "type": 3, "creatorId": "u5",
                   "params": "{\"pollId\":42,\"question\":\"Lunch?\"}"}],
        "boardVersion": 4, "pinLimit": 10
    });
    h.send(Command::LoadPins { conv: g1() });
    h.run_until("the pinned poll", |s, _| {
        s.pins(&g1()).is_some_and(|b| !b.items().is_empty())
    });
    assert_eq!(pinned_ids(&h, &g1()), vec!["topic:3:t9:42"]);
    h.http
        .push_ok(&url::<UnpinGroupTopic>(), 200, &encrypted(&json!({})));
    let msg = MsgId::new("topic:3:t9:42");
    let command = h.state.set_pinned_id(&g1(), &msg, false).unwrap();
    h.send(command);
    h.run_until("unpinned", |s, _| !s.is_pinned(&g1(), &msg));
    let sent = h.requests_to(&url::<UnpinGroupTopic>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["topic"]["topicId"], "t9");
    assert_eq!(p["topic"]["topicType"], 3);
}

/// "Your data is up to date" to a request for version 0 is an empty board, not a failure.
#[test]
fn an_up_to_date_board_is_empty() {
    let (mut h, _conn) = restored();
    *h.group_pins.lock().unwrap() = json!({"error_code": 265, "error_message": "up to date"});
    h.send(Command::LoadPins { conv: g1() });
    h.run_until("the empty board", |s, _| {
        s.pins(&g1()).is_some_and(zalor_model::PinBoard::is_loaded)
    });
    assert!(pinned_ids(&h, &g1()).is_empty());
}

/// "Pin to top" saves the whole board with that pin first and the others behind it.
#[test]
fn pin_to_top_sends_every_pin_with_the_chosen_one_first() {
    use zalo_client::api::pins::ReorderGroupPins;
    let (mut h, _conn) = restored();
    *h.group_pins.lock().unwrap() = json!({
        "items": [topic("t1", "48", "first"),
                  {"id": 5, "type": 0, "params": "{\"title\":\"a note\"}"},
                  topic("t2", "49", "second")],
        "boardVersion": 7, "pinLimit": 10
    });
    h.http
        .push_ok(&url::<ReorderGroupPins>(), 200, &encrypted(&json!({})));
    h.send(Command::PinToTop {
        conv: g1(),
        msg: MsgId::new("49"),
    });
    let sent = h.requests_to(&url::<ReorderGroupPins>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["boardVersion"], 7);
    let order: Vec<_> = p["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["topicId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(order, ["t2", "t1", "5"]);
    h.run_until("on top", |s, _| {
        s.pins(&g1())
            .and_then(|b| b.items().first())
            .is_some_and(|p| p.msg.as_str() == "49")
    });
}

/// A 1-1 text goes out through `message/sms` (`SendText`); a refusal fails the row, and the
/// retry sends the same `clientId` again and is acknowledged.
#[test]
fn one_to_one_send_and_retry() {
    use zalo_client::api::unverified::SendText;
    let (mut h, _conn) = restored();
    let command = h
        .state
        .send_text(&u3(), "chào bạn", Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.http.push_ok(&url::<SendText>(), 200, &api_error(114));
    h.send(command);
    h.run_until("the failure", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| matches!(m.status, DeliveryStatus::Failed { .. }))
    });
    let retry = h.state.retry_send(&u3(), local_id).expect("a retry");
    let again = OutboxCommand::Retry { local_id };
    assert_eq!(retry, Command::Outbox(again));
    h.http
        .push_ok(&url::<SendText>(), 200, &ok(&json!({"msgId": "901"})));
    h.send(retry);
    h.run_until("the ack", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| m.server_id == Some(MsgId::new("901")))
    });
    let sent = h.requests_to(&url::<SendText>(), 2);
    for request in &sent {
        let p = params(request);
        assert_eq!(p["toid"], "u3");
        assert_eq!(p["message"], "chào bạn");
        assert_eq!(p["clientId"], json!(local_id.0));
    }
    assert!(sent[0].url.as_str().contains("nretry="), "{}", sent[0].url);
}

#[test]
fn presence_events_and_calls() {
    use zalo_client::api::unverified::{SeenV2, UserDelivered, UserTyping};
    use zalo_client::api::{GetLastOnline, GroupTyping};
    let (mut h, conn) = restored();
    for call_url in [
        url::<UserTyping>(),
        url::<SeenV2>(),
        url::<UserDelivered>(),
        url::<GroupTyping>(),
    ] {
        h.http
            .route(&call_url, |_| Ok(reply(ok(&json!({"status": 0})))));
    }
    h.http.route(&url::<GetLastOnline>(), |_| {
        Ok(reply(encrypted(
            &json!({"lastOnline": 1_900_000_000_000_i64}),
        )))
    });

    // Typing, 1-1 and group, and an online-status push.
    conn.push(
        602,
        0,
        &json!({"actions": [
            {"act_type": "typing", "act": "typing", "data": "\"uid\":\"u3\",\"ts\":\"1\",\"isPC\":0"},
            {"act_type": "typing", "act": "gtyping", "data": "\"uid\":\"u5\",\"gid\":\"g1\",\"ts\":\"1\""},
            {"act_type": "profile", "act": "online_status",
             "data": "{\"uid\":\"u7\",\"lastOnline\":1800000000123}"}
        ]}),
    );
    // The model stamps the indicators with the wall clock of the backend.
    let soon = Timestamp(super::super::map::now().millis() + 1);
    h.run_until("typing", |s, _| {
        s.typers(&u3(), soon).len() == 1
            && s.typers(&g1(), soon).len() == 1
            && s.last_active(&UserId::new("u7")).is_some()
    });
    assert_eq!(
        h.state.last_active(&UserId::new("u7")),
        Some(Timestamp(1_800_000_000_123))
    );

    // Group seen receipt: who has read.
    conn.push(
        522,
        0,
        &json!({"delivereds": [{"msgId": "900", "seen": 1, "deliveredUids": [],
            "seenUids": ["u2", "u5"], "groupId": "g1", "mSTs": 2}]}),
    );
    h.run_until("seen by", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::SeenBy { users, .. } if users.len() == 2))
    });

    // 1-1 incoming message: delivered receipt, then a read receipt on MarkRead.
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "80", "cliMsgId": "3", "uidFrom": "u3", "idTo": "100",
            "msgType": "webchat", "content": "hi", "ts": "1800000000080"}]}),
    );
    h.requests_to(&url::<UserDelivered>(), 1);
    h.send(Command::MarkRead {
        conv: u3(),
        up_to: MsgId::new("80"),
    });
    let seen = h.requests_to(&url::<SeenV2>(), 1);
    let infos: Value =
        serde_json::from_str(params(&seen[0])["msgInfos"].as_str().unwrap()).unwrap();
    assert_eq!(infos["senderId"], "u3");
    assert_eq!(infos["data"][0]["gmi"], "80");

    // Own typing and the last-online lookup.
    h.send(Command::SendTyping { conv: u3() });
    h.send(Command::SendTyping { conv: g1() });
    let typing = h.requests_to(&url::<UserTyping>(), 1);
    assert_eq!(params(&typing[0])["toid"], "u3");
    let typing = h.requests_to(&url::<GroupTyping>(), 1);
    assert_eq!(params(&typing[0])["grid"], "g1");
    h.send(Command::LoadLastOnline {
        user: UserId::new("u3"),
    });
    h.run_until("last online", |s, _| {
        s.last_active(&UserId::new("u3")) == Some(Timestamp(1_900_000_000_000))
    });
}
