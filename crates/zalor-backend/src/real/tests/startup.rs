//! Sign-in, the chat list, sending and arriving messages.

use super::*;

/// The chat list as the PC client builds it: only conversations with a message (the group
/// `g2` without one gets no row), "My Documents", pins, the Other tab, hidden chats and
/// strangers folded into one line.
#[test]
fn chat_list_follows_the_pc_rules() {
    let device = device();
    let mut session = stored_session(&device);
    session.send2me_id = Some("cloud1".into());
    let mut h = Harness::start(Some(session), &device, |http| {
        me_reply(http);
        http.push_ok(
            &url::<ListHidden>(),
            200,
            &ok(&json!({"pin": "x", "threads": [{"thread_id": "u8", "is_group": 0}]})),
        );
        http.push_ok(
            &url::<GetGroupList>(),
            200,
            &ok(&json!({"version": "1", "gridVerMap": {"g1": "3", "g2": "1"}})),
        );
        http.push_ok(
            &url::<GetGroupInfo>(),
            200,
            &ok(&json!({"gridInfoMap": {
                "g1": {"groupId": "g1", "name": "Nhóm", "totalMember": 3},
                "g2": {"groupId": "g2", "name": "Im lặng", "totalMember": 9}}})),
        );
        http.push_ok(
            &url::<GetLastMsgs>(),
            200,
            &ok(&json!({
                "groupMsgs": [
                    {"msgId": "50", "uidFrom": "u2", "idTo": "g1", "dName": "Bình",
                     "msgType": "chat.photo", "content": {"href": "https://p"},
                     "ts": "1700000000050"},
                    {"msgId": "51", "uidFrom": "u2", "idTo": "g-left", "msgType": "webchat",
                     "content": "outdated", "ts": "1700000000090"}],
                "msgs": [
                    {"msgId": "60", "uidFrom": "u3", "idTo": UID, "msgType": "webchat",
                     "content": "hi", "ts": "1700000000060"},
                    {"msgId": "70", "uidFrom": "u9", "idTo": UID, "msgType": "webchat",
                     "content": "mua không", "ts": "1700000000070"},
                    {"msgId": "80", "uidFrom": "u8", "idTo": UID, "msgType": "webchat",
                     "content": "bí mật", "ts": "1700000000080"}],
            })),
        );
        http.push_ok(
            &url::<GetFriends>(),
            200,
            &ok(&json!([{"userId": "u3", "displayName": "Ba"},
                        {"userId": "u8", "displayName": "Tám"}])),
        );
        http.push_ok(
            &url::<ListPinned>(),
            200,
            &ok(&json!({"conversations": ["gg1", "m1"], "otherTabConvs": [], "version": 1})),
        );
        http.push_ok(
            &url::<ListArchived>(),
            200,
            &ok(&json!({"items": [{"id": "u3", "type": 0}], "version": 2})),
        );
        http.push_ok(
            &url::<GetUnreadMarks>(),
            200,
            &ok(&json!({"data": "{\"convsGroup\":[],\"convsUser\":[]}", "status": 0})),
        );
        http.push_ok(
            &url::<GetMiniProfiles>(),
            200,
            &ok(&json!({"u9": {"userId": "u9", "zaloName": "Chín", "type": 0}})),
        );
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 4);
    let focused: Vec<String> = h
        .state
        .chat_list(ChatTab::Focused)
        .iter()
        .map(|e| match e {
            ListEntry::Conversation(c) => c.id.as_str().to_owned(),
            ListEntry::Strangers { count, newest, .. } => {
                format!("strangers {count} {}", newest.name)
            }
            ListEntry::MediaBox { count, newest, .. } => {
                format!("media {count} {}", newest.name)
            }
        })
        .collect();
    assert_eq!(focused, ["g:g1", "strangers 1 Chín", "u:cloud1"]);
    let group = h.state.conversation(&g1()).unwrap();
    assert!(group.is_pinned());
    assert_eq!(group.last_message.as_ref().unwrap().text, "[Image]");
    let cloud = h.state.conversation(&ConvId::new("u:cloud1")).unwrap();
    assert_eq!(cloud.name, "My Documents");
    assert_eq!(cloud.last_message, None);
    let other = h.state.chat_list(ChatTab::Other);
    assert!(matches!(other.as_slice(), [ListEntry::Conversation(c)] if c.id == u3()));
    assert!(h.state.conversation(&ConvId::new("g:g2")).is_none());
    assert!(
        h.state.conversation(&ConvId::new("u:u8")).is_none(),
        "hidden"
    );
}

#[test]
fn qr_login_reaches_the_chat_list() {
    let device = device();
    let mut h = Harness::start(None, &device, |http| {
        http.push_ok(
            &format!("{AUTH}/api/login/getServerInfo"),
            200,
            &ok(&json!({"zpw_service_map_v3": service_map()})),
        );
        http.push_ok(
            &format!("{AUTH}/api/login/reqqr"),
            200,
            &ok(&json!({"chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM,
                "base64_qr": "iVBORw0KGgo=", "qr_timeout": 120, "qr_retry": 3,
                "token_id": "zaloqr:v2_X"})),
        );
        http.push_ok(
            SCAN,
            200,
            &ok(&json!({"display_name": "Lan", "avatar": ""})),
        );
        http.push_with_cookies(
            CFIRM,
            200,
            &ok(&json!({"uid": UID, "zpw_sek": "SEK", "zpw_kt": "KT"})),
            &[],
        );
        http.push_ok(
            &format!("{AUTH}/api/login/getLoginInfo"),
            200,
            &ok(
                &json!({"uid": UID, "zpw_enk": ENK, "zpw_service_map_v3": service_map(),
                "zpw_ws": [WS], "settings": {"features": {"socket": {"ping_interval": 60000}, "task_setting": {"enable_feature": 1}}}}),
            ),
        );
        me_reply(http);
        chat_list_replies(http);
    });

    h.run_until("the QR code", |s, _| {
        matches!(s.session(), ModelSession::QrLogin(_))
    });
    match h.state.session() {
        ModelSession::QrLogin(q) => {
            assert_eq!(q.image, Some(QrImage::Png(b"\x89PNG\r\n\x1a\n".to_vec())));
        }
        other => panic!("{other:?}"),
    }
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert!(h.seen.iter().any(
        |e| matches!(e, ClientEvent::QrScanned { display_name, .. } if display_name == "Lan")
    ));
    let account = h.state.account().expect("signed in");
    assert_eq!(account.user_id, UserId::new(UID));
    assert_eq!(account.display_name, "Tôi");

    // The session was saved before signing in, with the confirm's zpw_sek.
    let saved = h.store.lock().unwrap().clone().expect("session saved");
    assert_eq!(saved.uid, UID);
    assert_eq!(saved.imei, device.imei);
    assert!(
        saved
            .cookies
            .iter()
            .any(|c| c.name == "zpw_sek" && c.value == "SEK")
    );
    assert_eq!(saved.socket_settings, Some(json!({"ping_interval": 60000})));

    let group = h.state.conversation(&g1()).unwrap();
    assert_eq!(group.name, "Nhóm");
    assert_eq!(group.unread, 2);
    assert_eq!(group.kind, ConversationKind::Group { member_count: 3 });
    assert_eq!(group.last_message.as_ref().unwrap().text, "chào cả nhà");
    assert_eq!(h.state.display_name(&UserId::new("u2")), "Bình");
    let direct = h.state.conversation(&u3()).unwrap();
    assert_eq!(direct.name, "Ba");
    assert_eq!(
        direct.kind,
        ConversationKind::Direct {
            peer: UserId::new("u3")
        }
    );

    // Realtime comes up with the new session's cookie and the device's user agent.
    let conn = h.accept();
    assert_eq!(conn.header("user-agent"), Some(device.user_agent.as_str()));
    assert!(conn.header("cookie").unwrap().contains("zpw_sek=SEK"));
    assert!(
        conn.request()
            .url
            .starts_with(&format!("{WS}/?zpw_ver=698&zpw_type=25&t="))
    );
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    assert_eq!(h.http.remaining(), 0);
}

#[test]
fn stored_session_signs_in_without_qr_and_loads_history() {
    let (mut h, _conn) = restored();
    assert!(h.http.requests_to(AUTH).is_empty(), "no login calls");
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::QrReady { .. }))
    );
    assert_eq!(h.state.account().unwrap().display_name, "Tôi");
    assert_eq!(h.state.account().unwrap().phone.as_deref(), Some("84900"));

    // Group history over getrecentv2 (a JSON document in a string, session-encrypted).
    let page = json!({"hasMore": 1, "groupMsgs": [
        {"msgId": "49", "cliMsgId": "7", "uidFrom": UID, "idTo": "g1", "msgType": "webchat",
         "content": "mine", "ts": "1700000000049"},
        {"msgId": "48", "cliMsgId": "6", "uidFrom": "u2", "idTo": "g1", "dName": "Bình",
         "msgType": "webchat", "content": "older", "ts": "1700000000048"},
    ]});
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &encrypted(&json!(page.to_string())),
    );
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("group history", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 2)
    });
    let window = h.state.messages(&g1()).unwrap();
    assert!(window.has_older());
    let texts: Vec<_> = window
        .iter()
        .map(|m| (m.body.preview_text(), m.outgoing))
        .collect();
    assert_eq!(
        texts,
        [("older".to_owned(), false), ("mine".to_owned(), true)]
    );
    let sent = h.requests_to(&url::<GetGroupRecent>(), 1);
    assert_eq!(params(&sent[0])["groupId"], "g1");

    // 1-1 history is a placeholder, not an error.
    for command in h.state.open_conversation(&u3()) {
        h.send(command);
    }
    h.run_until("the 1-1 placeholder", |s, _| {
        s.messages(&u3()).is_some_and(|w| w.notice().is_some())
    });
    assert_eq!(
        h.state.messages(&u3()).unwrap().notice(),
        Some(ONE_TO_ONE_HISTORY)
    );
    assert!(h.state.last_error().is_none());
}

