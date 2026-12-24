//! Forward, delete for me and add member through the backend (docs/re/message-actions.md).

use zalo_client::api::SendGroupText;
use zalo_client::api::message_actions::{
    DeleteGroupMessage, DeleteUserMessage, ForwardGroups, ForwardUsers, InviteMembers,
};
use zalo_client::api::unverified::SendText;
use zalor_model::GroupMembers;
use zalor_model::group_invite::{InviteProblem, ReportLine};

use super::*;

/// A text message `id` in group g1 from `u5`, loaded into the model and the backend's memory.
fn group_text(h: &mut Harness, conn: &ServerConn, id: &str, text: &str) -> u64 {
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": id, "cliMsgId": "1700000000001", "uidFrom": "u5", "idTo": "g1",
             "dName": "Năm", "msgType": "webchat", "content": text, "ts": "1800000000070"},
        ]}),
    );
    h.run_until("the message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new(id)).is_some())
    });
    row(h, &g1(), id)
}

#[test]
fn forwarding_goes_to_users_and_groups_in_two_calls_then_sends_the_note() {
    let (mut h, conn) = restored();
    let uid = group_text(&mut h, &conn, "71", "xin chào");
    h.http
        .push_ok(&url::<ForwardUsers>(), 200, &encrypted(&json!({})));
    h.http
        .push_ok(&url::<ForwardGroups>(), 200, &encrypted(&json!({})));
    h.http.push_ok(
        &url::<SendGroupText>(),
        200,
        &encrypted(&json!({"msgId": "900"})),
    );
    h.http.push_ok(
        &url::<SendText>(),
        200,
        &encrypted(&json!({"msgId": "901"})),
    );
    let command = h
        .state
        .forward(&g1(), uid, &[u3(), g1()], "xem nhé")
        .unwrap();
    h.send(command);

    let users = h.requests_to(&url::<ForwardUsers>(), 1);
    let p = params(&users[0]);
    assert_eq!(p["msgType"], "8");
    assert_eq!(p["totalIds"], 1);
    assert_eq!(p["toIds"][0]["toUid"], "u3");
    assert_eq!(
        serde_json::from_str::<Value>(p["msgInfo"].as_str().unwrap()).unwrap(),
        json!({"message": "xin chào"})
    );
    let groups = h.requests_to(&url::<ForwardGroups>(), 1);
    let p = params(&groups[0]);
    assert_eq!(p["grids"][0]["grid"], "g1");
    assert!(p.get("imei").is_none());

    // The note follows to each conversation, as a plain text.
    let note_group = h.requests_to(&url::<SendGroupText>(), 1);
    assert_eq!(params(&note_group[0])["message"], "xem nhé");
    let note_user = h.requests_to(&url::<SendText>(), 1);
    assert_eq!(params(&note_user[0])["message"], "xem nhé");
    h.run_until("the result", |s, _| s.info().is_some());
    assert_eq!(
        h.state.info().and_then(|t| t.lines().next()),
        Some("Forwarded to 2 conversations")
    );
}

#[test]
fn a_refused_forward_says_which_chats_missed_it() {
    let (mut h, conn) = restored();
    let uid = group_text(&mut h, &conn, "72", "hello");
    h.http.push_ok(&url::<ForwardUsers>(), 200, &api_error(112));
    let command = h.state.forward(&g1(), uid, &[u3()], "").unwrap();
    h.send(command);
    h.run_until("the failure", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::Forwarded { failed, .. } if failed.len() == 1))
    });
    assert!(h.state.last_error().unwrap().contains("Could not forward"));
    // Without a note nothing more was sent.
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
}

#[test]
fn an_admin_delete_sends_only_me_zero_and_leaves_a_recalled_line() {
    let (mut h, conn) = restored();
    group_text(&mut h, &conn, "75", "spam");
    h.http
        .push_ok(&url::<DeleteGroupMessage>(), 200, &encrypted(&json!({})));
    h.send(Command::DeleteMessage {
        conv: g1(),
        msg: MsgId::new("75"),
        only_me: false,
    });
    let sent = h.requests_to(&url::<DeleteGroupMessage>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["onlyMe"], 0);
    assert_eq!(p["msgs"][0]["ownerId"], "u5");
    h.run_until("the recalled line", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("75")))
            .is_some_and(|m| m.body == zalor_model::MessageBody::Recalled)
    });
}

