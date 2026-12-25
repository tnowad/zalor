//! What end-to-end encrypted chats tell about trust (docs/re/e2ee.md §13): messages that came
//! in the clear are marked, nothing goes out in the clear without the user knowing, and a
//! changed security key is told once.

use rand_core::OsRng;
use zalo_client::api::GetGroupInfo;
use zalo_client::api::e2ee::{GetE2eeGroups, SendE2eeText};
use zalo_client::api::unverified::SendText;
use zalo_e2ee::{Address, E2eeStore, LocalIdentity};
use zalor_model::LocalId;
use zalor_model::e2ee::SecurityNotice;

use super::e2ee::*;
use super::*;
use crate::real::e2ee::trust::{NOT_LISTED_YET, OFF_UNCONFIRMED};

const AT: Timestamp = Timestamp(1_800_000_000_000);
/// Before the chat was known to be encrypted.
const LONG_AGO: &str = "1600000000000";

/// A registered store with a session to `phone`, ready.
fn paired() -> (Harness, ServerConn, E2eeStore, E2eeStore) {
    let (phone, mut mine) = devices();
    pair(&mut mine, &phone);
    let (h, conn) = ready(&mine, &phone);
    // The last request of the connection: it must not come in the middle of a test.
    h.requests_to(&url::<GetE2eeGroups>(), 1);
    (h, conn, mine, phone)
}

fn pair(mine: &mut E2eeStore, phone: &E2eeStore) {
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    mine.peers
        .entry(PEER.into())
        .or_default()
        .devices
        .insert(0, reg(phone));
}

fn new_device(id: u32) -> E2eeStore {
    E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, id, 0))
}

fn text_item(id: &str, cmd: u16, ts: &str, content: &str) -> Value {
    json!({"msgId": id, "cliMsgId": id, "uidFrom": PEER, "idTo": UID, "msgType": "webchat",
        "content": content, "ts": ts, "cmd": cmd})
}

fn marked(h: &Harness, conv: &ConvId, id: &str) -> bool {
    let m = h.state.messages(conv).unwrap();
    let m = m.by_server_id(&MsgId::new(id)).unwrap();
    h.state.not_encrypted(m.server_id.as_ref(), &m.body)
}

fn wait_for(h: &mut Harness, conv: &ConvId, id: &str) {
    h.run_until("the message", |s, _| {
        s.messages(conv)
            .is_some_and(|w| w.by_server_id(&MsgId::new(id)).is_some())
    });
}

/// Sends `text` to `conv`; returns its local id.
fn say(h: &mut Harness, conv: &ConvId, text: &str) -> LocalId {
    let command = h.state.send_text(conv, text, AT).unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.send(command);
    local_id
}

fn failure(h: &mut Harness, local_id: LocalId) -> String {
    h.run_until("the refusal", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::SendFailed { local_id: l, .. } if *l == local_id))
    });
    h.seen
        .iter()
        .find_map(|e| match e {
            ClientEvent::SendFailed {
                local_id: l,
                reason,
                ..
            } if *l == local_id => Some(reason.clone()),
            _ => None,
        })
        .unwrap()
}

fn acked(h: &mut Harness, id: &str) {
    h.run_until("the ack", |_, seen| {
        seen.iter().any(
            |e| matches!(e, ClientEvent::SendAcked { server_id, .. } if server_id.as_str() == id),
        )
    });
}

fn no_clear_text(h: &Harness) {
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
    assert!(h.http.requests_to(&url::<SendGroupText>()).is_empty());
}

fn notice(h: &Harness, conv: &ConvId) -> SecurityNotice {
    h.state.security_notice(conv).cloned().unwrap_or_default()
}

fn bundles(uid: &str, stores: &[&E2eeStore]) -> Value {
    let items: Vec<Value> = stores.iter().map(|s| bundle_item(s)).collect();
    json!({"err": 0, "keys": [{"uid": uid, "err": 0, "keys": items}]})
}

/// The server says the peer's phone changed its keys, so the next send asks for them again.
fn keys_changed(h: &Harness, conn: &mut ServerConn, uid: &str, id: &str) {
    conn.push(
        548,
        0,
        &session_push(548, id, uid, 0, &json!({"deleteType": 0})),
    );
    answer(h, conn, 545, &json!({}));
}

