//! A received message is not lost when the app stops between receiving and saving it: the
//! queue cursor is saved only afterwards (docs/re/delivery.md), and what the server then
//! sends again changes nothing. A kill is a harness dropped without its marks being called.

use std::sync::Arc;

use rand_core::OsRng;
use zalo_e2ee::{Address, E2eeStore, LocalIdentity, protocol};
use zalo_realtime::{MemoryQueueStore, QueueId, QueueStore};
use zalor_model::{SaveMark, Snapshot};

use super::*;
use crate::real::e2ee::store_path;

const MSG: QueueId = QueueId {
    cmd: 510,
    sub_cmd: 1,
};
const PEER: &str = "u3";

/// What one run leaves on disk.
#[derive(Default)]
struct Disk {
    queues: Arc<MemoryQueueStore>,
    cache: Option<Snapshot>,
    e2ee: Option<E2eeStore>,
    /// A folder where the store's lock goes: it cannot be opened.
    unlockable: bool,
}

/// A run over `disk`, online, keeping the save marks as the cache saver does.
fn run(disk: &Disk) -> (Harness, ServerConn) {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start_over(
        disk.queues.clone(),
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
            if let Some(store) = &disk.e2ee {
                store.save(&store_path(dir, UID)).unwrap();
            }
            if disk.unlockable {
                std::fs::create_dir_all(store_path(dir, UID).with_extension("lock")).unwrap();
            }
        },
    );
    h.state.keep_save_marks();
    if let Some(cache) = disk.cache.clone() {
        h.state.apply(ClientEvent::Restored(Box::new(cache)));
    }
    // The server's list, not only the cached one: it sets the unread counts when it arrives.
    h.run_until("the chat list", |s, seen| {
        s.conversations().len() == 2
            && seen
                .iter()
                .any(|e| matches!(e, ClientEvent::ConversationsLoaded(_)))
    });
    let conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    (h, conn)
}

fn text(id: &str, content: &str) -> Value {
    json!({"msgId": id, "cliMsgId": id, "uidFrom": PEER, "idTo": UID, "msgType": "webchat",
        "content": content, "ts": "1800000000100"})
}

/// A push of 1-1 messages and the queue cursor after them.
fn push_messages(conn: &ServerConn, msgs: &[Value], last: &str) {
    assert!(conn.push(
        501,
        0,
        &json!({"msgs": msgs, "queueStatus": {"510_1": {"ids": [], "lastId": last}}}),
    ));
}

/// The marks of the first frame whose message is `msg`, once both are there.
fn received(h: &mut Harness, msg: &str) -> Vec<SaveMark> {
    let msg = MsgId::new(msg);
    h.run_until("the message and its mark", |s, seen| {
        let at = seen.iter().position(|e| {
            matches!(e, ClientEvent::MessageReceived { message, .. }
                if message.server_id == msg)
        });
        s.messages(&u3()).is_some()
            && at.is_some_and(|at| {
                seen[at..]
                    .iter()
                    .any(|e| matches!(e, ClientEvent::SaveMark(_)))
            })
    });
    h.state.take_save_marks()
}

/// The next frame's mark.
fn next_mark(h: &mut Harness) -> Vec<SaveMark> {
    let from = h.seen.len();
    h.run_until("a mark", |_, seen| {
        seen[from..]
            .iter()
            .any(|e| matches!(e, ClientEvent::SaveMark(_)))
    });
    h.state.take_save_marks()
}

fn save(marks: &[SaveMark]) {
    for mark in marks {
        mark.0.on_disk();
        assert!(mark.0.saved());
    }
}

fn texts(h: &Harness) -> Vec<String> {
    h.state
        .messages(&u3())
        .map(|w| w.iter().map(|m| m.body.preview_text()).collect())
        .unwrap_or_default()
}

fn unread(h: &Harness) -> u32 {
    h.state.conversation(&u3()).unwrap().unread
}

#[test]
fn a_cursor_is_saved_only_after_the_message() {
    let disk = Disk::default();
    let (mut h, conn) = run(&disk);
    push_messages(&conn, &[text("71", "xin chào")], "900");
    let marks = received(&mut h, "71");
    assert_eq!(disk.queues.last_id(MSG), None, "received is not saved");
    save(&marks);
    assert_eq!(disk.queues.last_id(MSG).as_deref(), Some("900"));
}