#[test]
fn group_send_is_reconciled_by_the_echo_and_the_ack() {
    let (mut h, conn) = restored();
    // The optimistic row first; the command is dispatched after the echo arrived, so the echo
    // (not the ack) is what reconciles it.
    let command = h
        .state
        .send_text(&g1(), "xin chào", Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    conn.push(
        521,
        0,
        &json!({"lastActionId": "9", "groupMsgs": [{"msgId": "900",
            "cliMsgId": local_id.0.to_string(), "uidFrom": "0", "idTo": "g1",
            "msgType": "webchat", "content": "xin chào", "ts": "1800000000100",
            "cmd": 521, "st": 3, "at": 5}]}),
    );
    h.run_until("the echo", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| m.server_id == Some(MsgId::new("900")))
    });
    assert_eq!(h.status(&g1(), "900"), Some(DeliveryStatus::Sent));
    assert_eq!(
        h.state.messages(&g1()).unwrap().len(),
        1,
        "no duplicate row"
    );

    h.http
        .push_ok(&url::<SendGroupText>(), 200, &ok(&json!({"msgId": "900"})));
    h.send(command);
    h.run_until("the ack", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::SendAcked { server_id, .. } if server_id.as_str() == "900"))
    });
    assert_eq!(h.state.messages(&g1()).unwrap().len(), 1);
    let sent = h.requests_to(&url::<SendGroupText>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["clientId"], json!(local_id.0));
    assert_eq!(p["grid"], "g1");
    assert_eq!(p["message"], "xin chào");

    // The echo is acknowledged with deliveredv2, as the web does.
    let receipts = h.requests_to(&url::<GroupDelivered>(), 1);
    let infos: Value =
        serde_json::from_str(params(&receipts[0])["msgInfos"].as_str().unwrap()).unwrap();
    assert_eq!(infos["grid"], "g1");
    assert_eq!(infos["data"][0]["gmi"], "900");
    assert_eq!(infos["data"][0]["cmi"], local_id.0.to_string());

    // Receipts from the other members.
    conn.push(
        522,
        0,
        &json!({"delivereds": [{"msgId": "900", "seen": 0, "deliveredUids": ["u2"],
            "seenUids": [], "groupId": "g1", "mSTs": 1}]}),
    );
    h.run_until("delivered", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("900")))
            .is_some_and(|m| m.status == DeliveryStatus::Delivered)
    });
    conn.push(
        522,
        0,
        &json!({"delivereds": [{"msgId": "900", "seen": 1, "deliveredUids": [],
            "seenUids": ["u2"], "groupId": "g1", "mSTs": 2}]}),
    );
    h.run_until("seen", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("900")))
            .is_some_and(|m| m.status == DeliveryStatus::Seen)
    });
}