#[test]
fn delete_for_me_sends_only_me_and_removes_the_message_when_confirmed() {
    let (mut h, conn) = restored();
    let uid = group_text(&mut h, &conn, "73", "to delete");
    h.http
        .push_ok(&url::<DeleteGroupMessage>(), 200, &encrypted(&json!({})));
    // The message is in the synced history too.
    let history = zalo_client::sync2::HistoryStore::dir_in(
        h.dir.path(),
        h.state.account().unwrap().user_id.as_str(),
    );
    std::fs::create_dir_all(&history).unwrap();
    let file = history.join("g_g1.json");
    let synced = json!({"version": 1, "group": true, "threadId": "g1", "partition": "group/x",
        "globalId": "x", "lastTs": 1, "syncedAt": 1, "messages": [
            {"msgId": "73", "cliMsgId": "1", "uidFrom": "u5", "ts": 1, "msgType": 1,
             "status": 3, "content": "to delete"}]});
    std::fs::write(&file, synced.to_string()).unwrap();
    let command = h.state.delete_for_me(&g1(), uid).unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<DeleteGroupMessage>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["grid"], "g1");
    assert_eq!(p["onlyMe"], 1);
    assert_eq!(p["msgs"][0]["globalMsgId"], "73");
    assert_eq!(p["msgs"][0]["cliMsgId"], "1700000000001");
    assert_eq!(p["msgs"][0]["ownerId"], "u5");
    h.run_until("the message gone", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("73")).is_none())
    });

    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("to delete")
    );

    // A refusal keeps the message and says so.
    let uid = group_text(&mut h, &conn, "74", "keeper");
    h.http
        .push_ok(&url::<DeleteGroupMessage>(), 200, &api_error(112));
    let command = h.state.delete_for_me(&g1(), uid).unwrap();
    h.send(command);
    h.run_until("the failure", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::DeleteFailed { .. }))
    });
    assert!(h.state.messages(&g1()).unwrap().by_uid(uid).is_some());
    assert!(
        h.state
            .last_error()
            .unwrap()
            .contains("Could not delete the message")
    );
}

#[test]
fn delete_for_me_in_a_1_1_chat_uses_the_message_call() {
    let (mut h, conn) = restored();
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "81", "cliMsgId": "3", "uidFrom": "u3", "idTo": "0",
            "msgType": "webchat", "content": "tin riêng", "ts": "1800000000081"}]}),
    );
    h.run_until("the 1-1 message", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("81")).is_some())
    });
    h.http
        .push_ok(&url::<DeleteUserMessage>(), 200, &encrypted(&json!({})));
    let uid = row(&h, &u3(), "81");
    let command = h.state.delete_for_me(&u3(), uid).unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<DeleteUserMessage>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["toid"], "u3");
    assert_eq!(p["onlyMe"], 1);
    assert_eq!(p["imei"].as_str().map(str::is_empty), Some(false));
    h.run_until("the message gone", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("81")).is_none())
    });
}

#[test]
fn adding_members_invites_them_and_reports_who_was_refused() {
    let (mut h, _conn) = restored();
    h.state.apply(ClientEvent::GroupMembersLoaded {
        conv: g1(),
        members: GroupMembers {
            members: vec![UserId::new(UID), UserId::new("u5")],
            admins: vec![],
            owner: None,
        },
        profiles: vec![],
    });
    h.http.push_ok(
        &url::<InviteMembers>(),
        200,
        &encrypted(&json!({"error_data": {"240": ["u8"]}})),
    );
    let command = h
        .state
        .add_members(
            &g1(),
            &[UserId::new("u3"), UserId::new("u8"), UserId::new("u5")],
        )
        .unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<InviteMembers>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["grid"], "g1");
    assert_eq!(p["members"], json!(["u3", "u8"]));
    assert_eq!(p["memberTypes"], json!([-1, -1]));
    h.run_until("the answer", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::MembersAdded { .. }))
    });
    let report = h.state.invites().report.clone().unwrap();
    assert_eq!(report.added, 1);
    assert_eq!(
        report.lines,
        [ReportLine::Person(
            UserId::new("u8"),
            InviteProblem::ApprovalSent
        )]
    );
    let members = h.state.composer().members(&g1()).unwrap();
    assert!(members.members.contains(&UserId::new("u3")));
    assert!(!members.members.contains(&UserId::new("u8")));
}