/// A message whose parsing panics does not stop the backend: it is set aside as it came, the
/// user is told, and what follows arrives and is acknowledged.
#[test]
fn a_message_that_panics_while_read_is_set_aside() {
    let disk = Disk::default();
    let (mut h, conn) = run(&disk);
    push_messages(
        &conn,
        &[text("71", zalor_model::PANIC_SEAM), text("72", "hai")],
        "900",
    );
    save(&received(&mut h, "72"));
    assert_eq!(texts(&h), ["hai"]);
    assert_eq!(h.state.unshown(), Some((1, 0)));
    assert!(matches!(
        &h.state.take_rejected()[..],
        [zalor_model::Rejected::Unparsed { msg, raw, .. }]
            if msg.as_str() == "71" && raw.contains(zalor_model::PANIC_SEAM)
    ));
    assert_eq!(disk.queues.last_id(MSG).as_deref(), Some("900"));
}

/// A control event (a group change, a setting) that panics costs itself, not the backend.
#[test]
fn a_control_event_that_panics_does_not_stop_the_backend() {
    let disk = Disk::default();
    let (mut h, conn) = run(&disk);
    let data = json!({"groupId": "1", "seam": zalor_model::PANIC_SEAM});
    assert!(conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": "group", "act": "join", "data": data.to_string()}}]}),
    ));
    push_messages(&conn, &[text("73", "vẫn đây")], "901");
    save(&received(&mut h, "73"));
    assert_eq!(texts(&h), ["vẫn đây"]);
}

/// The connection line says "connecting" from the start of a sign-in, not after it.
#[test]
fn a_stored_session_says_connecting_before_anything_else() {
    let disk = Disk::default();
    let (h, _conn) = run(&disk);
    let connecting = h
        .seen
        .iter()
        .position(|e| matches!(e, ClientEvent::Connection(ConnectionState::Connecting)));
    let logged_in = h
        .seen
        .iter()
        .position(|e| matches!(e, ClientEvent::LoggedIn(_)));
    assert!(connecting.expect("said") < logged_in.expect("signed in"));
}

#[test]
fn a_kill_before_the_save_leaves_the_cursor_behind() {
    let disk = Disk::default();
    let (mut h, conn) = run(&disk);
    push_messages(&conn, &[text("71", "xin chào")], "900");
    drop(received(&mut h, "71"));
    drop((h, conn));
    assert_eq!(disk.queues.last_id(MSG), None);
}

/// Killed after the cache was written and before the cursor was: the message comes again.
#[test]
fn a_message_sent_again_is_shown_and_counted_once() {
    let mut disk = Disk::default();
    let (mut h, conn) = run(&disk);
    let before = unread(&h);
    push_messages(&conn, &[text("71", "một")], "900");
    drop(received(&mut h, "71"));
    assert_eq!(unread(&h), before + 1);
    disk.cache = h.state.snapshot(68);
    let count = unread(&h);
    drop((h, conn));

    let (mut h, conn) = run(&disk);
    let restored = unread(&h);
    push_messages(&conn, &[text("71", "một"), text("72", "hai")], "901");
    save(&received(&mut h, "72"));
    assert_eq!(texts(&h), ["một", "hai"]);
    assert_eq!(unread(&h), restored + 1, "was {count} before the restart");
    assert_eq!(disk.queues.last_id(MSG).as_deref(), Some("901"));
}

#[test]
fn a_reaction_sent_again_is_counted_once() {
    let mut disk = Disk::default();
    let reaction = json!({"reacts": [{"msgId": "555", "uidFrom": PEER, "idTo": UID,
        "content": {"rType": 5, "rIcon": "/-heart", "rCnt": 1, "rSource": 6,
            "rMsg": [{"gMsgID": "71", "cMsgID": "71", "msgType": 1}]},
        "ts": "1800000000200"}]});
    let total = |h: &Harness| {
        h.state
            .messages(&u3())
            .and_then(|w| w.by_server_id(&MsgId::new("71")))
            .map(|m| m.reactions.total())
    };
    let (mut h, conn) = run(&disk);
    push_messages(&conn, &[text("71", "một")], "900");
    drop(received(&mut h, "71"));
    assert!(conn.push(612, 0, &reaction));
    h.run_until("the reaction", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_server_id(&MsgId::new("71")))
            .is_some_and(|m| m.reactions.total() == 1)
    });
    disk.cache = h.state.snapshot(68);
    drop((h, conn));

    let (mut h, conn) = run(&disk);
    assert_eq!(total(&h), Some(1));
    assert!(conn.push(612, 0, &reaction));
    push_messages(&conn, &[text("72", "hai")], "901");
    save(&received(&mut h, "72"));
    assert_eq!(total(&h), Some(1));
}

