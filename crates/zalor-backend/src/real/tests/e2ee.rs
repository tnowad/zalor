//! End-to-end encrypted 1-1 chats (docs/re/e2ee.md): the 563 list puts a lock on the chat,
//! sends to an E2EE peer go through `/api/e2ee/pc/message/sms` (or fail with the notice when
//! this computer has no keys), and a session init (544 push) plus a 551 message from the
//! peer's phone are decrypted and acknowledged. The peer is a second `zalo-e2ee` store.

use rand_core::OsRng;
use zalo_client::api::e2ee::{GetE2eeGroups, SendE2eeText};
use zalo_client::api::unverified::{SendText, Undo};
use zalo_e2ee::{Address, E2eeStore, LocalIdentity, protocol};
use zalor_model::E2eeStatus;

use super::*;
use crate::real::e2ee::{NOT_SET_UP, store_path};

pub(super) const PEER: &str = "u3";

/// `restored()` with `store` (when given) as this computer's E2EE store.
pub(super) fn restored_with(store: Option<&E2eeStore>) -> (Harness, ServerConn) {
    restored_over(store, |_| {})
}

/// [`restored_with`], with `more` in the data directory as an earlier run left it.
pub(super) fn restored_over(
    store: Option<&E2eeStore>,
    more: impl FnOnce(&std::path::Path),
) -> (Harness, ServerConn) {
    restored_after(store, more, Duration::ZERO)
}

/// [`restored_over`], where signing in first waits about `wait` for the key store.
pub(super) fn restored_after(
    store: Option<&E2eeStore>,
    more: impl FnOnce(&std::path::Path),
    wait: Duration,
) -> (Harness, ServerConn) {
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
            more(dir);
        },
    );
    std::thread::sleep(wait);
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    let conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    (h, conn)
}

/// Waits for the next client request with `cmd` and answers `{reqId, data}`. Returns the
/// request's `data`.
pub(super) fn answer(h: &Harness, conn: &mut ServerConn, cmd: u16, data: &Value) -> Value {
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

pub(super) fn list_answer(peer_reg: u32) -> Value {
    json!({"ts": 1, "threads": [{"uid": PEER, "devices": [{"di": 0, "iid": peer_reg}]}],
           "uids": [], "waitUids": [], "pendingUids": [], "hasMore": 0, "lastId": ""})
}

/// The peer's phone (device 0) and this computer's registered store.
pub(super) fn devices() -> (E2eeStore, E2eeStore) {
    let phone = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    let mut local = LocalIdentity::generate(&mut OsRng, 2, 0);
    local.registered = true;
    (phone, E2eeStore::with_identity(local))
}

pub(super) fn reg(s: &E2eeStore) -> u32 {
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

/// The ratchet moved in memory only: what it made must not leave this computer, or the same
/// key would be used again once the file is taken back.
#[test]
fn nothing_encrypted_is_sent_while_the_key_store_cannot_be_written() {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, mut conn) = restored_with(Some(&mine));
    answer(&h, &mut conn, 563, &list_answer(reg(&phone)));
    answer(
        &h,
        &mut conn,
        564,
        &json!({"err": 0, "keyId": reg(&mine), "submitTs": 1}),
    );
    h.run_until("ready", |s, _| {
        s.e2ee(&u3()).is_some_and(E2eeStatus::is_ready)
    });
    let lock = store_path(h.dir.path(), UID).with_extension("lock");
    let held = std::fs::File::options()
        .read(true)
        .write(true)
        .open(lock)
        .unwrap();
    held.lock().unwrap();
    let command = h
        .state
        .send_text(&u3(), "xin chào", Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.send(command);
    // The reason, not only a failure: a send task that panics (the lock order) fails too.
    assert_eq!(
        refused(&mut h, &u3(), local_id),
        zalor_ui::i18n::t("e2ee.setup_storage")
    );
    assert!(h.http.requests_to(&url::<SendE2eeText>()).is_empty());
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
}

pub(super) fn send_now(h: &mut Harness, conv: &ConvId, text: &str) -> zalor_model::LocalId {
    let command = h
        .state
        .send_text(conv, text, Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.send(command);
    local_id
}

pub(super) fn refused(h: &mut Harness, conv: &ConvId, id: zalor_model::LocalId) -> String {
    h.run_until("the refusal", |s, _| {
        s.messages(conv)
            .and_then(|w| w.by_local_id(id))
            .is_some_and(|m| matches!(&m.status, DeliveryStatus::Failed { .. }))
    });
    match &h
        .state
        .messages(conv)
        .unwrap()
        .by_local_id(id)
        .unwrap()
        .status
    {
        DeliveryStatus::Failed { reason } => reason.clone(),
        other => panic!("{other:?}"),
    }
}

/// Another process turns a chat encrypted and then keeps the store: this one's copy still has
/// the chat as ordinary, and nothing of it may go out in clear. Another ordinary chat sends.
#[test]
fn a_chat_another_process_encrypted_never_goes_out_in_clear() {
    use crate::real::e2ee::shared::tests::Other;
    use crate::real::e2ee::trust::STATE_UNKNOWN;
    let (mut h, _conn) = restored_with(Some(&E2eeStore::default()));
    h.http
        .push_ok(&url::<SendGroupText>(), 200, &ok(&json!({"msgId": "903"})));
    let mut other = Other::on_plain(h.dir.path(), UID);
    assert_eq!(other.ask(&format!("encrypt-and-hold {PEER}")), "held");

    let id = send_now(&mut h, &u3(), "bí mật");
    assert_eq!(refused(&mut h, &u3(), id), STATE_UNKNOWN);
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
    assert!(h.http.requests_to(&url::<SendE2eeText>()).is_empty());

    let ordinary = send_now(&mut h, &g1(), "chào nhóm");
    h.run_until("the ordinary chat's ack", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_local_id(ordinary))
            .is_some_and(|m| m.server_id == Some(MsgId::new("903")))
    });

    // Nor a file: the upload alone would take it out in clear. (The held text would keep it
    // waiting behind itself.)
    h.send(Command::Outbox(
        zalor_model::outbox::OutboxCommand::Delete { local_id: id },
    ));
    let file_id = zalor_model::LocalId(1_800_000_000_900);
    h.send(Command::Attach(zalor_model::AttachCommand::SendFiles {
        conv: u3(),
        items: vec![zalor_model::OutgoingItem {
            local_id: file_id,
            source: zalor_model::MediaSource::Bytes {
                name: "note.txt".into(),
                data: b"secret".to_vec().into(),
            },
            size: 6,
        }],
    }));
    h.run_until("the file's refusal", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::SendFailed { local_id, reason, .. }
                if *local_id == file_id && reason == STATE_UNKNOWN)
        })
    });

    // A file that cannot be read says nothing: nothing goes in clear.
    let path = store_path(h.dir.path(), UID);
    let kept = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"{").unwrap();
    let id = send_now(&mut h, &g1(), "nữa");
    assert_eq!(refused(&mut h, &g1(), id), STATE_UNKNOWN);
    assert_eq!(h.http.requests_to(&url::<SendGroupText>()).len(), 1);
    std::fs::write(&path, kept).unwrap();
    assert_eq!(other.ask(""), "released");
}

