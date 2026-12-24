use serde_json::json;
use std::time::Duration;

use super::*;

fn one(cmd: u16, v: Value) -> RealtimeEvent {
    let mut e = classify(cmd, 0, v);
    assert_eq!(e.len(), 1, "{e:?}");
    e.pop().unwrap()
}

#[test]
fn auth_info() {
    let a = AuthInfo::parse(&json!({
        "qCmds": [{"cmd": 515, "subCmd": 0, "queueName": "q"}, {"cmd": "510", "subCmd": 1}],
        "ctrl_qCmds": [{"cmd": 603, "subCmd": 1, "queueName": "c"}],
        "bk_cmds": {"510_1": "x", "611_1": "y", "bad": "z"},
    }));
    assert_eq!(
        a.queues,
        [
            QueueId::new(515, 0),
            QueueId::new(510, 1),
            QueueId::new(603, 1),
            QueueId::new(611, 1)
        ]
    );
    assert_eq!(a.ping_interval, None);
    let a = AuthInfo::parse(&json!({"ping_interval": 180_000}));
    assert_eq!(a.ping_interval, Some(Duration::from_mins(3)));
}

#[test]
fn user_message_and_undo() {
    let ev = classify(
        501,
        0,
        json!({"msgs": [
            {"msgId": "100", "cliMsgId": 7, "msgType": "webchat", "uidFrom": "123",
             "idTo": "0", "dName": "A", "ts": "1700000000000", "content": "hi"},
            {"msgId": 101_u64, "uidFrom": "0", "idTo": "123", "ts": 1,
             "content": {"globalMsgId": 18_446_744_073_709_551_615_u64, "cliMsgId": 5, "deleteMsg": 1}}
        ]}),
    );
    let [RealtimeEvent::Message(m), RealtimeEvent::Undo(u)] = ev.as_slice() else {
        panic!("{ev:?}")
    };
    assert_eq!(m.thread_id, "123");
    assert_eq!(m.cli_msg_id, "7");
    assert_eq!(m.text(), Some("hi"));
    assert_eq!(m.ts, Some(1_700_000_000_000));
    assert!(!m.is_self);
    assert!(u.is_self);
    assert_eq!(u.thread_id, "123");
    assert_eq!(u.msg_id, "101");
    assert_eq!(u.target_msg_id.as_deref(), Some("18446744073709551615"));
}

#[test]
fn group_message_captured_fields() {
    let ev = classify(
        521,
        0,
        json!({"lastActionId": "9", "more": 0, "msgs": [], "pageMsgs": [],
            "queueStatus": {"511_1": {"ids": ["8"], "lastId": "9"}, "511_0": {"ids": [], "lastId": "4"}},
            "groupMsgs": [{"msgId": "1", "cliMsgId": "2", "realMsgId": "3", "actionId": "9",
                "msgType": "webchat", "uidFrom": "u", "idTo": "g1", "userId": "u", "dName": "D",
                "ts": "1700000000000", "status": 1, "content": "x", "notify": "1", "ttl": 0,
                "propertyExt": {"color": 0, "ext": "{\"shouldParseLinkOrContact\":0}"},
                "paramsExt": {"countUnread": 3, "containType": 0, "platformType": 1}}]}),
    );
    let [RealtimeEvent::Batch(b), RealtimeEvent::Message(m)] = ev.as_slice() else {
        panic!("{ev:?}")
    };
    assert_eq!(b.last_action_id.as_deref(), Some("9"));
    assert_eq!(b.queue_status["511_0"].last_id.as_deref(), Some("4"));
    assert!(!b.more);
    assert_eq!((m.thread, m.thread_id.as_str()), (ThreadKind::Group, "g1"));
    assert_eq!(m.real_msg_id.as_deref(), Some("3"));
    assert_eq!(m.action_id.as_deref(), Some("9"));
    assert_eq!(m.ts, Some(1_700_000_000_000));
    assert_eq!(m.ttl, Some(0));
    assert_eq!(m.params_ext.unwrap().count_unread, Some(3));
    assert_eq!(
        m.property_ext.as_ref().unwrap()["ext"]["shouldParseLinkOrContact"],
        0
    );
    assert_eq!(
        queue_cursors(&b.raw),
        [
            (QueueId::new(511, 0), "4".to_owned()),
            (QueueId::new(511, 1), "9".to_owned())
        ]
    );
}