/// This computer's key store, one encrypted message from the phone to it, and its envelope.
fn encrypted_message() -> (E2eeStore, Value, String) {
    let mut phone = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    let mut local = LocalIdentity::generate(&mut OsRng, 2, 0);
    local.registered = true;
    let mut mine = E2eeStore::with_identity(local);
    let to_pc = Address::new(UID, 2);
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    phone.build_session(&mut OsRng, &to_pc, &bundle, 1).unwrap();
    let init = phone
        .encrypt(&to_pc, protocol::init_plaintext(&[]).as_bytes())
        .unwrap();
    mine.decrypt(&mut OsRng, &Address::new(PEER, 0), &init.envelope, 2)
        .unwrap();
    let sealed = phone.encrypt(&to_pc, "bí mật".as_bytes()).unwrap();
    let mut message = text("61", &sealed.envelope);
    message["cmd"] = json!(501);
    message["paramsExt"] = json!({"platformType": 0});
    message["e2ee"] = json!(format!(
        r#"{{"version":0,"compat_version":0,"iid":{}}}"#,
        mine.local.as_ref().unwrap().registration_id
    ));
    (mine, message, sealed.envelope)
}

/// The plaintext the key store on disk still keeps for `envelope`.
fn kept(h: &Harness, envelope: &str) -> Option<Vec<u8>> {
    E2eeStore::load(&store_path(h.dir.path(), UID))
        .unwrap()
        .kept_plaintext(envelope)
}

/// The ratchet has moved and the message is not saved: the same envelope still reads.
#[test]
fn an_e2ee_message_sent_again_is_still_readable() {
    let (mine, message, envelope) = encrypted_message();
    let mut disk = Disk {
        e2ee: Some(mine),
        ..Disk::default()
    };
    let (mut h, conn) = run(&disk);
    push_messages(&conn, std::slice::from_ref(&message), "900");
    let marks = received(&mut h, "61");
    assert_eq!(texts(&h), ["bí mật"]);
    // Killed here: the ratchet state is on disk, the message is not.
    let path = store_path(h.dir.path(), UID);
    disk.e2ee = Some(E2eeStore::load(&path).unwrap());
    drop(marks);
    drop((h, conn));
    assert_eq!(disk.queues.last_id(MSG), None);

    let (mut h, conn) = run(&disk);
    push_messages(&conn, std::slice::from_ref(&message), "900");
    let marks = received(&mut h, "61");
    assert_eq!(texts(&h), ["bí mật"]);
    // Once it is saved, the kept plaintext goes.
    save(&marks);
    assert_eq!(kept(&h, &envelope), None);
}

/// At exit the session is gone before the saver's last write: the plaintext still goes.
#[test]
fn plaintexts_are_removed_by_the_last_save_at_exit() {
    let (mine, message, envelope) = encrypted_message();
    let disk = Disk {
        e2ee: Some(mine),
        ..Disk::default()
    };
    let (mut h, conn) = run(&disk);
    push_messages(&conn, std::slice::from_ref(&message), "900");
    let marks = received(&mut h, "61");
    assert!(kept(&h, &envelope).is_some());
    h.send(Command::Shutdown);
    h.client.take().unwrap().join(Duration::from_secs(5));
    save(&marks);
    assert_eq!(kept(&h, &envelope), None);
    assert_eq!(disk.queues.last_id(MSG).as_deref(), Some("900"));
}

/// The key store cannot be written: the server is not told until it can.
#[test]
fn a_cursor_waits_for_the_key_store() {
    let (mine, message, envelope) = encrypted_message();
    let disk = Disk {
        e2ee: Some(mine),
        ..Disk::default()
    };
    let (mut h, conn) = run(&disk);
    let path = store_path(h.dir.path(), UID);
    // A folder where the store goes.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    push_messages(&conn, std::slice::from_ref(&message), "900");
    let marks = received(&mut h, "61");
    for mark in &marks {
        mark.0.on_disk();
        assert!(!mark.0.saved());
    }
    assert_eq!(disk.queues.last_id(MSG), None);
    std::fs::remove_dir(&path).unwrap();
    for mark in &marks {
        assert!(mark.0.saved());
    }
    assert_eq!(disk.queues.last_id(MSG).as_deref(), Some("900"));
    assert_eq!(kept(&h, &envelope), None);
}

/// The lock of the key store, held as a stuck second process would.
fn hold_store(h: &Harness) -> std::fs::File {
    let path = store_path(h.dir.path(), UID).with_extension("lock");
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    file.lock().unwrap();
    file
}