fn send_to_phone(h: &mut Harness, conn: &mut ServerConn, devices: &[&E2eeStore], id: &str) {
    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": id})));
    say(h, &u3(), "hi");
    answer(h, conn, 541, &bundles(PEER, devices));
    answer(h, conn, 543, &json!({"err": 0}));
    acked(h, id);
}

// ---- incoming ----------------------------------------------------------------------------

#[test]
fn plain_messages_in_an_encrypted_chat_are_marked_and_others_are_not() {
    let (mut phone, mine) = devices();
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    let to_pc = Address::new(UID, 2);
    phone.build_session(&mut OsRng, &to_pc, &bundle, 1).unwrap();
    let (mut h, conn) = ready(&mine, &phone);
    let sealed = phone.encrypt(&to_pc, b"same text").unwrap().envelope;
    conn.push(
        551,
        0,
        &json!({"msgs": [{"msgId": "61", "cliMsgId": "61", "uidFrom": PEER, "idTo": UID,
            "msgType": "webchat", "content": sealed, "ts": "1800000000100", "cmd": 551,
            "paramsExt": {"platformType": 0}},
            // Arrived the encrypted way with nothing encrypted in it.
            {"msgId": "62", "cliMsgId": "62", "uidFrom": PEER, "idTo": UID,
            "msgType": "chat.photo", "ts": "1800000000110", "cmd": 551,
            "paramsExt": {"platformType": 0},
            "content": {"href": "https://photo.test/clear.jpg", "thumb": "", "title": "",
                "params": "", "description": ""}}]}),
    );
    conn.push(
        501,
        0,
        &json!({"msgs": [
            // Pushed now, whatever time it claims.
            text_item("63", 501, LONG_AGO, "same text"),
            // Written before the chat was encrypted: history, not marked.
            text_item("59", 510, LONG_AGO, "old"),
            // A call line is made by the server.
            {"msgId": "64", "cliMsgId": "64", "uidFrom": PEER, "idTo": UID,
                "msgType": "chat.recommended", "ts": "1800000000130", "cmd": 501,
                "content": {"action": "recommened.misscall", "params": "{\"calltype\":0}"}},
        ]}),
    );
    // A contact who is not on end-to-end encryption.
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "65", "cliMsgId": "65", "uidFrom": "u2", "idTo": UID,
            "msgType": "webchat", "content": "plain as ever", "ts": "1800000000140", "cmd": 501}]}),
    );
    wait_for(&mut h, &ConvId::new("u:u2"), "65");
    wait_for(&mut h, &u3(), "64");
    for (id, expected) in [
        ("61", false),
        ("62", true),
        ("63", true),
        ("59", false),
        ("64", false),
    ] {
        assert_eq!(marked(&h, &u3(), id), expected, "message {id}");
    }
    assert!(!marked(&h, &ConvId::new("u:u2"), "65"));
}

#[test]
fn a_plain_message_in_an_encrypted_group_is_marked() {
    let (mut h, conn) = locked_group();
    conn.push(
        521,
        0,
        &json!({"groupMsgs": [{"msgId": "82", "cliMsgId": "82", "uidFrom": "u2", "idTo": "g1",
            "msgType": "webchat", "content": "in the clear", "ts": "1800000000500", "cmd": 521}]}),
    );
    wait_for(&mut h, &g1(), "82");
    assert!(marked(&h, &g1(), "82"));
}

// ---- nothing goes out in the clear unnoticed ----------------------------------------------

fn empty_list() -> Value {
    json!({"ts": 2, "threads": [], "uids": [], "waitUids": [], "pendingUids": [],
        "hasMore": 0, "lastId": ""})
}

#[test]
fn a_chat_the_servers_list_omits_stays_encrypted() {
    let (phone, mut mine) = devices();
    pair(&mut mine, &phone);
    let (mut h, mut conn) = restored_with(Some(&mine));
    answer(&h, &mut conn, 563, &empty_list());
    h.run_until("the lock", |s, _| s.e2ee(&u3()).is_some());
    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": "5"})));
    say(&mut h, &u3(), "secret");
    acked(&mut h, "5");
    assert!(notice(&h, &u3()).is_empty());
    no_clear_text(&h);
}