#[test]
fn unexpected_shape_is_unknown() {
    let v = json!({"something": 1});
    assert_eq!(
        one(501, v.clone()),
        RealtimeEvent::Unknown {
            cmd: 501,
            sub_cmd: 0,
            json: v
        }
    );
}

#[test]
fn receipts_and_clear_unread() {
    let ev = classify(
        522,
        0,
        json!({"more": 0, "delivereds": [{"msgId": "1", "seen": 1, "groupId": "g",
                "deliveredUids": ["a", 2], "seenUids": [], "realMsgId": "5", "mSTs": 7}],
               "groupSeens": [{"msgId": "1", "groupId": "g", "seenUids": ["a"]}]}),
    );
    let [
        RealtimeEvent::Batch(_),
        RealtimeEvent::Delivered(d),
        RealtimeEvent::Seen(s),
    ] = ev.as_slice()
    else {
        panic!("{ev:?}")
    };
    assert_eq!(d.delivered_uids, ["a", "2"]);
    assert_eq!(d.thread_id.as_deref(), Some("g"));
    assert!(d.seen);
    assert_eq!(d.m_sts, Some(7));
    assert_eq!(s.seen_uids, ["a"]);

    let RealtimeEvent::ClearUnread(c) = one(
        504,
        json!({"clearUnreads": [{"idTo": "g", "lastMsgId": "5", "lastCliMsgId": "6",
            "isGroup": 1, "type": 0, "sct": 1, "ts": "9"}]}),
    ) else {
        panic!()
    };
    assert_eq!(
        (c.thread, c.thread_id.as_deref()),
        (ThreadKind::Group, Some("g"))
    );
    assert_eq!(c.ts, Some(9));
}

#[test]
fn receipts_user_empty_lists() {
    assert!(classify(502, 0, json!({"delivereds": [], "seens": []})).is_empty());
    let RealtimeEvent::Seen(s) = one(
        502,
        json!({"seens": [{"idTo": "u", "msgId": "5", "realMsgId": "6"}]}),
    ) else {
        panic!()
    };
    assert_eq!(s.thread_id.as_deref(), Some("u"));
    assert_eq!(s.real_msg_id.as_deref(), Some("6"));
}

#[test]
fn controls_route_on_act_type() {
    let batch = json!({"syncId": "s", "idx": 2, "isLast": 1, "err": 0, "msgUrl": "https://f",
        "batchType": 1, "fromDevice": 1, "ik": "k", "reqId": "r", "ts": 5,
        "scopes": [{"partition": "group/1", "from": 1, "to": 9}]})
    .to_string();
    let ev = classify(
        601,
        0,
        json!({"controls": [
            {"actionId": "1", "controlId": "2", "content": {"act_type": "transfer_sync2",
                "act": "upload_batch", "data": batch, "ts": 3}},
            {"content": {"act_type": "transfer_sync2", "act": "transfer_status",
                "data": "{\"syncId\":\"s\",\"fromDevice\":1,\"status\":4}"}},
            {"content": {"act_type": "transfer_sync2", "act": "transfer_error",
                "data": {"syncId": "s", "idx": 3, "errorCode": 701}}},
            {"content": {"act_type": "transfer_msg", "act": "transfer_after_login",
                "data": "{\"temp_key\":\"t\",\"imei\":null,\"pc\":1}"}},
            {"content": {"act_type": "user_devices", "act": "update_user_devices", "data": {"devices": {}}}},
            {"content": {"act_type": "group", "act": "join", "data": "{\"groupId\":\"g\"}"}}
        ]}),
    );
    let kinds: Vec<&ControlKind> = ev
        .iter()
        .map(|e| match e {
            RealtimeEvent::Control(c) => &c.kind,
            other => panic!("{other:?}"),
        })
        .collect();
    let ControlKind::TransferSync2(Sync2Control::UploadBatch(u)) = kinds[0] else {
        panic!("{kinds:?}")
    };
    assert!(u.is_last);
    assert_eq!(u.idx, Some(2));
    assert_eq!(u.scopes[0].partition, "group/1");
    assert_eq!(u.msg_url.as_deref(), Some("https://f"));
    assert!(matches!(
        kinds[1],
        ControlKind::TransferSync2(Sync2Control::Status(TransferStatus {
            status: Some(4),
            ..
        }))
    ));
    assert!(matches!(
        kinds[2],
        ControlKind::TransferSync2(Sync2Control::Error(UploadBatch { err: 701, .. }))
    ));
    assert!(
        matches!(kinds[3], ControlKind::TransferMsg(t) if t.temp_key == "t" && t.imei.is_none() && t.pc == Some(1))
    );
    assert!(matches!(kinds[4], ControlKind::UserDevices(_)));
    assert_eq!(kinds[5], &ControlKind::Other);
    let RealtimeEvent::Control(c) = &ev[0] else {
        panic!()
    };
    assert_eq!(
        (c.action_id.as_deref(), c.control_id.as_deref(), c.ts),
        (Some("1"), Some("2"), Some(3))
    );
    let RealtimeEvent::Control(c) = &ev[5] else {
        panic!()
    };
    assert_eq!(c.data, json!({"groupId": "g"}));
}

