//! The row menu's account-side settings, the contact tab's marks and deletes made on another
//! device, against the scripted server (`docs/re/chat-list-actions.md` §10 to §13,
//! `docs/re/contacts.md` §6, `docs/re/message-actions.md` §2).

use zalo_client::api::contact_tab::{
    DeleteGroupInvites, JoinFromInvites, ListGroupInvites, ReadContactTab, ReadRequests,
};
use zalo_client::api::contacts::{ListRecommendations, ListSentRequests, RemoveFriend};
use zalo_client::api::row_actions::{
    RemoveNickname, ReportAbuse, SetMute, UpdateHiddenPin, UpdateNickname,
};
use zalo_client::api::{GetMute, ListAliases};
use zalor_model::{
    ContactsEvent, HiddenPin, ListEvent, MUTE_FOREVER, MuteUpdate, ReportReason, ReportState,
    pin_hash,
};

use super::*;

fn control(conn: &ServerConn, act_type: &str, act: &str, data: &Value) {
    assert!(conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": act_type, "act": act, "data": data.to_string()}}]}),
    ));
}

fn empty() -> String {
    encrypted(&json!({}))
}

fn now_secs() -> i64 {
    super::super::map::now().millis() / 1000
}

/// [`restored`], with the account-side reads of the sign-in answered as `script` says.
fn restored_with(script: impl FnOnce(&ScriptedTransport)) -> (Harness, ServerConn) {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start(Some(session), &device, |http| {
        me_reply(http);
        chat_replies_after_hidden(http);
        http.route(&url::<GroupDelivered>(), |_| Ok(reply(ok(&json!("")))));
        http.route(&url::<SubtabSeen>(), |_| {
            Ok(reply(ok(&json!({"status": 0}))))
        });
        script(http);
        // Unless `script` answers it (the first route wins).
        http.route(&url::<ListHidden>(), |_| {
            Ok(reply(encrypted(&json!({"pin": null, "threads": []}))))
        });
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    let conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    (h, conn)
}

fn list_events(seen: &[ClientEvent]) -> Vec<&ListEvent> {
    seen.iter()
        .filter_map(|e| match e {
            ClientEvent::List(l) => Some(l),
            _ => None,
        })
        .collect()
}

#[test]
fn sign_in_reads_the_mutes_the_nicknames_and_the_pin() {
    let start = now_secs();
    let (mut h, _conn) = restored_with(|http| {
        http.route(&url::<GetMute>(), move |_| {
            Ok(reply(encrypted(&json!({
                "chatEntries": [{"id": "u3", "duration": -1, "startTime": start,
                    "systemTime": start, "muteMode": 0}],
                "groupChatEntries": [
                    {"id": "g1", "duration": 3600, "startTime": start, "systemTime": start},
                    {"id": "g9", "duration": 60, "startTime": 5, "systemTime": 5}]
            }))))
        });
        http.route(&url::<ListAliases>(), |_| {
            Ok(reply(encrypted(&json!({
                "items": [{"userId": "u3", "alias": "Ba của tôi"}, {"userId": "u8", "alias": ""}],
                "updateTime": "1", "hasMore": 0
            }))))
        });
    });
    h.run_until("mutes and nicknames", |s, seen| {
        s.nickname(&UserId::new("u3")).is_some()
            && list_events(seen)
                .iter()
                .any(|e| matches!(e, ListEvent::MutesLoaded(_)))
    });
    let updates = h.state.take_mute_updates();
    let [MuteUpdate::Replace(entries)] = updates.as_slice() else {
        panic!("{updates:?}");
    };
    // The group mute that ended long ago is not listed.
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(
        entries
            .iter()
            .any(|e| e.conv == u3() && e.until_ms == MUTE_FOREVER)
    );
    let g = entries.iter().find(|e| e.conv == g1()).unwrap();
    assert_eq!(g.until_ms, (start + 3600) * 1000);
    // The nickname is on the person's chat and name.
    assert_eq!(h.state.display_name(&UserId::new("u3")), "Ba của tôi");
    assert_eq!(h.state.conversation(&u3()).unwrap().name, "Ba của tôi");
}

#[test]
fn the_pin_status_comes_with_the_chat_list() {
    let (mut h, _conn) = restored_with(|http| {
        http.route(&url::<ListHidden>(), |_| {
            Ok(reply(encrypted(
                &json!({"pin": pin_hash("2468"), "threads": []}),
            )))
        });
    });
    h.run_until("the pin", |s, _| *s.hidden_pin() != HiddenPin::Unknown);
    assert!(h.state.is_hidden_pin("2468"));
    assert!(!h.state.is_hidden_pin("2469"));
}

#[test]
fn no_pin_on_the_server_means_hiding_starts_with_making_one() {
    let (mut h, _conn) = restored_with(|http| {
        http.route(&url::<ListHidden>(), |_| {
            Ok(reply(encrypted(&json!({"pin": null, "threads": []}))))
        });
    });
    h.run_until("the pin", |s, _| *s.hidden_pin() == HiddenPin::NotSet);
}

#[test]
fn a_mute_is_written_to_the_server() {
    let (h, _conn) = restored();
    h.http.route(&url::<SetMute>(), |_| Ok(reply(empty())));
    h.send(
        h.state
            .mute_command(&g1(), Some(1_700_003_600_000), Timestamp(1_700_000_000_000)),
    );
    let sent = h.requests_to(&url::<SetMute>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["toid"], "g1");
    assert_eq!(p["muteType"], 2);
    assert_eq!(p["action"], 1);
    assert_eq!(p["duration"], 3600);
    assert_eq!(p["startTime"], 1_700_000_000);

    h.send(
        h.state
            .mute_command(&u3(), Some(MUTE_FOREVER), Timestamp(1_700_000_000_000)),
    );
    let sent = h.requests_to(&url::<SetMute>(), 2);
    let p = params(&sent[1]);
    assert_eq!(
        (p["muteType"].clone(), p["duration"].clone()),
        (json!(1), json!(-1))
    );

    h.send(
        h.state
            .mute_command(&u3(), None, Timestamp(1_700_000_000_000)),
    );
    let sent = h.requests_to(&url::<SetMute>(), 3);
    assert_eq!(params(&sent[2])["action"], 3);
}

#[test]
fn a_refused_mute_is_reported_but_the_local_mute_stands() {
    let (mut h, _conn) = restored();
    h.http
        .route(&url::<SetMute>(), |_| Ok(reply(api_error(112))));
    h.send(
        h.state
            .mute_command(&g1(), Some(MUTE_FOREVER), Timestamp(1)),
    );
    h.run_until("the error", |s, _| s.last_error().is_some());
}

#[test]
fn another_devices_mute_and_unmute_arrive_as_controls() {
    let (mut h, conn) = restored();
    let start = now_secs();
    control(
        &conn,
        "mute",
        "set",
        &json!({"toId": "g1", "duration": 7200, "systemTime": start, "startTime": start,
            "muteType": 2}),
    );
    control(
        &conn,
        "mute",
        "unset",
        &json!({"toId": "u3", "muteType": 1}),
    );
    h.run_until("both", |_, seen| {
        list_events(seen)
            .iter()
            .filter(|e| matches!(e, ListEvent::MuteChanged { .. }))
            .count()
            == 2
    });
    let updates = h.state.take_mute_updates();
    assert!(updates.contains(&MuteUpdate::One {
        conv: g1(),
        until_ms: Some((start + 7200) * 1000)
    }));
    assert!(updates.contains(&MuteUpdate::One {
        conv: u3(),
        until_ms: None
    }));
}

#[test]
fn a_nickname_is_saved_removed_and_rolled_back() {
    let (mut h, _conn) = restored();
    h.http.push_ok(&url::<UpdateNickname>(), 200, &empty());
    let command = h.state.set_nickname(&UserId::new("u3"), "Anh Ba").unwrap();
    assert_eq!(h.state.conversation(&u3()).unwrap().name, "Anh Ba");
    h.send(command);
    let sent = h.requests_to(&url::<UpdateNickname>(), 1);
    let p = params(&sent[0]);
    assert_eq!(
        (p["friendId"].clone(), p["alias"].clone()),
        (json!("u3"), json!("Anh Ba"))
    );

    h.http.push_ok(&url::<RemoveNickname>(), 200, &empty());
    let command = h.state.set_nickname(&UserId::new("u3"), "").unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<RemoveNickname>(), 1);
    assert_eq!(params(&sent[0])["friendId"], "u3");

    // A refusal puts the previous name back.
    h.http
        .push_ok(&url::<UpdateNickname>(), 200, &api_error(112));
    let before = h.state.conversation(&u3()).unwrap().name.clone();
    let command = h.state.set_nickname(&UserId::new("u3"), "Nope").unwrap();
    h.send(command);
    h.run_until("rolled back", |s, _| {
        s.last_error().is_some() && s.nickname(&UserId::new("u3")).is_none()
    });
    assert_eq!(h.state.conversation(&u3()).unwrap().name, before);
}

#[test]
fn another_device_changing_a_nickname_rereads_the_list() {
    let answer = Arc::new(Mutex::new(json!({"items": [], "hasMore": 0})));
    let served = answer.clone();
    let (mut h, conn) = restored_with(move |http| {
        http.route(&url::<ListAliases>(), move |_| {
            let data = served
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            Ok(reply(encrypted(&data)))
        });
    });
    *answer.lock().unwrap_or_else(PoisonError::into_inner) =
        json!({"items": [{"userId": "u3", "alias": "Mới"}], "hasMore": 0});
    control(&conn, "alias", "update", &json!({}));
    h.run_until("the nickname", |s, _| {
        s.nickname(&UserId::new("u3")) == Some("Mới")
    });
}

#[test]
fn the_pin_is_set_with_its_hash_and_the_server_copy_follows() {
    let (mut h, _conn) = restored();
    h.http.push_ok(&url::<UpdateHiddenPin>(), 200, &empty());
    let command = h.state.set_hidden_pin("1234").unwrap();
    h.send(command);
    h.run_until("the pin", |s, _| s.is_hidden_pin("1234"));
    let sent = h.requests_to(&url::<UpdateHiddenPin>(), 1);
    assert_eq!(params(&sent[0])["new_pin"], pin_hash("1234"));
    assert!(h.state.is_hidden_pin("1234"));
}

#[test]
fn a_refused_pin_reaches_the_error_line() {
    let (mut h, _conn) = restored();
    h.http
        .push_ok(&url::<UpdateHiddenPin>(), 200, &api_error(112));
    let command = h.state.set_hidden_pin("1234").unwrap();
    h.send(command);
    h.run_until("the error", |s, _| s.last_error().is_some());
    assert_eq!(*h.state.hidden_pin(), HiddenPin::NotSet);
}

#[test]
fn a_report_is_posted_and_acknowledged() {
    let (mut h, _conn) = restored();
    h.http.push_ok(&url::<ReportAbuse>(), 200, &empty());
    let command = h
        .state
        .report_conversation(&u3(), ReportReason::Scam, "")
        .unwrap();
    h.send(command);
    h.run_until("sent", |s, _| s.report_status() == Some(&ReportState::Sent));
    let sent = h.requests_to(&url::<ReportAbuse>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["uidTo"], "u3");
    assert_eq!(p["type"], 2);
    assert_eq!(p["reason"], 3);

    h.state.clear_report();
    h.http.push_ok(&url::<ReportAbuse>(), 200, &api_error(112));
    let command = h
        .state
        .report_conversation(&g1(), ReportReason::Other, "spam")
        .unwrap();
    h.send(command);
    h.run_until("failed", |s, _| {
        matches!(s.report_status(), Some(ReportState::Failed(_)))
    });
    let sent = h.requests_to(&url::<ReportAbuse>(), 2);
    let p = params(&sent[1]);
    assert_eq!(
        (p["uidTo"].clone(), p["type"].clone(), p["reason"].clone()),
        (json!("g1"), json!(14), json!(0))
    );
    assert_eq!(p["content"], "spam");
}

// ---- contacts ---------------------------------------------------------------------------------

fn requests_reply(http: &ScriptedTransport) {
    // By route: the Load command also reads the blocked list, the friends and the invitations.
    http.route(&url::<ListRecommendations>(), |_| {
        Ok(reply(encrypted(&json!({"recommItems": [
            {"recommItemType": 1, "dataInfo": {"userId": "r1", "displayName": "Một",
                "recommType": 2, "isSeenFriendReq": false, "recommTime": 9}},
            {"recommItemType": 1, "dataInfo": {"userId": "r2", "displayName": "Hai",
                "recommType": 2, "isSeenFriendReq": true, "recommTime": 8}}]}))))
    });
    http.route(&url::<ListSentRequests>(), |_| {
        Ok(reply(encrypted(&json!({}))))
    });
    http.route(&url::<ListGroupInvites>(), |_| {
        Ok(reply(encrypted(
            &json!({"invitations": [], "hasMore": false, "total": 0}),
        )))
    });
}

#[test]
fn the_requests_badge_counts_what_the_server_says_is_unseen() {
    let (mut h, conn) = restored();
    requests_reply(&h.http);
    let command = h.state.request_contacts().unwrap();
    h.send(command);
    h.run_until("requests", |s, _| s.contacts().requests_loaded());
    h.run_until("unseen", |s, _| s.contacts().unseen_count() == 1);
    assert_eq!(h.state.contacts().received_count(), 2);
    assert!(h.state.contacts().is_unseen(&UserId::new("r1")));

    // Showing the page tells the server which requests were seen, and that the tab was read.
    h.http.route(&url::<ReadRequests>(), |_| Ok(reply(empty())));
    h.http
        .route(&url::<ReadContactTab>(), |_| Ok(reply(empty())));
    let command = h.state.mark_requests_seen().unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<ReadRequests>(), 1);
    assert_eq!(params(&sent[0])["uids_seen"], json!(["r1"]));
    let sent = h.requests_to(&url::<ReadContactTab>(), 1);
    assert!(params(&sent[0])["ts"].as_i64().unwrap() > 1_600_000_000_000);

    // Another device opened the tab: nothing is unseen here either.
    h.state
        .apply(ClientEvent::Contacts(ContactsEvent::UnseenRequests(vec![
            UserId::new("r1"),
        ])));
    control(&conn, "contact_tab", "clicked", &json!({"ts_clicked": 5}));
    h.run_until("seen elsewhere", |s, _| s.contacts().unseen_count() == 0);
}