/// Another process keeps the store from before the start and lets go later. An account with
/// no encrypted chat notices nothing. A message the file cannot vouch for waits, and goes
/// once the store is open, in order and once, without a restart.
#[test]
fn a_store_busy_at_the_start_is_opened_later_and_what_waited_goes() {
    use crate::real::e2ee::shared::tests::Other;
    use crate::real::e2ee::trust::STATE_UNKNOWN;
    let mut other = None;
    let (mut h, _conn) = restored_after(
        Some(&E2eeStore::default()),
        |dir| {
            let mut holder = Other::on_plain(dir, UID);
            assert_eq!(holder.ask("encrypt-and-hold 9999"), "held");
            other = Some(holder);
        },
        crate::real::e2ee::shared::WAIT_OPEN,
    );
    let mut other = other.unwrap();
    for id in ["901", "902", "903"] {
        h.http
            .push_ok(&url::<SendGroupText>(), 200, &ok(&json!({"msgId": id})));
    }
    let server_id = |s: &State, id| {
        s.messages(&g1())
            .and_then(|w| w.by_local_id(id))
            .and_then(|m| m.server_id.clone())
    };

    let ordinary = send_now(&mut h, &g1(), "một");
    h.run_until("an ordinary chat's ack", |s, _| {
        server_id(s, ordinary) == Some(MsgId::new("901"))
    });
    assert!(h.state.e2ee(&g1()).is_none());
    assert!(h.state.security_notice(&g1()).is_none());

    let path = store_path(h.dir.path(), UID);
    let kept = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"{").unwrap();
    let first = send_now(&mut h, &g1(), "hai");
    assert_eq!(refused(&mut h, &g1(), first), STATE_UNKNOWN);
    let second = send_now(&mut h, &g1(), "ba");
    assert_eq!(h.http.requests_to(&url::<SendGroupText>()).len(), 1);

    std::fs::write(&path, kept).unwrap();
    assert_eq!(other.ask(""), "released");
    h.run_until("both acks", |s, _| {
        server_id(s, first) == Some(MsgId::new("902"))
            && server_id(s, second) == Some(MsgId::new("903"))
    });
    assert_eq!(h.http.requests_to(&url::<SendGroupText>()).len(), 3);
}