#[test]
fn incoming_realtime_messages_become_model_events() {
    let (mut h, conn) = restored();
    h.http.route(&url::<GetMiniProfiles>(), |req| {
        assert!(params(req)["friend_ids"].to_string().contains("u6"));
        Ok(reply(ok(
            &json!({"u6": {"userId": "u6", "zaloName": "Sáu"}}),
        )))
    });
    let unread_before = h.state.conversation(&g1()).unwrap().unread;
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": "70", "cliMsgId": "1", "uidFrom": "u5", "idTo": "g1", "dName": "Năm",
             "msgType": "webchat", "content": "hello", "ts": "1800000000070"},
            {"msgId": "71", "cliMsgId": "2", "uidFrom": "u6", "idTo": "g1",
             "msgType": "chat.sticker", "content": {"title": ""}, "ts": "1800000000071"},
        ]}),
    );
    // 1-1 (unverified shape) is passed through too.
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "80", "cliMsgId": "3", "uidFrom": "u3", "idTo": "0",
            "msgType": "webchat", "content": "tin riêng", "ts": "1800000000080"}]}),
    );
    h.run_until("three messages", |_, seen| {
        seen.iter()
            .filter(|e| matches!(e, ClientEvent::MessageReceived { .. }))
            .count()
            == 3
    });
    assert_eq!(
        h.state.conversation(&g1()).unwrap().unread,
        unread_before + 2
    );
    assert_eq!(h.state.display_name(&UserId::new("u5")), "Năm");
    let preview = h
        .state
        .conversation(&g1())
        .unwrap()
        .last_message
        .clone()
        .unwrap();
    assert_eq!(preview.text, "[Sticker]", "a label, not the raw msgType");
    assert_eq!(preview.sender, UserId::new("u6"));
    let direct = h.state.conversation(&u3()).unwrap();
    assert_eq!(direct.last_message.as_ref().unwrap().text, "tin riêng");
    assert_eq!(direct.unread, 1);
    // The sender without a dName is looked up with getminiprofiles.
    h.run_until("the looked-up name", |s, _| {
        s.display_name(&UserId::new("u6")) == "Sáu"
    });
    // Both group messages get one batched delivery receipt.
    let receipts = h.requests_to(&url::<GroupDelivered>(), 1);
    let infos: Value =
        serde_json::from_str(params(&receipts[0])["msgInfos"].as_str().unwrap()).unwrap();
    assert_eq!(infos["data"].as_array().unwrap().len(), 2);

    // Read on another device.
    conn.push(
        504,
        0,
        &json!({"clearUnreads": [{"idTo": "g1", "lastMsgId": "71", "lastCliMsgId": "2",
            "isGroup": 1, "type": 0, "sct": 0, "ts": "1800000000090"}]}),
    );
    h.run_until("unread cleared", |s, _| {
        s.conversation(&g1()).is_some_and(|c| c.unread == 0)
    });
    assert_eq!(h.state.conversation(&u3()).unwrap().unread, 1);

    // Opening the group marks it read: deliveredv2 with seen 1 for the newest message, and
    // subtab/seen.
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &encrypted(&json!(json!({"hasMore": 0, "groupMsgs": []}).to_string())),
    );
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("history", |s, _| {
        s.messages(&g1()).is_some_and(|w| !w.is_loading_older())
    });
    h.send(Command::MarkRead {
        conv: g1(),
        up_to: MsgId::new("71"),
    });
    let seen = h.requests_to(&url::<SubtabSeen>(), 1);
    assert!(
        params(&seen[0])["msgInfos"]
            .as_str()
            .unwrap()
            .contains("\"71\"")
    );
    let receipts = h.requests_to(&url::<GroupDelivered>(), 2);
    let infos: Value =
        serde_json::from_str(params(&receipts[1])["msgInfos"].as_str().unwrap()).unwrap();
    assert_eq!(infos["seen"], 1);
    assert_eq!(infos["data"][0]["gmi"], "71");
}