#[test]
fn group_invitations_load_join_and_decline() {
    let (mut h, _conn) = restored();
    let expires = super::super::map::now().millis() + 3_600_000;
    h.http.push_ok(
        &url::<ListGroupInvites>(),
        200,
        &encrypted(&json!({"invitations": [
            {"groupInfo": {"groupId": "71", "name": "Hội bạn", "avt": "https://a/1", "creatorId": "9",
                "totalMember": 14},
             "inviterInfo": {"id": "7", "dName": "An"}, "grCreatorInfo": {"id": "9"},
             "expiredTs": expires},
            {"groupInfo": {"groupId": "72", "name": "Cũ", "totalMember": 2},
             "inviterInfo": {"id": "7", "dName": "An"}, "expiredTs": 5}],
            "hasMore": false, "total": 2})),
    );
    let command = h.state.request_invites().unwrap();
    h.send(command);
    h.run_until("invitations", |s, _| s.contacts().invites_loaded());
    // The lapsed one is not offered.
    let list = h.state.contacts().invites();
    assert_eq!(list.len(), 1);
    assert_eq!(
        (
            list[0].group.as_str(),
            list[0].name.as_str(),
            list[0].inviter.as_str(),
            list[0].members
        ),
        ("71", "Hội bạn", "An", 14)
    );

    h.http.push_ok(&url::<JoinFromInvites>(), 200, &empty());
    let command = h.state.accept_invite("71").unwrap();
    h.send(command);
    h.run_until("joined", |s, _| s.contacts().invites().is_empty());
    let sent = h.requests_to(&url::<JoinFromInvites>(), 1);
    assert_eq!(params(&sent[0])["grid"], "71");

    // A refused decline keeps the invitation and says why.
    h.state
        .apply(ClientEvent::Contacts(ContactsEvent::InvitesLoaded(vec![
            zalor_model::GroupInvitation {
                group: "73".into(),
                name: "Nữa".into(),
                avatar_url: None,
                inviter: String::new(),
                members: 1,
                expires: None,
            },
        ])));
    h.http
        .push_ok(&url::<DeleteGroupInvites>(), 200, &api_error(112));
    let command = h.state.decline_invite("73", false).unwrap();
    h.send(command);
    h.run_until("refused", |s, _| s.last_error().is_some());
    assert_eq!(h.state.contacts().invites().len(), 1);
    let sent = h.requests_to(&url::<DeleteGroupInvites>(), 1);
    assert_eq!(params(&sent[0])["block"], 0);
}