/// The lock file cannot be opened at all: the store file alone says which chats may be
/// written to. Once it can, the store is opened.
#[test]
fn a_lock_file_that_cannot_be_opened_leaves_the_file_to_decide() {
    use crate::real::e2ee::trust::STATE_UNKNOWN;
    let mut file = E2eeStore::default();
    file.peers
        .insert(PEER.to_owned(), zalo_e2ee::store::Peer::default());
    let mut lock = None;
    let (mut h, _conn) = restored_over(Some(&file), |dir| {
        let path = store_path(dir, UID).with_extension("lock");
        std::fs::create_dir_all(&path).unwrap();
        lock = Some(path);
    });
    h.http
        .push_ok(&url::<SendGroupText>(), 200, &ok(&json!({"msgId": "901"})));
    let ordinary = send_now(&mut h, &g1(), "một");
    h.run_until("an ordinary chat's ack", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_local_id(ordinary))
            .is_some_and(|m| m.server_id.is_some())
    });
    let held = send_now(&mut h, &u3(), "bí mật");
    assert_eq!(refused(&mut h, &u3(), held), STATE_UNKNOWN);

    std::fs::remove_dir(lock.unwrap()).unwrap();
    // Encrypted, and this computer has no keys: it says so, and still nothing goes in clear.
    h.run_until("the store opened", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(held))
            .is_some_and(|m| {
                matches!(&m.status, DeliveryStatus::Failed { reason } if reason != STATE_UNKNOWN)
            })
    });
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
}

#[test]
fn recall_and_delete_in_an_e2ee_chat_use_the_e2ee_endpoints() {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, mut conn) = restored_with(Some(&mine));
    answer(&h, &mut conn, 563, &list_answer(reg(&phone)));
    answer(
        &h,
        &mut conn,
        564,
        &json!({"err": 0, "keyId": reg(&mine), "submitTs": 1}),
    );
    h.run_until("ready", |s, _| {
        s.e2ee(&u3()).is_some_and(E2eeStatus::is_ready)
    });

    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": "902"})));
    let command = h
        .state
        .send_text(&u3(), "oops", Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.send(command);
    h.run_until("the ack", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| m.server_id.is_some())
    });

    // This computer's own encrypted send is not echoed, yet it can be recalled.
    let recall = url::<SendE2eeText>().replace("/sms", "/undo");
    h.http.push_ok(&recall, 200, &encrypted(&json!({})));
    h.send(Command::Recall {
        conv: u3(),
        msgs: vec![MsgId::new("902")],
    });
    let sent = h.requests_to(&recall, 1);
    let p = params(&sent[0]);
    assert_eq!(p["msgId"], "902");
    assert_eq!(p["toid"], PEER);
    assert_eq!(p["cliMsgIdUndo"], local_id.0.to_string());
    assert_eq!(p["destType"], 3);

    let delete = url::<SendE2eeText>().replace("/sms", "/delete");
    h.http.push_ok(&delete, 200, &encrypted(&json!({})));
    h.send(Command::DeleteMessage {
        conv: u3(),
        msg: MsgId::new("902"),
        only_me: true,
    });
    let sent = h.requests_to(&delete, 1);
    let p = params(&sent[0]);
    assert_eq!(p["msgs"][0]["cliMsgId"], local_id.0.to_string());
    assert_eq!(
        (p["onlyMe"].as_i64(), p["destType"].as_i64()),
        (Some(1), Some(3))
    );
    assert!(
        h.http.requests_to(&url::<Undo>()).is_empty(),
        "no plain recall"
    );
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

// ---- lifecycle, media, stickers, replies, groups -------------------------------------------

/// A store with this computer registered and ready, its 563/564 answered.
pub(super) fn ready(mine: &E2eeStore, phone: &E2eeStore) -> (Harness, ServerConn) {
    ready_over(mine, phone, |_| {})
}

/// [`ready`] over what an earlier run left in the data directory.
pub(super) fn ready_over(
    mine: &E2eeStore,
    phone: &E2eeStore,
    more: impl FnOnce(&std::path::Path),
) -> (Harness, ServerConn) {
    let (mut h, mut conn) = restored_over(Some(mine), more);
    answer(&h, &mut conn, 563, &list_answer(reg(phone)));
    answer(
        &h,
        &mut conn,
        564,
        &json!({"err": 0, "keyId": reg(mine), "submitTs": 1}),
    );
    h.run_until("ready", |s, _| {
        s.e2ee(&u3()).is_some_and(E2eeStatus::is_ready)
    });
    (h, conn)
}

pub(super) fn session_push(
    cmd: u16,
    msg_id: &str,
    uid_from: &str,
    device: u32,
    extra: &Value,
) -> Value {
    let mut sd = json!({"uidFrom": uid_from, "uidTo": UID, "deviceId": device,
        "reqServerTs": "1800000000000", "msgId": msg_id});
    for (k, v) in extra.as_object().unwrap() {
        sd[k] = v.clone();
    }
    json!({"eesession": [{"cmd": cmd, "subCmd": 0, "msgId": msg_id, "sessionData": sd}]})
}

/// The phone's 541 answer item for `store`.
pub(super) fn bundle_item(store: &E2eeStore) -> Value {
    protocol::submit_bundle_body(store.local.as_ref().unwrap(), false)["key"].clone()
}