#[test]
fn session_taken_over_is_a_terminal_error() {
    let (mut h, conn) = restored();
    conn.take_over();
    h.run_until("terminated", |s, _| s.terminated().is_some());
    assert_eq!(h.state.terminated(), Some(TAKEN_OVER));
    assert_eq!(
        h.state.last_error().and_then(|t| t.lines().next()),
        Some(TAKEN_OVER)
    );
    assert_eq!(h.state.connection(), ConnectionState::Offline);
    assert!(h.state.account().is_some(), "still signed in");
    assert!(!h.state.session_expired(), "a takeover is not an expiry");
    // No reconnect after a takeover.
    let mut server = std::mem::replace(&mut h.server, fake_connector().1);
    let again = h.rt.block_on(async {
        tokio::time::timeout(Duration::from_millis(300), server.accept()).await
    });
    assert!(again.is_err(), "the client reconnected after cmd 3000");
}

/// Source: PC `sendDelivered` (`compact-app-pc`): the receipts of a burst go fifty to a
/// request (`splice(0, 50)`), one after another.
#[test]
fn receipts_of_a_burst_go_fifty_to_a_request() {
    let (h, conn) = restored();
    let burst: Vec<Value> = (0..120)
        .map(|i| {
            json!({"msgId": (900 + i).to_string(), "cliMsgId": (5000 + i).to_string(),
                "uidFrom": "u2", "idTo": "g1", "msgType": "webchat", "content": "m",
                "ts": (1_800_000_000_000_i64 + i).to_string(), "cmd": 521, "st": 3, "at": 5})
        })
        .collect();
    conn.push(521, 0, &json!({"lastActionId": "9", "groupMsgs": burst}));
    let size = |r: &HttpRequest| {
        let infos = params(r)["msgInfos"].as_str().unwrap().to_owned();
        serde_json::from_str::<Value>(&infos).unwrap()["data"]
            .as_array()
            .unwrap()
            .len()
    };
    // How many are in hand when a request is made depends on the machine: a slow one takes
    // the burst in more than one go.
    let mut n = 3;
    let sizes = loop {
        let sizes: Vec<usize> = h
            .requests_to(&url::<GroupDelivered>(), n)
            .iter()
            .map(size)
            .collect();
        if sizes.iter().sum::<usize>() >= 120 {
            break sizes;
        }
        n = sizes.len() + 1;
    };
    assert_eq!(sizes.iter().sum::<usize>(), 120, "{sizes:?}");
    assert!(sizes.iter().all(|&n| n <= 50), "{sizes:?}");
}