#[test]
fn encryption_turned_off_holds_every_kind_of_send_and_back_on_encrypts() {
    let (mut h, mut conn, _mine, phone) = paired();
    // Text typed while the lock was on, sent after it went.
    conn.push(
        580,
        0,
        &session_push(580, "3", PEER, 0, &json!({"threadId": PEER})),
    );
    h.run_until("the notice", |s, _| {
        s.security_notice(&u3()).is_some_and(|n| n.off)
    });
    let before = h.http.requests().len();
    let text = say(&mut h, &u3(), "drafted while encrypted");
    assert_eq!(failure(&mut h, text), OFF_UNCONFIRMED);
    let quote = zalor_model::Quote {
        msg: MsgId::new("60"),
        cli_msg_id: 2,
        owner: UserId::new(PEER),
        ts: AT,
        msg_type: 1,
        text: "was encrypted".into(),
        preview: "was encrypted".into(),
        partial: None,
    };
    let reply = LocalId(1_800_000_000_501);
    h.send(Command::SendRich {
        conv: u3(),
        local_id: reply,
        text: zalor_model::RichText {
            text: "reply".into(),
            ..zalor_model::RichText::default()
        },
        quote: Some(quote),
    });
    assert_eq!(failure(&mut h, reply), OFF_UNCONFIRMED);
    let item = |n: u64| zalor_model::OutgoingItem {
        local_id: LocalId(1_800_000_000_600 + n),
        source: zalor_model::MediaSource::Bytes {
            name: "a.txt".into(),
            data: b"clear bytes".to_vec().into(),
        },
        size: 11,
    };
    h.send(Command::Attach(zalor_model::AttachCommand::SendFiles {
        conv: u3(),
        items: vec![item(1)],
    }));
    h.send(Command::Attach(zalor_model::AttachCommand::SendPhotos {
        conv: u3(),
        items: vec![item(2)],
        hd: false,
    }));
    assert_eq!(failure(&mut h, item(1).local_id), OFF_UNCONFIRMED);
    assert_eq!(failure(&mut h, item(2).local_id), OFF_UNCONFIRMED);
    // Settings lookups of the open chat (`getConvers`) go on in their own time.
    let left: Vec<String> = h.http.requests()[before..]
        .iter()
        .map(|r| r.url.path().to_owned())
        .filter(|path| !path.ends_with("/getConvers"))
        .collect();
    assert_eq!(left, Vec::<String>::new(), "nothing left this computer");

    // A forward into the chat waits too.
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": "70", "cliMsgId": "1700000000001", "uidFrom": "u5", "idTo": "g1",
             "dName": "Năm", "msgType": "webchat", "content": "forward me", "ts": "1800000000070"},
        ]}),
    );
    wait_for(&mut h, &g1(), "70");
    h.send(Command::Forward {
        conv: g1(),
        msg: MsgId::new("70"),
        targets: vec![u3()],
        note: Some("note".into()),
        drop_caption: false,
    });
    h.run_until("the forward refused", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::Forwarded { sent, failed }
                if sent.is_empty() && failed[0].1 == OFF_UNCONFIRMED)
        })
    });
    no_clear_text(&h);

    // Turned on again: the notice goes, and what was typed while it was off goes encrypted.
    conn.push(
        581,
        0,
        &session_push(581, "4", PEER, 0, &json!({"data": PEER})),
    );
    answer(&h, &mut conn, 541, &bundles(PEER, &[&phone]));
    h.run_until("the notice is gone", |s, _| {
        s.security_notice(&u3()).is_none()
    });
    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": "940"})));
    say(&mut h, &u3(), "drafted while off");
    acked(&mut h, "940");
    no_clear_text(&h);
}

#[test]
fn a_missing_session_or_a_failed_key_fetch_never_falls_back() {
    let (phone, mine) = devices();
    let (mut h, mut conn) = ready(&mine, &phone);
    for answer_541 in [
        json!({"err": -4}),
        json!({"err": 0, "keys": []}),
        json!({"err": 0, "keys": [{"uid": PEER, "err": 0, "keys": []}]}),
    ] {
        let id = say(&mut h, &u3(), "secret");
        answer(&h, &mut conn, 541, &answer_541);
        // Its own reason: a send task that panics (the lock order) fails too.
        let why = failure(&mut h, id);
        assert!(why.starts_with("e2ee."), "{answer_541}: {why}");
    }
    no_clear_text(&h);
    assert!(h.http.requests_to(&url::<SendE2eeText>()).is_empty());
}

