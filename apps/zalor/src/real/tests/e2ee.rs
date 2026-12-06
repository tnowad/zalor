//! End-to-end encrypted 1-1 chats (docs/re/e2ee.md): the 563 list puts a lock on the chat,
//! sends to an E2EE peer go through `/api/e2ee/pc/message/sms` (or fail with the notice when
//! this computer has no keys), and a session init (544 push) plus a 551 message from the
//! peer's phone are decrypted and acknowledged. The peer is a second `zalo-e2ee` store.

use rand_core::OsRng;
use zalo_client::api::e2ee::SendE2eeText;
use zalo_client::api::unverified::SendText;
use zalo_e2ee::{Address, E2eeStore, LocalIdentity, protocol};
use zalor_model::E2eeStatus;

use super::*;
use crate::real::e2ee::{NOT_SET_UP, store_path};

const PEER: &str = "u3";

/// `restored()` with `store` (when given) as this computer's E2EE store.
fn restored_with(store: Option<&E2eeStore>) -> (Harness, ServerConn) {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start_with(
        Some(session),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
            http.route(&url::<GroupDelivered>(), |_| Ok(reply(ok(&json!("")))));
            http.route(&url::<SubtabSeen>(), |_| {
                Ok(reply(ok(&json!({"status": 0}))))
            });
        },
        |dir| {
            if let Some(store) = store {
                store.save(&store_path(dir, UID)).unwrap();
            }
        },
    );
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    let conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    (h, conn)
}

/// Waits for the next client request with `cmd` and answers `{reqId, data}`. Returns the
/// request's `data`.
fn answer(h: &Harness, conn: &mut ServerConn, cmd: u16, data: &Value) -> Value {
    let frame =
        h.rt.block_on(async {
            tokio::time::timeout(WAIT, async {
                loop {
                    let f = conn.next_frame().await?;
                    if f.cmd == cmd {
                        return Some(f);
                    }
                }
            })
            .await
        })
        .unwrap_or_else(|_| panic!("timed out waiting for cmd {cmd}"))
        .expect("socket closed");
    let v: Value = serde_json::from_slice(&frame.payload).unwrap();
    assert!(conn.push(cmd, 0, &json!({"reqId": v["reqId"], "data": data})));
    v["data"].clone()
}

fn list_answer(peer_reg: u32) -> Value {
    json!({"ts": 1, "threads": [{"uid": PEER, "devices": [{"di": 0, "iid": peer_reg}]}],
           "uids": [], "waitUids": [], "pendingUids": [], "hasMore": 0, "lastId": ""})
}

/// The peer's phone (device 0) and this computer's registered store.
fn devices() -> (E2eeStore, E2eeStore) {
    let phone = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    let mut local = LocalIdentity::generate(&mut OsRng, 2, 0);
    local.registered = true;
    (phone, E2eeStore::with_identity(local))
}

fn reg(s: &E2eeStore) -> u32 {
    s.local.as_ref().unwrap().registration_id
}

#[test]
fn without_keys_the_chat_is_marked_and_sends_refused() {
    let (mut h, mut conn) = restored_with(None);
    let asked = answer(&h, &mut conn, 563, &list_answer(7));
    assert_eq!(asked["reqIid"], 1);
    h.run_until("the lock", |s, _| s.e2ee(&u3()).is_some());
    assert_eq!(
        h.state.e2ee(&u3()),
        Some(&E2eeStatus::NotReady(NOT_SET_UP.to_owned()))
    );

    let command = h
        .state
        .send_text(&u3(), "bí mật", Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.send(command);
    h.run_until("the refusal", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| matches!(&m.status, DeliveryStatus::Failed { .. }))
    });
    assert!(
        h.http.requests_to(&url::<SendText>()).is_empty(),
        "no plain send"
    );
    assert!(h.http.requests_to(&url::<SendE2eeText>()).is_empty());
}