#[test]
fn prekey_requests_deletions_and_e2ee_switches_are_handled() {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, mut conn) = ready(&mine, &phone);

    // 549 type 1: twenty more one-time prekeys (542), then 545 for cmd 549.
    conn.push(549, 0, &session_push(549, "1", UID, 0, &json!({"type": 1})));
    let sub = answer(&h, &mut conn, 542, &json!({"err": 0}));
    assert_eq!(sub["deviceId"], 2);
    assert_eq!(sub["id"], reg(&mine));
    assert_eq!(sub["opKeys"].as_array().unwrap().len(), 20);
    let first = reg(&mine) + 23;
    assert_eq!(
        sub["opKeys"][0]["id"], first,
        "ids go on after the first batch"
    );
    let done = answer(&h, &mut conn, 545, &json!({}));
    assert_eq!(done["info"][0]["cmd"], 549);

    // 548 deleteType 0 from the contact's phone: acked as 547; the next send rebuilds the
    // session (541, 543) before it goes out.
    conn.push(
        548,
        0,
        &session_push(548, "2", PEER, 0, &json!({"deleteType": 0})),
    );
    let done = answer(&h, &mut conn, 545, &json!({}));
    assert_eq!(done["info"][0]["cmd"], 547);
    assert_eq!(done["info"][0]["sid"], PEER);
    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": "903"})));
    let command = h
        .state
        .send_text(&u3(), "sau khi đổi khoá", Timestamp(1_800_000_000_000))
        .unwrap();
    h.send(command);
    let asked = answer(
        &h,
        &mut conn,
        541,
        &json!({"err": 0, "keys": [{"uid": PEER, "err": 0, "keys": [bundle_item(&phone)]}]}),
    );
    assert_eq!(asked["uids"][0]["uid"], PEER);
    answer(&h, &mut conn, 543, &json!({"err": 0}));
    h.requests_to(&url::<SendE2eeText>(), 1);

    // 580: E2EE turned off with the contact; the lock goes.
    conn.push(
        580,
        0,
        &session_push(580, "3", PEER, 0, &json!({"threadId": PEER})),
    );
    h.run_until("no lock", |s, _| s.e2ee(&u3()).is_none());
    let done = answer(&h, &mut conn, 545, &json!({}));
    assert_eq!(done["info"][0]["cmd"], 580);

    // 581: turned on again; the lock is back and sessions are set up.
    conn.push(
        581,
        0,
        &session_push(581, "4", PEER, 0, &json!({"data": PEER})),
    );
    h.run_until("the lock again", |s, _| s.e2ee(&u3()).is_some());
    answer(
        &h,
        &mut conn,
        541,
        &json!({"err": 0, "keys": [{"uid": PEER, "err": 0, "keys": [bundle_item(&phone)]}]}),
    );
    let done = answer(&h, &mut conn, 545, &json!({}));
    assert_eq!(done["info"][0]["cmd"], 581);
}