#[test]
fn media_to_an_e2ee_peer_is_uploaded_encrypted() {
    let (mut h, _conn, _mine, _phone) = paired();
    let local_id = LocalId(1_800_000_000_900);
    let plain = b"a file only the two of us may read".to_vec();
    h.send(Command::Attach(zalor_model::AttachCommand::SendFiles {
        conv: u3(),
        items: vec![zalor_model::OutgoingItem {
            local_id,
            source: zalor_model::MediaSource::Bytes {
                name: "a.txt".into(),
                data: plain.clone().into(),
            },
            size: plain.len() as u64,
        }],
    }));
    // The upload is left unanswered by the script: what matters is what was posted.
    failure(&mut h, local_id);
    let uploads: Vec<_> = h
        .http
        .requests()
        .into_iter()
        .filter(|r| r.url.path().ends_with("/asyncfile/upload"))
        .collect();
    assert!(!uploads.is_empty());
    for r in &uploads {
        assert_eq!(params(r)["isE2EE"], 1);
        let body = &r.multipart.as_ref().unwrap().parts;
        assert!(
            body.iter()
                .all(|p| !p.data.windows(8).any(|w| w == &plain[..8]))
        );
    }
    assert!(
        h.http
            .requests()
            .iter()
            .all(|r| !r.url.path().ends_with("/asyncfile/msg"))
    );
}

/// An E2EE group with member `u2`, whose phone is returned, after our first message to it.
fn talking_group() -> (Harness, ServerConn, E2eeStore) {
    const MEMBER: &str = "u2";
    let (_, mine) = devices();
    let mut member = new_device(0);
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    let to_pc = Address::new(UID, 2);
    member
        .build_session(&mut OsRng, &to_pc, &bundle, 1)
        .unwrap();
    let (h, mut conn) = ready(&mine, &member);
    let dist = member.own_distribution(&mut OsRng, "g1", MEMBER, 0);
    let env = member.encrypt(&to_pc, &dist).unwrap().envelope;
    conn.push(
        561,
        0,
        &session_push(
            561,
            "5",
            MEMBER,
            0,
            &json!({"tId": "g1", "type": 2, "data": env}),
        ),
    );
    answer(&h, &mut conn, 545, &json!({}));
    let mut h = h;
    h.run_until("the group's lock", |s, _| s.e2ee(&g1()).is_some());
    (h, conn, member)
}

fn group_members(h: &Harness, members: &[&str]) {
    let list: Vec<String> = members.iter().map(|m| format!("{m}_0")).collect();
    h.http.push_ok(
        &url::<GetGroupInfo>(),
        200,
        &ok(&json!({"gridInfoMap": {"g1": {"groupId": "g1", "memVerList": list}}})),
    );
}

fn group_url() -> String {
    format!("{}/api/e2ee/pc/group/sms", host(DomainType::ChatE2eeGroup))
}

/// Sends to the group: the keys of our devices, then of each of `others`, then `keys` 561s.
fn send_to_group(
    h: &mut Harness,
    conn: &mut ServerConn,
    others: &[(&str, Value)],
    keys: usize,
    id: &str,
) {
    let mut members = vec![UID];
    members.extend(others.iter().map(|(u, _)| *u));
    group_members(h, &members);
    h.http
        .push_ok(&group_url(), 200, &ok(&json!({"msgId": id})));
    say(h, &g1(), "to the group");
    answer(h, conn, 541, &json!({"err": 0, "keys": []}));
    for (_, keys_of) in others {
        answer(h, conn, 541, keys_of);
    }
    for _ in 0..keys {
        // A rebuilt session is announced (543) before the sender key goes out (561).
        answer(h, conn, 561, &json!({"err": 0}));
    }
    acked(h, id);
}

#[test]
fn a_new_member_without_keys_does_not_make_a_group_message_clear() {
    let (mut h, mut conn, member) = talking_group();
    send_to_group(
        &mut h,
        &mut conn,
        &[
            ("u2", bundles("u2", &[&member])),
            ("u9", json!({"err": -2})),
        ],
        1,
        "990",
    );
    no_clear_text(&h);
    assert_eq!(h.requests_to(&group_url(), 1).len(), 1);
}