#[test]
fn sends_to_an_e2ee_peer_are_encrypted_per_device() {
    let (mut phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mine_reg, phone_reg) = (reg(&mine), reg(&phone));
    let (mut h, mut conn) = restored_with(Some(&mine));
    answer(&h, &mut conn, 563, &list_answer(phone_reg));
    let key = answer(
        &h,
        &mut conn,
        564,
        &json!({"err": 0, "keyId": mine_reg, "submitTs": 1}),
    );
    assert_eq!(key["platformType"], 2);
    h.run_until("ready", |s, _| {
        s.e2ee(&u3()).is_some_and(E2eeStatus::is_ready)
    });

    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": "902"})));
    let command = h
        .state
        .send_text(&u3(), "xin chào", Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.send(command);
    h.run_until("the ack", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| m.server_id == Some(MsgId::new("902")))
    });
    assert!(
        h.http.requests_to(&url::<SendText>()).is_empty(),
        "no plain send"
    );
    let sent = h.requests_to(&url::<SendE2eeText>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["threadId"], PEER);
    assert_eq!(p["destType"], 3);
    assert_eq!(p["clientId"], json!(local_id.0));
    let list: Value = serde_json::from_str(p["listParams"].as_str().unwrap()).unwrap();
    let entries = list.as_array().unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    let e = &entries[0];
    assert_eq!(
        (e["toId"].as_str(), e["platform"].as_u64()),
        (Some(PEER), Some(0))
    );
    let ext: Value = serde_json::from_str(e["e2eeExt"].as_str().unwrap()).unwrap();
    assert_eq!(ext["iid"], phone_reg);
    assert_eq!(ext["sender_iid"], mine_reg);
    // The phone reads it.
    let plain = phone
        .decrypt(
            &mut OsRng,
            &Address::new(UID, 2),
            e["message"].as_str().unwrap(),
            2,
        )
        .unwrap();
    assert_eq!(plain, "xin chào".as_bytes());
}

#[test]
fn session_init_and_message_from_the_phone_are_decrypted() {
    let (mut phone, mine) = devices();
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    let to_pc = Address::new(UID, 2);
    phone.build_session(&mut OsRng, &to_pc, &bundle, 1).unwrap();
    let init = phone
        .encrypt(&to_pc, protocol::init_plaintext(&[]).as_bytes())
        .unwrap();
    let (mut h, mut conn) = restored_with(Some(&mine));
    answer(&h, &mut conn, 563, &list_answer(reg(&phone)));
    answer(
        &h,
        &mut conn,
        564,
        &json!({"err": 0, "keyId": reg(&mine), "submitTs": 1}),
    );

    // The phone's session init, as pushed on cmd 544 (subCmd 1).
    conn.push(
        544,
        1,
        &json!({"eesession": [{"cmd": 543, "subCmd": 0, "msgId": "9001", "sessionData": {
            "uidFrom": PEER, "uidTo": UID, "reqServerTs": "1800000000000", "forwardTs": "1",
            "data": init.envelope, "deviceId": 0, "msgId": "9001", "type": 1}}]}),
    );
    let ack = answer(&h, &mut conn, 544, &json!({"err": 0}));
    assert_eq!(ack["type"], 1);
    assert_eq!(ack["uidTo"], PEER);
    let back = ack["data"][0]["data"].as_str().unwrap();
    let plain = phone.decrypt(&mut OsRng, &to_pc, back, 2).unwrap();
    assert_eq!(protocol::parse_init_plaintext(&plain), Vec::<u32>::new());
    let done = answer(&h, &mut conn, 545, &json!({}));
    assert_eq!(done["info"][0]["gid"], "9001");

    // Then a message on cmd 551.
    let msg = phone.encrypt(&to_pc, "tin nhắn mã hoá".as_bytes()).unwrap();
    assert_eq!(msg.kind, 1, "the phone has read the ack");
    conn.push(
        551,
        0,
        &json!({"msgs": [{"msgId": "61", "cliMsgId": "61", "uidFrom": PEER, "idTo": UID,
            "msgType": "webchat", "content": msg.envelope, "ts": "1800000000100", "cmd": 551,
            "e2ee": format!(r#"{{"version":0,"compat_version":0,"iid":{}}}"#, reg(&mine)),
            "paramsExt": {"platformType": 0}}]}),
    );
    h.run_until("the decrypted message", |s, _| {
        s.conversation(&u3())
            .and_then(|c| c.last_message.as_ref())
            .is_some_and(|p| p.text == "tin nhắn mã hoá")
    });
}