#[test]
fn unfriend_removes_the_friend() {
    let (mut h, _conn) = restored();
    h.http.push_ok(&url::<RemoveFriend>(), 200, &empty());
    h.http.route(&url::<GetFriends>(), |_| {
        Ok(reply(encrypted(
            &json!([{"userId": "u3", "displayName": "Ba"}]),
        )))
    });
    let command = h.state.unfriend(&UserId::new("u3")).unwrap();
    h.send(command);
    h.run_until("done", |s, _| !s.contacts().is_busy(&UserId::new("u3")));
    let sent = h.requests_to(&url::<RemoveFriend>(), 1);
    assert_eq!(params(&sent[0])["fid"], "u3");
}

// ---- deletes made on another device -----------------------------------------------------------

#[test]
fn a_delete_for_me_on_another_device_removes_the_message_here() {
    let (mut h, conn) = restored();
    conn.push(
        521,
        0,
        &json!({"lastActionId": "9", "groupMsgs": [{"msgId": "5000", "cliMsgId": "1",
            "uidFrom": "u2", "idTo": "g1", "msgType": "chat.delete", "ts": "1800000000100",
            "content": [{"uidTo": "g1", "uidFrom": "u2", "destId": "g1",
                "globalDelMsgId": "50", "clientDelMsgId": "1", "type": 1, "actionType": 0,
                "msgDelTime": "1800000000100"}], "cmd": 521, "st": 3, "at": 5}]}),
    );
    h.run_until("the delete", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::MessageDeleted { conv, msg }
                if *conv == g1() && *msg == MsgId::new("50"))
        })
    });
    // It is a notice for the stream, never a row of its own.
    assert!(
        h.state
            .messages(&g1())
            .is_none_or(|w| w.by_server_id(&MsgId::new("5000")).is_none())
    );
}

#[test]
fn a_one_to_one_delete_names_the_other_end() {
    let (mut h, conn) = restored();
    conn.push(
        521,
        0,
        &json!({"lastActionId": "9", "msgs": [{"msgId": "5001", "cliMsgId": "1",
            "uidFrom": "0", "idTo": "u3", "msgType": "chat.delete", "ts": "1800000000100",
            "content": [{"uidTo": "u3", "uidFrom": "0", "globalDelMsgId": "60",
                "clientDelMsgId": "2", "type": 3}]}]}),
    );
    h.run_until("the delete", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::MessageDeleted { conv, msg }
                if *conv == u3() && *msg == MsgId::new("60"))
        })
    });
}