#[test]
fn a_locked_key_store_holds_sends_until_the_list_arrives() {
    let device = device();
    let session = stored_session(&device);
    let (phone, mine) = devices();
    let mut h = Harness::start_with(
        Some(session),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
        },
        |dir| {
            // Sealed with a key this run has no keyring to fetch.
            mine.save_sealed(
                &mut OsRng,
                &crate::real::e2ee::store_path(dir, UID),
                &[9; 32],
            )
            .unwrap();
        },
    );
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    let mut conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    let early = say(&mut h, &u3(), "too soon to tell");
    assert_eq!(failure(&mut h, early), NOT_LISTED_YET);
    answer(&h, &mut conn, 563, &list_answer(reg(&phone)));
    h.run_until("the lock", |s, _| s.e2ee(&u3()).is_some());
    let late = say(&mut h, &u3(), "still no keys");
    failure(&mut h, late);
    no_clear_text(&h);
}

// ---- security keys ------------------------------------------------------------------------

#[test]
fn a_reinstalled_phone_is_told_once() {
    let (mut h, mut conn, _mine, phone) = paired();
    keys_changed(&h, &mut conn, PEER, "1");
    send_to_phone(&mut h, &mut conn, &[&phone], "901");
    assert!(notice(&h, &u3()).is_empty(), "the same key is nothing new");

    let new_phone = new_device(0);
    keys_changed(&h, &mut conn, PEER, "2");
    send_to_phone(&mut h, &mut conn, &[&new_phone], "902");
    assert_eq!(notice(&h, &u3()).changed, vec![UserId::new(PEER)]);
    // Told, not blocked: that message was sent.
    assert!(!notice(&h, &u3()).off);

    let command = h.state.acknowledge_security(&u3(), true).unwrap();
    h.send(command);
    keys_changed(&h, &mut conn, PEER, "3");
    send_to_phone(&mut h, &mut conn, &[&new_phone], "903");
    assert!(notice(&h, &u3()).is_empty());

    // A device next to the known one.
    let web = new_device(1);
    keys_changed(&h, &mut conn, PEER, "4");
    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": "904"})));
    say(&mut h, &u3(), "hi");
    answer(&h, &mut conn, 541, &bundles(PEER, &[&new_phone, &web]));
    answer(&h, &mut conn, 543, &json!({"err": 0}));
    acked(&mut h, "904");
    let n = notice(&h, &u3());
    assert!(n.changed.is_empty());
    assert_eq!(n.added, vec![UserId::new(PEER)]);
}

#[test]
fn a_new_key_in_an_incoming_message_is_told() {
    let (mut h, conn, mine, _phone) = paired();
    let mut new_phone = new_device(0);
    let to_pc = Address::new(UID, 2);
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    new_phone
        .build_session(&mut OsRng, &to_pc, &bundle, 1)
        .unwrap();
    let sealed = new_phone.encrypt(&to_pc, b"new phone").unwrap().envelope;
    conn.push(
        551,
        0,
        &json!({"msgs": [{"msgId": "61", "cliMsgId": "61", "uidFrom": PEER, "idTo": UID,
            "msgType": "webchat", "content": sealed, "ts": "1800000000100", "cmd": 551,
            "paramsExt": {"platformType": 0}}]}),
    );
    wait_for(&mut h, &u3(), "61");
    assert_eq!(notice(&h, &u3()).changed, vec![UserId::new(PEER)]);
}

#[test]
fn a_members_new_key_is_one_notice_in_the_group() {
    let (mut h, mut conn, member) = talking_group();
    send_to_group(
        &mut h,
        &mut conn,
        &[("u2", bundles("u2", &[&member]))],
        1,
        "990",
    );
    assert!(notice(&h, &g1()).is_empty());
    let new_phone = new_device(0);
    group_members(&h, &[UID, "u2"]);
    h.http
        .push_ok(&group_url(), 200, &ok(&json!({"msgId": "991"})));
    say(&mut h, &g1(), "again");
    answer(&h, &mut conn, 541, &json!({"err": 0, "keys": []}));
    answer(&h, &mut conn, 541, &bundles("u2", &[&new_phone]));
    answer(&h, &mut conn, 543, &json!({"err": 0}));
    acked(&mut h, "991");
    assert_eq!(notice(&h, &g1()).changed, vec![UserId::new("u2")]);
    let told = h
        .seen
        .iter()
        .filter(|e| matches!(e, ClientEvent::E2eeNotice { notice, .. } if !notice.is_empty()))
        .count();
    assert_eq!(told, 1);
}