#[test]
fn typing_and_other_action() {
    let ev = classify(
        602,
        0,
        json!({"actions": [
            {"act_type": "typing", "act": "gtyping", "data": "\"uid\":\"1\",\"gid\":\"g\",\"ts\":\"5\",\"isPC\":1"},
            {"act_type": "typing", "act": "typing", "data": {"uid": "2", "ts": 6, "isPC": 0}},
            {"act_type": "other", "act": "x", "data": "1"}
        ]}),
    );
    let [
        RealtimeEvent::Typing(g),
        RealtimeEvent::Typing(u),
        RealtimeEvent::Action(a),
    ] = ev.as_slice()
    else {
        panic!("{ev:?}")
    };
    assert_eq!(
        (g.thread, g.thread_id.as_str(), g.is_pc),
        (ThreadKind::Group, "g", true)
    );
    assert_eq!((u.thread_id.as_str(), u.ts, u.is_pc), ("2", Some(6), false));
    assert_eq!(a.act_type, "other");
}

#[test]
fn file_sending_and_online_status_actions() {
    let fdata =
        |act: i64, ftype: i64| json!({"act": act, "fType": ftype, "clientId": "c1"}).to_string();
    let ev = classify(
        602,
        0,
        json!({"actions": [
            {"act_type": "fsending", "act": "gsending",
             "data": format!("\"uid\":\"1\",\"gid\":\"g\",\"ts\":\"5\",\"fdata\":{}",
                             serde_json::to_string(&fdata(1, 2)).unwrap())},
            {"act_type": "fsending", "act": "sending",
             "data": {"uid": "2", "ts": 6, "fdata": fdata(2, 1)}},
            {"act_type": "fsending", "act": "sending",
             "data": {"uid": "2", "ts": 6, "fdata": fdata(3, 1)}},
            {"act_type": "profile", "act": "online_status",
             "data": "{\"uid\":\"3\",\"lastOnline\":1700000000000}"},
            {"act_type": "profile", "act": "online_status", "data": "{\"uid\":\"4\"}"}
        ]}),
    );
    let [
        RealtimeEvent::Typing(g),
        RealtimeEvent::Typing(u),
        RealtimeEvent::Typing(o),
        RealtimeEvent::OnlineStatus(s),
        RealtimeEvent::Action(bad),
    ] = ev.as_slice()
    else {
        panic!("{ev:?}")
    };
    assert_eq!(g.thread, ThreadKind::Group);
    assert_eq!(
        g.activity,
        TypingActivity::SendingFile {
            folder: true,
            client_id: Some("c1".into())
        }
    );
    assert_eq!(
        u.activity,
        TypingActivity::FileCancelled {
            client_id: Some("c1".into())
        }
    );
    assert_eq!(o.activity, TypingActivity::Other);
    assert_eq!((s.uid.as_str(), s.last_online), ("3", 1_700_000_000_000));
    // No `lastOnline`: the bundle ignores it too.
    assert_eq!(bad.act, "online_status");
}