#[test]
fn photo_sticker_and_reply_from_the_phone_are_decrypted() {
    use zalo_e2ee::content::number_bytes;
    use zalo_e2ee::media;
    let (mut phone, mine) = devices();
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    let to_pc = Address::new(UID, 2);
    phone.build_session(&mut OsRng, &to_pc, &bundle, 1).unwrap();
    let (mut h, conn) = ready(&mine, &phone);

    // A photo: the bytes on the server are AES-GCM ciphertext; the key travels encrypted.
    let jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];
    let (stored, key) = media::encrypt(&mut OsRng, &jpeg);
    let bare = "https://photo.test/e2ee/p.jpg";
    h.http.serve_bytes(bare, 200, stored);
    let mut enc = |p: &[u8]| phone.encrypt(&to_pc, p).unwrap().envelope;
    let keyed = media::url_with_key(bare, &key);
    let href = media::with_key_param(&keyed, &enc(key.param_value().as_bytes()));
    let thumb = media::with_key_param(&keyed, &enc(key.param_value().as_bytes()));
    let photo = json!({"msgId": "71", "cliMsgId": "71", "uidFrom": PEER, "idTo": UID,
        "msgType": "chat.photo", "ts": "1800000000100", "cmd": 551, "paramsExt": {"platformType": 0},
        "content": {"href": href, "thumb": thumb, "title": "",
            "params": enc(br#"{"width":2,"height":1}"#), "description": ""}});
    let sticker = json!({"msgId": "72", "cliMsgId": "72", "uidFrom": PEER, "idTo": UID,
        "msgType": "chat.sticker", "ts": "1800000000200", "cmd": 551, "paramsExt": {"platformType": 0},
        "content": {"id": enc(&number_bytes(5)), "catId": enc(&number_bytes(6)), "type": enc(&number_bytes(7))}});
    let reply = json!({"msgId": "73", "cliMsgId": "73", "uidFrom": PEER, "idTo": UID,
        "msgType": "webchat", "ts": "1800000000300", "cmd": 551, "paramsExt": {"platformType": 0},
        "content": enc("đồng ý".as_bytes()),
        "quote": {"msg": enc("câu hỏi".as_bytes()), "fromD": enc(b"Me"), "globalMsgId": 70,
            "cliMsgId": 70, "ownerId": UID, "cliMsgType": 1, "ts": 1}});
    conn.push(551, 0, &json!({"msgs": [photo, sticker, reply]}));
    h.run_until("three messages", |s, _| {
        s.messages(&u3()).is_some_and(|w| w.len() >= 3)
    });
    let w = h.state.messages(&u3()).unwrap();
    let bodies: Vec<_> = w.iter().map(|m| m.body.clone()).collect();
    let zalor_model::MessageBody::Attachment(a) = &bodies[bodies.len() - 3] else {
        panic!("the photo: {:?}", bodies[bodies.len() - 3])
    };
    let preview = a.preview_url().unwrap().to_owned();
    assert!(preview.starts_with(bare) && preview.contains("e2esession="));
    assert!(matches!(
        &bodies[bodies.len() - 2],
        zalor_model::MessageBody::Sticker(s) if s.id == 5 && s.category == 6
    ));
    let zalor_model::MessageBody::RichText(r) = &bodies[bodies.len() - 1] else {
        panic!("the reply: {:?}", bodies[bodies.len() - 1])
    };
    assert_eq!(r.text, "đồng ý");
    assert_eq!(r.quote.as_ref().unwrap().text, "câu hỏi");
    // The picture is fetched without its key and decrypted.
    let command = h.state.request_media(&preview).expect("a fetch command");
    h.send(command);
    h.run_until("photo loaded", |s, _| {
        matches!(s.media(&preview), Some(zalor_model::Media::Loaded(_)))
    });
    assert!(h.http.downloads().iter().all(|u| !u.contains("e2esession")));
}

#[test]
fn stickers_and_replies_to_an_e2ee_peer_are_encrypted() {
    use zalo_client::api::e2ee::EncryptUserIds;
    let (mut phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, _conn) = ready(&mine, &phone);
    let sticker_url = url::<SendE2eeText>().replace("message/sms", "message/sticker");
    let quote_url = url::<SendE2eeText>().replace("message/sms", "message/quote");
    h.http
        .push_ok(&sticker_url, 200, &ok(&json!({"msgId": "910"})));
    // The scripted transport answers in order: the owner's global id before the reply.
    h.http
        .push_ok(&url::<EncryptUserIds>(), 200, &ok(&json!({PEER: "g-peer"})));
    h.http
        .push_ok(&quote_url, 200, &ok(&json!({"minGlobalMsgId": "911"})));

    let sticker = zalor_model::StickerInfo {
        id: 46_990,
        cate_id: 10_420,
        kind: 7,
        ..zalor_model::StickerInfo::default()
    };
    let command = h
        .state
        .send_sticker(
            &u3(),
            sticker,
            zalor_model::StickerSource::Panel,
            Timestamp(1_800_000_000_000),
        )
        .unwrap();
    h.send(command);
    let sent = h.requests_to(&sticker_url, 1);
    let list: Value =
        serde_json::from_str(params(&sent[0])["listParams"].as_str().unwrap()).unwrap();
    let e = &list[0];
    let from = Address::new(UID, 2);
    let num = |phone: &mut E2eeStore, k: &str| {
        let b = phone
            .decrypt(&mut OsRng, &from, e[k].as_str().unwrap(), 2)
            .unwrap();
        zalo_e2ee::content::number_from(&b).unwrap()
    };
    assert_eq!(num(&mut phone, "stickerId"), 46_990);
    assert_eq!(num(&mut phone, "cateId"), 10_420);
    assert_eq!(num(&mut phone, "type"), 7);

    let quote = zalor_model::Quote {
        msg: MsgId::new("60"),
        cli_msg_id: 2,
        owner: zalor_model::UserId::new(PEER),
        ts: Timestamp(1_700_000_000_060),
        msg_type: 1,
        text: "hi".into(),
        preview: "hi".into(),
        partial: None,
    };
    h.send(Command::SendRich {
        conv: u3(),
        local_id: zalor_model::LocalId(1_800_000_000_500),
        text: zalor_model::RichText {
            text: "trả lời".into(),
            ..zalor_model::RichText::default()
        },
        quote: Some(quote),
    });
    let sent = h.requests_to(&quote_url, 1);
    let list: Value =
        serde_json::from_str(params(&sent[0])["listParams"].as_str().unwrap()).unwrap();
    let e = &list[0];
    let text = |phone: &mut E2eeStore, k: &str| {
        String::from_utf8(
            phone
                .decrypt(&mut OsRng, &from, e[k].as_str().unwrap(), 3)
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(text(&mut phone, "message"), "trả lời");
    assert_eq!(text(&mut phone, "qmsg"), "hi");
    assert_eq!(text(&mut phone, "qmsgOwner"), "g-peer");
    assert_eq!(e["qmsgId"], "60");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one exchange with a member, end to end"
)]
fn group_sender_keys_messages_and_sends() {
    use zalo_client::api::GetGroupInfo;
    const MEMBER: &str = "u2";
    let (_, mine) = devices();
    let mut member = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    let to_pc = Address::new(UID, 2);
    member
        .build_session(&mut OsRng, &to_pc, &bundle, 1)
        .unwrap();
    let (mut h, mut conn) = ready(&mine, &member);

    // The member's sender key (561, pairwise encrypted), then a message with it (552).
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
    let done = answer(&h, &mut conn, 545, &json!({}));
    assert_eq!(done["info"][0]["cmd"], 561);
    h.run_until("the group's lock", |s, _| s.e2ee(&g1()).is_some());
    let text = member
        .group_encrypt(&mut OsRng, "g1", MEMBER, 0, "chào nhóm".as_bytes())
        .unwrap();
    conn.push(
        552,
        0,
        &json!({"groupMsgs": [{"msgId": "81", "cliMsgId": "81", "uidFrom": MEMBER, "idTo": "g1",
            "msgType": "webchat", "content": text, "ts": "1800000000400", "cmd": 552,
            "e2ee": "{\"version\":0,\"compat_version\":0}", "paramsExt": {"platformType": 0}}]}),
    );
    h.run_until("the group message", |s, _| {
        s.conversation(&g1())
            .and_then(|c| c.last_message.as_ref())
            .is_some_and(|p| p.text.contains("chào nhóm"))
    });

    // Our send: the member's device gets our key first (561), then one entry for the group.
    h.http.push_ok(
        &url::<GetGroupInfo>(),
        200,
        &ok(&json!({"gridInfoMap": {"g1": {"groupId": "g1", "memVerList": [format!("{UID}_0"), format!("{MEMBER}_0")]}}})),
    );
    let group_url = format!("{}/api/e2ee/pc/group/sms", host(DomainType::ChatE2eeGroup));
    h.http
        .push_ok(&group_url, 200, &ok(&json!({"msgId": "990"})));
    let command = h
        .state
        .send_text(&g1(), "trả lời nhóm", Timestamp(1_800_000_000_600))
        .unwrap();
    h.send(command);
    // Our own devices (none), then the member's.
    answer(&h, &mut conn, 541, &json!({"err": 0, "keys": []}));
    answer(
        &h,
        &mut conn,
        541,
        &json!({"err": 0, "keys": [{"uid": MEMBER, "err": 0, "keys": [bundle_item(&member)]}]}),
    );
    let key = answer(&h, &mut conn, 561, &json!({"err": 0}));
    assert_eq!(
        (key["tId"].as_str(), key["uidTo"].as_str()),
        (Some("g1"), Some(MEMBER))
    );
    assert_eq!(key["type"], 2, "the member already sent us theirs");
    let ours = member
        .decrypt(
            &mut OsRng,
            &to_pc,
            key["data"][0]["data"].as_str().unwrap(),
            3,
        )
        .unwrap();
    member.process_distribution("g1", UID, 2, &ours).unwrap();
    let sent = h.requests_to(&group_url, 1);
    let p = params(&sent[0]);
    assert_eq!(p["grid"], "g1");
    let plain = member
        .group_decrypt("g1", UID, 2, p["message"].as_str().unwrap())
        .unwrap();
    assert_eq!(plain, "trả lời nhóm".as_bytes());

    // A sticker goes encrypted too, never to the plain group endpoint.
    h.http.push_ok(
        &url::<GetGroupInfo>(),
        200,
        &ok(&json!({"gridInfoMap": {"g1": {"groupId": "g1", "memVerList": [format!("{UID}_0"), format!("{MEMBER}_0")]}}})),
    );
    let sticker_url = group_url.replace("/sms", "/sticker");
    h.http
        .push_ok(&sticker_url, 200, &ok(&json!({"msgId": "991"})));
    let command = h
        .state
        .send_sticker(
            &g1(),
            zalor_model::StickerInfo {
                id: 46_990,
                cate_id: 10_420,
                kind: 7,
                ..zalor_model::StickerInfo::default()
            },
            zalor_model::StickerSource::Panel,
            Timestamp(1_800_000_000_700),
        )
        .unwrap();
    h.send(command);
    // Devices are asked again: ours (there are none), then the member's.
    answer(&h, &mut conn, 541, &json!({"err": 0, "keys": []}));
    answer(
        &h,
        &mut conn,
        541,
        &json!({"err": 0, "keys": [{"uid": MEMBER, "err": 0, "keys": [bundle_item(&member)]}]}),
    );
    let sent = h.requests_to(&sticker_url, 1);
    let p = params(&sent[0]);
    assert_eq!(p["grid"], "g1");
    let id = member
        .group_decrypt("g1", UID, 2, p["stickerId"].as_str().unwrap())
        .unwrap();
    assert_eq!(zalo_e2ee::content::number_from(&id), Some(46_990));
}

/// The ratchet and sender keys cannot be kept: neither our sender key (561) nor the message
/// made with it leaves. Were the key still sent, the send would wait for its answer.
#[test]
fn no_sender_key_or_group_message_leaves_while_the_store_cannot_be_written() {
    use zalo_client::api::GetGroupInfo;
    let (mut h, mut conn) = locked_group();
    let lock = store_path(h.dir.path(), UID).with_extension("lock");
    let held = std::fs::File::options()
        .read(true)
        .write(true)
        .open(lock)
        .unwrap();
    held.lock().unwrap();
    h.http.push_ok(
        &url::<GetGroupInfo>(),
        200,
        &ok(&json!({"gridInfoMap": {"g1": {"groupId": "g1", "memVerList": [format!("{UID}_0"), "u2_0"]}}})),
    );
    let id = send_now(&mut h, &g1(), "nhóm");
    let member = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    answer(&h, &mut conn, 541, &json!({"err": 0, "keys": []}));
    answer(
        &h,
        &mut conn,
        541,
        &json!({"err": 0, "keys": [{"uid": "u2", "err": 0, "keys": [bundle_item(&member)]}]}),
    );
    assert_eq!(
        refused(&mut h, &g1(), id),
        zalor_ui::i18n::t("e2ee.setup_storage")
    );
    let group_url = format!("{}/api/e2ee/pc/group/sms", host(DomainType::ChatE2eeGroup));
    assert!(h.http.requests_to(&group_url).is_empty());
}

/// An E2EE group `g1` that member `u2` has sent its sender key to: the account's lock is on.
pub(super) fn locked_group() -> (Harness, ServerConn) {
    const MEMBER: &str = "u2";
    let (_, mine) = devices();
    let mut member = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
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
    (h, conn)
}

#[test]
fn leaving_an_e2ee_group_here_forgets_its_keys() {
    use zalo_client::api::group_admin::LeaveGroup;
    let (mut h, _conn) = locked_group();
    h.http.push_ok(&url::<LeaveGroup>(), 200, &ok(&json!({})));
    h.send(Command::GroupAdmin(zalor_model::AdminCommand::Leave {
        conv: g1(),
        silent: false,
    }));
    h.run_until("the lock is gone", |s, _| s.e2ee(&g1()).is_none());
}

#[test]
fn being_removed_from_an_e2ee_group_forgets_its_keys() {
    let (mut h, conn) = locked_group();
    // Another member leaving keeps the group E2EE (our sender key is replaced).
    super::group_control(
        &conn,
        "leave",
        &json!({"groupId": "g1", "updateMembers": [{"id": "u2", "dName": "Hai"}]}),
    );
    super::group_control(
        &conn,
        "remove_member",
        &json!({"groupId": "g1", "sourceId": "u9", "updateMembers": [{"id": UID, "dName": "Me"}]}),
    );
    h.run_until("the lock is gone", |s, _| s.e2ee(&g1()).is_none());
}

#[test]
fn forwards_into_an_e2ee_chat_go_encrypted_with_their_note() {
    use zalo_client::api::message_actions::{ForwardGroups, ForwardUsers};
    let (mut phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, conn) = ready(&mine, &phone);
    // A plain group message to forward.
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": "70", "cliMsgId": "1700000000001", "uidFrom": "u5", "idTo": "g1",
             "dName": "Năm", "msgType": "webchat", "content": "chuyển tiếp", "ts": "1800000000070"},
        ]}),
    );
    h.run_until("the message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("70")).is_some())
    });
    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": "930"})));
    h.http
        .push_ok(&url::<SendE2eeText>(), 200, &ok(&json!({"msgId": "931"})));
    h.send(Command::Forward {
        conv: g1(),
        msg: MsgId::new("70"),
        targets: vec![u3()],
        note: Some("xem nè".into()),
        drop_caption: false,
    });
    h.run_until("forwarded", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::Forwarded { sent, failed }
                if *sent == [u3()] && failed.is_empty())
        })
    });
    h.run_until("the rows", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("931")).is_some())
    });
    assert!(h.http.requests_to(&url::<ForwardUsers>()).is_empty());
    assert!(h.http.requests_to(&url::<ForwardGroups>()).is_empty());
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
    let sent = h.requests_to(&url::<SendE2eeText>(), 2);
    let texts: Vec<Vec<u8>> = sent
        .iter()
        .map(|r| {
            let list: Value =
                serde_json::from_str(params(r)["listParams"].as_str().unwrap()).unwrap();
            phone
                .decrypt(
                    &mut OsRng,
                    &Address::new(UID, 2),
                    list[0]["message"].as_str().unwrap(),
                    2,
                )
                .unwrap()
        })
        .collect();
    assert_eq!(texts, ["chuyển tiếp".as_bytes(), "xem nè".as_bytes()]);
}