#[test]
fn a_downgraded_group_holds_sends() {
    let (mut h, conn) = locked_group();
    conn.push(
        582,
        0,
        &session_push(582, "7", "u2", 0, &json!({"tId": "g1", "threadId": "g1"})),
    );
    h.run_until("the notice", |s, _| {
        s.security_notice(&g1()).is_some_and(|n| n.off)
    });
    let id = say(&mut h, &g1(), "secret");
    assert_eq!(failure(&mut h, id), OFF_UNCONFIRMED);
    no_clear_text(&h);
}

// ---- the other ways out -------------------------------------------------------------------

/// A contact who is not on end-to-end encryption.
fn plain_chat() -> ConvId {
    ConvId::new("u:u2")
}

fn switch(conn: &mut ServerConn, cmd: u16, id: &str, uid: &str) {
    let extra = if cmd == 580 {
        json!({"threadId": uid})
    } else {
        json!({"data": uid})
    };
    conn.push(cmd, 0, &session_push(cmd, id, uid, 0, &extra));
}

fn task(conv: ConvId, n: u64) -> Command {
    Command::Todo(zalor_model::TodoCommand::Create(
        zalor_model::todo::NewTask {
            conv,
            local_id: LocalId(n),
            text: "what was said in private".into(),
            description: String::new(),
            assignees: vec![UserId::new(PEER)],
            watchers: Vec::new(),
            due: None,
            schedule: None,
            self_only: false,
        },
    ))
}

fn gif(conv: ConvId, n: u64) -> Command {
    Command::Gif(zalor_model::GifCommand::Send {
        conv,
        local_id: LocalId(n),
        gif: zalor_model::GifItem {
            id: "g".into(),
            preview_url: "https://g/p.jpg".into(),
            normal_url: "https://g/n.gif".into(),
            original_url: "https://g/o.gif".into(),
            width: 10,
            height: 10,
        },
    })
}

fn link(conv: ConvId, n: u64) -> Command {
    Command::Link(zalor_model::link_preview::LinkCommand::Send {
        conv,
        local_id: LocalId(n),
        text: Box::new(zalor_model::RichText::plain("see https://a.vn")),
        link: Box::new(zalor_model::link_preview::OutLink {
            href: "https://a.vn".into(),
            title: "A".into(),
            desc: String::new(),
            thumb: String::new(),
            src: "a.vn".into(),
            media: "{}".into(),
            kind: 0,
        }),
    })
}

#[test]
fn tasks_gifs_and_links_to_a_chat_turned_off_send_nothing() {
    let (mut h, mut conn, _mine, _phone) = paired();
    switch(&mut conn, 580, "3", PEER);
    h.run_until("the notice", |s, _| s.security_notice(&u3()).is_some());
    let before = h.http.requests().len();
    h.send(task(u3(), 1));
    assert_eq!(failure(&mut h, LocalId(1)), OFF_UNCONFIRMED);
    h.send(gif(u3(), 2));
    assert_eq!(failure(&mut h, LocalId(2)), OFF_UNCONFIRMED);
    h.send(link(u3(), 3));
    assert_eq!(failure(&mut h, LocalId(3)), OFF_UNCONFIRMED);
    // Settings lookups of the open chat (`getConvers`) go on in their own time.
    let left: Vec<String> = h.http.requests()[before..]
        .iter()
        .map(|r| r.url.path().to_owned())
        .filter(|path| !path.ends_with("/getConvers"))
        .collect();
    assert_eq!(left, Vec::<String>::new(), "nothing left this computer");
}