/// Another process wrote the store while this one could not: what this one read is dropped for
/// that, so the server is not told, and sends it again after a restart.
#[test]
fn a_message_whose_key_state_was_dropped_is_never_acknowledged() {
    use std::io::Write as _;
    let (mine, message, _) = encrypted_message();
    let disk = Disk {
        e2ee: Some(mine),
        ..Disk::default()
    };
    let (mut h, conn) = run(&disk);
    let mut held = hold_store(&h);
    push_messages(&conn, std::slice::from_ref(&message), "900");
    let marks = received(&mut h, "61");
    for mark in &marks {
        mark.0.on_disk();
        assert!(!mark.0.saved(), "held: it waits");
    }
    // The other process's write: a new stamp. Then it lets go.
    held.write_all(&[7; 8]).unwrap();
    drop(held);
    for mark in &marks {
        assert!(mark.0.saved(), "given up, not tried for ever");
    }
    assert_eq!(disk.queues.last_id(MSG), None);
}

/// The store was never opened, so there are no keys to read a message with: it stays on the
/// server.
#[test]
fn an_encrypted_message_to_a_store_that_is_not_open_is_never_acknowledged() {
    let (mine, message, _) = encrypted_message();
    let disk = Disk {
        e2ee: Some(mine),
        unlockable: true,
        ..Disk::default()
    };
    let (mut h, conn) = run(&disk);
    push_messages(&conn, std::slice::from_ref(&message), "900");
    let marks = received(&mut h, "61");
    for mark in &marks {
        mark.0.on_disk();
        mark.0.saved();
    }
    assert_eq!(disk.queues.last_id(MSG), None);
}

/// A sender key or a session init that arrives then is not read either: the queue's position
/// must not move past it.
#[test]
fn a_session_item_to_a_store_that_is_not_open_holds_the_cursor() {
    let disk = Disk {
        e2ee: Some(encrypted_message().0),
        unlockable: true,
        ..Disk::default()
    };
    let (mut h, conn) = run(&disk);
    let extra = json!({"tId": "g1", "type": 2, "data": "x"});
    assert!(conn.push(
        561,
        0,
        &super::e2ee::session_push(561, "5", "u2", 0, &extra)
    ));
    push_messages(&conn, &[text("71", "một")], "900");
    for mark in &received(&mut h, "71") {
        mark.0.on_disk();
        mark.0.saved();
    }
    assert_eq!(disk.queues.last_id(MSG), None);
}

#[test]
fn signing_out_removes_the_kept_plaintexts() {
    let (mine, message, envelope) = encrypted_message();
    let disk = Disk {
        e2ee: Some(mine),
        ..Disk::default()
    };
    let (mut h, conn) = run(&disk);
    push_messages(&conn, std::slice::from_ref(&message), "900");
    let _marks = received(&mut h, "61");
    assert!(kept(&h, &envelope).is_some());
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    // The removal follows the event; the client ends when it is done.
    h.send(Command::Shutdown);
    h.client.take().unwrap().join(Duration::from_secs(5));
    assert_eq!(kept(&h, &envelope), None);
}

#[test]
fn nothing_is_acknowledged_after_sign_out() {
    let disk = Disk::default();
    let (mut h, conn) = run(&disk);
    push_messages(&conn, &[text("71", "một")], "900");
    let marks = received(&mut h, "71");
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    for mark in &marks {
        mark.0.on_disk();
        mark.0.saved();
    }
    assert_eq!(disk.queues.last_id(MSG), None);
}

/// The app closes: the saver's last write still acknowledges what it saved.
#[test]
fn what_is_saved_while_closing_is_acknowledged() {
    let disk = Disk::default();
    let (mut h, conn) = run(&disk);
    push_messages(&conn, &[text("71", "một")], "900");
    let marks = received(&mut h, "71");
    drop((h, conn));
    save(&marks);
    assert_eq!(disk.queues.last_id(MSG).as_deref(), Some("900"));
}