#[test]
fn an_unsupported_device_offers_to_turn_encryption_off() {
    let (phone, mine) = devices();
    let (mut h, mut conn) = ready(&mine, &phone);
    conn.push(
        550,
        0,
        &json!({"err": -1, "uid": PEER, "ts": 1, "unsupports": [{"uid": PEER, "deviceId": 0}]}),
    );
    h.run_until("the question", |s, _| s.e2ee_offer() == Some(&u3()));
    let command = h.state.answer_e2ee_offer(true).unwrap();
    h.send(command);
    let sent = answer(&h, &mut conn, 580, &json!({"err": 0}));
    assert_eq!(sent["destId"], PEER);
    assert_eq!(sent["reason"], 2);
    assert_eq!(sent["id"], reg(&mine));
    assert_eq!(sent["deviceUids"], json!([{"uid": PEER, "deviceId": 0}]));
    assert_eq!(sent["forward"], 0);
    h.run_until("no lock", |s, _| s.e2ee(&u3()).is_none());
    // The user asked for it: no notice and nothing held.
    assert!(h.state.security_notice(&u3()).is_none());
}

#[test]
fn a_bank_card_is_not_sent_in_the_clear_to_an_e2ee_peer() {
    let (phone, mine) = devices();
    let (mut h, _conn) = ready(&mine, &phone);
    let at = Timestamp(1_800_000_000_000);
    let bank = h.state.send_bank_card(
        &u3(),
        zalor_model::BankCard {
            bin: "970436".into(),
            bank_name: "VCB".into(),
            account_number: "1".into(),
            holder: "A".into(),
        },
        at,
    );
    let before = h.http.requests().len();
    h.send(bank.unwrap());
    h.run_until("the refusal", |s, _| {
        s.messages(&u3()).is_some_and(|w| {
            w.iter()
                .any(|m| matches!(m.status, DeliveryStatus::Failed { .. }))
        })
    });
    assert!(
        h.http.requests()[before..]
            .iter()
            .all(|r| !r.url.as_str().contains("card") && !r.url.as_str().contains("forward")),
    );
}