#[test]
fn gifs_and_links_go_encrypted_in_an_encrypted_chat() {
    let (mut h, _conn, _mine, _phone) = paired();
    let base = url::<SendE2eeText>();
    h.http.push_ok(
        &base.replace("/sms", "/gif"),
        200,
        &ok(&json!({"msgId": "49"})),
    );
    h.send(gif(u3(), 1));
    acked(&mut h, "49");
    h.http.push_ok(
        &base.replace("/sms", "/link"),
        200,
        &ok(&json!({"msgId": "50"})),
    );
    h.send(link(u3(), 2));
    acked(&mut h, "50");
    assert!(h.http.requests().iter().all(|r| {
        let path = r.url.path();
        !path.ends_with("/api/message/link") && !path.ends_with("/api/message/gif")
    }));
}

/// Sends a file to the plain chat, changes its encryption while the upload is waiting for
/// `file_done`, and returns why the message failed.
fn change_during_upload(commands: &[u16]) -> String {
    let (mut h, mut conn, _mine, _phone) = paired();
    let upload = format!("{}/api/message/asyncfile/upload", host(DomainType::File));
    h.http.route(&upload, |_| {
        Ok(reply(ok(&json!({"finished": 1, "fileId": "77"}))))
    });
    let local_id = LocalId(1_800_000_000_950);
    h.send(Command::Attach(zalor_model::AttachCommand::SendFiles {
        conv: plain_chat(),
        items: vec![zalor_model::OutgoingItem {
            local_id,
            source: zalor_model::MediaSource::Bytes {
                name: "a.txt".into(),
                data: b"bytes".to_vec().into(),
            },
            size: 5,
        }],
    }));
    h.requests_to(&upload, 1);
    for (n, cmd) in commands.iter().enumerate() {
        switch(&mut conn, *cmd, &format!("{n}"), "u2");
    }
    h.run_until("the switch", |s, _| {
        if commands.last() == Some(&580) {
            s.security_notice(&plain_chat()).is_some_and(|n| n.off)
        } else {
            s.e2ee(&plain_chat()).is_some()
        }
    });
    conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": "file_done", "fileId": "77", "data": {"url": "https://f/a"}}}]}),
    );
    let reason = failure(&mut h, local_id);
    assert!(
        h.http
            .requests()
            .iter()
            .all(|r| !r.url.path().ends_with("/asyncfile/msg"))
    );
    reason
}

#[test]
fn encryption_changing_during_a_plain_upload_stops_the_send() {
    assert_eq!(change_during_upload(&[581]), "e2ee.turned_on");
    assert_eq!(change_during_upload(&[581, 580]), OFF_UNCONFIRMED);
}

#[test]
fn agreeing_to_send_in_the_clear_is_for_one_chat_until_encryption_returns() {
    let (mut h, mut conn, _mine, phone) = paired();
    switch(&mut conn, 581, "1", "u2");
    switch(&mut conn, 580, "2", "u2");
    switch(&mut conn, 580, "3", PEER);
    h.run_until("both notices", |s, _| {
        s.security_notice(&u3()).is_some() && s.security_notice(&plain_chat()).is_some()
    });
    let held = say(&mut h, &u3(), "kept");
    assert_eq!(failure(&mut h, held), OFF_UNCONFIRMED);

    let command = h.state.acknowledge_security(&u3(), true).unwrap();
    h.send(command);
    h.http
        .push_ok(&url::<SendText>(), 200, &ok(&json!({"msgId": "5"})));
    say(&mut h, &u3(), "fine then");
    acked(&mut h, "5");
    // Nothing held was sent by itself, and the other chat still asks.
    assert_eq!(h.http.requests_to(&url::<SendText>()).len(), 1);
    let other = LocalId(1_800_000_000_700);
    h.send(Command::SendText {
        conv: plain_chat(),
        local_id: other,
        text: "me too?".into(),
    });
    assert_eq!(failure(&mut h, other), OFF_UNCONFIRMED);

    // Back on, then off again: it asks again.
    switch(&mut conn, 581, "6", PEER);
    h.run_until("the lock", |s, _| s.e2ee(&u3()).is_some());
    // The turn-on asks for the keys again; answer it so that the queue moves on.
    answer(&h, &mut conn, 541, &bundles(PEER, &[&phone]));
    switch(&mut conn, 580, "7", PEER);
    h.run_until("asked again", |s, _| {
        s.security_notice(&u3()).is_some_and(|n| n.off)
    });
}

/// Where a phone was, as its video says it.
pub(super) const PLACE: &[u8] = b"+21.0278+105.8342/";