/// The phone's session init is handled by a task of its own: the cursor of its frame, and of
/// every later one, waits for it.
#[test]
fn a_cursor_waits_for_the_session_item_of_its_frame() {
    let mut phone = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    let mut local = LocalIdentity::generate(&mut OsRng, 2, 0);
    local.registered = true;
    let mine = E2eeStore::with_identity(local);
    let to_pc = Address::new(UID, 2);
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    phone.build_session(&mut OsRng, &to_pc, &bundle, 1).unwrap();
    let init = phone
        .encrypt(&to_pc, protocol::init_plaintext(&[]).as_bytes())
        .unwrap();
    let disk = Disk {
        e2ee: Some(mine),
        ..Disk::default()
    };
    let (mut h, conn) = run(&disk);
    // The job sends requests that nothing here answers, so it stays running.
    assert!(conn.push(
        544,
        1,
        &json!({"eesession": [{"cmd": 543, "subCmd": 0, "msgId": "9001", "sessionData": {
            "uidFrom": PEER, "uidTo": UID, "reqServerTs": "1800000000000", "forwardTs": "1",
            "data": init.envelope, "deviceId": 0, "msgId": "9001", "type": 1}}],
            "queueStatus": {"510_1": {"ids": [], "lastId": "800"}}}),
    ));
    let session = next_mark(&mut h);
    push_messages(&conn, &[text("71", "một")], "900");
    let message = received(&mut h, "71");
    for mark in session.iter().chain(&message) {
        mark.0.on_disk();
    }
    assert!(!session[0].0.saved(), "the item is still being handled");
    assert_eq!(disk.queues.last_id(MSG), None);
}

fn push_group(conn: &ServerConn, msg: &Value, last: &str) {
    assert!(conn.push(
        521,
        0,
        &json!({"groupMsgs": [msg], "queueStatus": {"511_1": {"ids": [], "lastId": last}}}),
    ));
}

fn group_text(id: &str, content: &str) -> Value {
    json!({"msgId": id, "cliMsgId": id, "uidFrom": "u2", "idTo": "g1", "dName": "Bình",
        "msgType": "webchat", "content": content, "ts": "1800000000100"})
}

/// "Delivered" may not have gone out before a kill, so it is said again (the server takes it
/// twice, as from Zalo PC, which pulls the same way).
#[test]
fn a_group_message_pulled_again_is_reported_delivered_again() {
    let mut disk = Disk::default();
    let (mut h, conn) = run(&disk);
    push_group(&conn, &group_text("81", "một"), "900");
    h.requests_to(&url::<GroupDelivered>(), 1);
    h.run_until("the message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("81")).is_some())
    });
    disk.cache = h.state.snapshot(68);
    drop((h, conn));

    let (h, conn) = run(&disk);
    push_group(&conn, &group_text("81", "một"), "900");
    assert_eq!(h.requests_to(&url::<GroupDelivered>(), 1).len(), 1);
}

#[test]
fn a_disappeared_message_pulled_again_is_not_news() {
    let disk = Disk::default();
    let (mut h, conn) = run(&disk);
    let before = unread(&h);
    let mut gone = text("71", "bí mật");
    gone["ts"] = json!("1700000000100");
    gone["ttl"] = json!(60_000);
    push_messages(&conn, &[gone, text("72", "hai")], "900");
    drop(received(&mut h, "72"));
    assert_eq!(texts(&h), ["hai"]);
    assert_eq!(unread(&h), before + 1);
}

#[test]
fn a_recall_that_comes_before_its_message_still_applies() {
    let disk = Disk::default();
    let (mut h, conn) = run(&disk);
    let recall = json!({"msgId": "73", "cliMsgId": "73", "uidFrom": PEER, "idTo": UID,
        "msgType": "chat.undo", "ts": "1800000000200",
        "content": {"deleteMsg": 1, "globalMsgId": "71", "cliMsgId": "71"}});
    push_messages(&conn, &[recall], "899");
    push_messages(&conn, &[text("71", "xin chào")], "900");
    drop(received(&mut h, "71"));
    let window = h.state.messages(&u3()).unwrap();
    let body = &window.by_server_id(&MsgId::new("71")).unwrap().body;
    assert_eq!(*body, zalor_model::MessageBody::Recalled);
}

#[test]
fn a_group_event_pulled_again_is_one_line() {
    let (mut h, conn) = restored();
    let data = json!({"groupId": "g1", "creatorId": "u5", "sourceId": "u3",
        "updateMembers": [{"id": "u3", "dName": "Ba"}]});
    super::reactions::group_control(&conn, "join", &data);
    super::reactions::group_control(&conn, "join", &data);
    push_group(&conn, &group_text("81", "sau đó"), "900");
    h.run_until("both", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("81")).is_some())
    });
    let lines = h
        .state
        .messages(&g1())
        .unwrap()
        .iter()
        .filter(|m| matches!(m.body, zalor_model::MessageBody::Notice(_)))
        .count();
    assert_eq!(lines, 1);
}