/// Without keys the list of encrypted groups is not asked for: a group is known as encrypted
/// from what it sends (a sender key, a message), and stays known at the next start.
#[test]
fn a_computer_without_keys_remembers_the_groups_it_saw_encrypted() {
    let (mut h, mut conn) = restored_with(None);
    answer(&h, &mut conn, 563, &list_answer(7));
    h.run_until("the lock", |s, _| s.e2ee(&u3()).is_some());
    assert!(h.state.e2ee(&g1()).is_none());
    conn.push(
        561,
        0,
        &session_push(561, "7", "u2", 0, &json!({"tId": "g1", "data": "x"})),
    );
    h.run_until("the group's lock", |s, _| s.e2ee(&g1()).is_some());
    assert_eq!(
        h.state.e2ee(&g1()),
        Some(&E2eeStatus::NotReady(NOT_SET_UP.to_owned()))
    );
    assert!(h.http.requests_to(&url::<GetE2eeGroups>()).is_empty());
    let stored = E2eeStore::load(&store_path(h.dir.path(), UID)).unwrap();
    assert!(stored.is_group("g1"));
    drop(h);
    // The next start knows it before anything arrives.
    let (mut h, _conn) = restored_with(Some(&stored));
    h.run_until("the lock", |s, _| s.e2ee(&g1()).is_some());
}