/// A short clip with the place in its header, on disk.
pub(super) fn tagged_clip() -> zalor_video::testing::TempClip {
    let mut clip = zalor_video::testing::sample_clip(10, 10, 5, false);
    let moov = clip.windows(4).position(|w| w == b"moov").unwrap() - 4;
    let size = u32::from_be_bytes(clip[moov..moov + 4].try_into().unwrap());
    let atom = |kind: &[u8; 4], body: &[u8]| {
        let mut out = u32::try_from(body.len() + 8)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    };
    let udta = atom(b"udta", &atom(b"\xa9xyz", PLACE));
    let grown = size + u32::try_from(udta.len()).unwrap();
    clip[moov..moov + 4].copy_from_slice(&grown.to_be_bytes());
    clip.extend(udta);
    zalor_video::testing::TempClip::new(&clip)
}

#[test]
fn a_video_is_uploaded_without_its_place_and_an_attached_file_as_it_is() {
    for (video, path) in [(true, "/video/file/upload"), (false, "/asyncfile/upload")] {
        let (mut h, _conn, _mine, _phone) = paired();
        let file = tagged_clip();
        let local_id = LocalId(1_800_000_000_960);
        let items = vec![zalor_model::OutgoingItem {
            local_id,
            source: zalor_model::MediaSource::Path(file.path().to_path_buf()),
            size: std::fs::metadata(file.path()).unwrap().len(),
        }];
        h.send(Command::Attach(if video {
            zalor_model::AttachCommand::SendVideos {
                conv: plain_chat(),
                items,
                cover_ms: 0,
            }
        } else {
            zalor_model::AttachCommand::SendFiles {
                conv: plain_chat(),
                items,
            }
        }));
        // The upload is left unanswered by the script: what matters is what was posted.
        failure(&mut h, local_id);
        let posted: Vec<u8> = h
            .http
            .requests()
            .into_iter()
            .filter(|r| r.url.path().ends_with(path))
            .flat_map(|r| r.multipart.unwrap().parts)
            .flat_map(|p| p.data.to_vec())
            .collect();
        assert!(posted.windows(4).any(|w| w == b"moov"), "{path}");
        let mut expected = std::fs::read(file.path()).unwrap();
        if video {
            // As it is read gives what cleaning it whole gives.
            zalor_video::scrub::scrub(&mut expected).unwrap();
        }
        assert!(posted == expected, "{path}");
        assert_eq!(
            posted.windows(PLACE.len()).any(|w| w == PLACE),
            !video,
            "{path}"
        );
    }
}

// ---- link previews -----------------------------------------------------------------------

/// Composing a link asks Zalo for its preview and nobody else: the linked site must not learn
/// of a draft, or this computer's address from one (a `.pdf` link included).
#[test]
fn composing_a_link_makes_no_request_to_its_own_host() {
    let (mut h, _conn, _mine, _phone) = paired();
    h.http
        .route(&url::<zalo_client::api::link::ParseLink>(), |_| {
            Ok(reply(encrypted(&json!({
                "data": {"desc": "D", "thumb": "https://files.test/t.jpg", "src": "files.test"},
                "error_maps": {}
            }))))
        });
    let links = [
        "https://files.test/a.pdf",
        "files.test/page",
        "http://files.test:8080/b.PDF?x=1",
        "https://files.test/photo.jpg",
    ];
    for conv in [g1(), u3()] {
        for link in links {
            let before = h.seen.len();
            h.send(Command::Link(
                zalor_model::link_preview::LinkCommand::Load {
                    conv: conv.clone(),
                    url: link.into(),
                },
            ));
            h.run_until("the card", move |_, seen| {
                seen[before..]
                    .iter()
                    .any(|e| matches!(e, ClientEvent::Link(_)))
            });
        }
    }
    let asked = h.http.requests();
    assert!(
        asked.iter().all(|r| r.url.host_str() != Some("files.test")),
        "{asked:?}"
    );
    assert_eq!(
        h.http
            .requests_to(&url::<zalo_client::api::link::ParseLink>())
            .len(),
        links.len(),
        "the encrypted chat asks nothing at all"
    );
    let downloads = h.http.downloads();
    assert!(
        downloads.iter().all(|u| !u.contains("files.test")),
        "{downloads:?}"
    );
}