#[test]
fn online_status_control_and_1_1_delivered_thread_id() {
    let ev = classify(
        601,
        0,
        json!({"controls": [{"content": {"act_type": "profile", "act": "online_status",
                             "data": {"uid": "9", "lastOnline": 5}}}]}),
    );
    assert!(matches!(&ev[..], [RealtimeEvent::OnlineStatus(s)] if s.uid == "9"));
    let ev = classify(
        502,
        0,
        json!({"delivereds": [{"msgId": "1", "seen": 1, "threadId": "77",
                               "deliveredUids": ["88"], "seenUids": ["77"]}]}),
    );
    assert!(
        matches!(&ev[..], [RealtimeEvent::Delivered(d)] if d.thread_id.as_deref() == Some("77") && d.seen)
    );
}

#[test]
fn reactions() {
    let content = json!({"rMsg": [{"gMsgID": "10", "cMsgID": "11", "msgType": 1}],
                         "rIcon": "/-heart", "rType": 5, "source": 6})
    .to_string();
    let ev = classify(
        612,
        0,
        json!({"reacts": [], "reactGroups": [
            {"msgId": "1", "uidFrom": "0", "idTo": "g", "content": content, "ts": "3"}
        ]}),
    );
    let [RealtimeEvent::Reaction(r)] = ev.as_slice() else {
        panic!("{ev:?}")
    };
    assert_eq!(r.thread, ThreadKind::Group);
    assert!(r.is_self);
    assert_eq!(r.icon, "/-heart");
    assert_eq!(r.r_type, Some(5));
    assert_eq!(r.targets[0].global_msg_id.as_deref(), Some("10"));
    assert!(r.raw["content"].is_object());
}

#[test]
fn interactive_files_and_cloud() {
    let RealtimeEvent::InteractiveFile(f) = one(
        537,
        json!({"hasMore": 1, "reqId": "r", "actions": [{"id": 1, "threadId": "t",
            "destType": 1, "clientmsgId": 5, "platform": 2, "deviceId": "d",
            "fromUid": "u", "createdActionTime": 9}]}),
    ) else {
        panic!()
    };
    assert!(f.has_more);
    assert_eq!(f.client_msg_id.as_deref(), Some("5"));
    let RealtimeEvent::CloudNeedVerify(c) = one(
        621,
        json!({"error_code": 0, "error_message": "",
            "data": "{\"mycloudMedia\":{\"pageSize\":1}}"}),
    ) else {
        panic!()
    };
    assert_eq!(c.data["mycloudMedia"]["pageSize"], 1);
}

#[test]
fn decode_frame_errors() {
    let f = Frame::new(
        501,
        0,
        b"{\"error_code\":-1,\"error_message\":\"no\"}".to_vec(),
    );
    assert!(matches!(
        decode_events(&f, None).as_slice(),
        [RealtimeEvent::FrameError { cmd: Some(501), .. }]
    ));
    let f = Frame::new(501, 0, br#"{"encrypt":2,"data":"AAAA"}"#.to_vec());
    assert!(matches!(
        decode_events(&f, None).as_slice(),
        [RealtimeEvent::FrameError { .. }]
    ));
    // Inner envelope error.
    let inner = json!({"error_code": 5, "error_message": "x", "data": {}}).to_string();
    let f = Frame::json(
        501,
        0,
        &json!({"error_code": 0, "encrypt": 0, "data": inner}),
    )
    .unwrap();
    assert!(matches!(
        decode_events(&f, None).as_slice(),
        [RealtimeEvent::FrameError { error, .. }] if error.contains('5')
    ));
}

#[test]
fn plain_string_data_is_parsed() {
    let inner = json!({"error_code": 0, "error_message": "",
        "data": {"msgs": [{"msgId": "1", "uidFrom": "2", "idTo": "0", "content": "a"}]}});
    let f = Frame::json(
        501,
        0,
        &json!({"error_code": 0, "encrypt": 0, "data": inner.to_string()}),
    )
    .unwrap();
    assert!(matches!(
        decode_events(&f, None).as_slice(),
        [RealtimeEvent::Message(_)]
    ));
}