/// Without keys there is no list of encrypted groups to wait for: a group counts as plain,
/// and its typed links get a preview, until something received from it says otherwise. That
/// is stored, so the next start knows it before anything arrives.
#[test]
fn a_group_gets_link_previews_until_it_is_seen_encrypted() {
    let (mut h, mut conn) = restored_with(None);
    answer(&h, &mut conn, 563, &list_answer(7));
    h.run_until("known", |s, _| s.may_look_up(&g1()));
    let typed = |h: &mut Harness, conv: ConvId| {
        h.state
            .link_text_changed(&conv, "https://example.test/x", true, false)
    };
    assert!(typed(&mut h, g1()).is_some(), "a preview is asked for");
    conn.push(
        561,
        0,
        &session_push(561, "7", "u2", 0, &json!({"tId": "g1", "data": "x"})),
    );
    h.run_until("the group's lock", |s, _| s.e2ee(&g1()).is_some());
    assert!(!h.state.may_look_up(&g1()));
    assert!(typed(&mut h, g1()).is_none(), "nothing is asked for");
    let stored = E2eeStore::load(&store_path(h.dir.path(), UID)).unwrap();
    drop(h);
    let (mut h, _conn) = restored_with(Some(&stored));
    h.run_until("the lock and the word on the rest", |s, seen| {
        s.e2ee(&g1()).is_some()
            && seen
                .iter()
                .any(|e| matches!(e, ClientEvent::E2eeListed { groups: true, .. }))
    });
    assert!(!h.state.may_look_up(&g1()));
    assert!(typed(&mut h, g1()).is_none());
    let allowed = h
        .seen
        .iter()
        .position(|e| matches!(e, ClientEvent::E2eeListed { groups: true, .. }));
    let locked = h
        .seen
        .iter()
        .position(|e| matches!(e, ClientEvent::E2eeStatus { conv, .. } if *conv == g1()));
    assert!(locked < allowed, "the stored lock is told first");
}

/// A computer with keys follows the server's list of groups, and until that has arrived a
/// group is not known to be plain.
#[test]
fn a_set_up_computer_waits_for_the_list_of_groups() {
    let (phone, mine) = devices();
    let (mut h, mut conn) = restored_with(Some(&mine));
    h.http
        .push_ok(&url::<GetE2eeGroups>(), 200, &ok(&json!({"groups": []})));
    let group = g1();
    assert!(!h.state.may_look_up(&group));
    answer(&h, &mut conn, 563, &list_answer(reg(&phone)));
    answer(
        &h,
        &mut conn,
        564,
        &json!({"err": 0, "keyId": reg(&mine), "submitTs": 1}),
    );
    h.run_until("the list of groups", |s, _| s.may_look_up(&group));
}
