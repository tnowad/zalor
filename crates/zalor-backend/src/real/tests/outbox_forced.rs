//! The queue of unsent messages with the order of things forced: held answers, a fake server's
//! pushes, a dropped connection, a disk that cannot be written and a second process.

use std::fs;

use rand_core::OsRng;
use zalo_client::api::e2ee::SendE2eeText;
use zalo_client::api::unverified::SendText;
use zalo_client::http::TransportError;
use zalo_e2ee::Address;
use zalor_model::outbox::{OutboxCommand, OutboxState};
use zalor_model::{
    AttachCommand, ContactsCommand, LocalId, MediaSource, OutgoingItem, Quote, UserId,
};

use super::e2ee::{PEER, devices, ready, send_now};
use super::e2ee_media::{name_uploads, uploads};
use super::outbox::{acks, item, offline, online, say, sent, states};
use super::*;
use crate::real::stores::outbox_store::{self as store, Payload, Saved};

fn echo(id: LocalId, msg: &str, text: &str) -> Value {
    json!({"msgs": [{"msgId": msg, "cliMsgId": id.0.to_string(), "uidFrom": "0",
        "idTo": "u3", "msgType": "webchat", "content": text, "ts": "1700000000000"}]})
}

/// The echo of a message being sent, a message the phone sends at that moment, and only then
/// the send's answer: the message has its one line at every step, and is told as arrived before
/// the queue lets go of it.
#[test]
fn an_echo_before_the_answer_keeps_one_line_and_is_told_first() {
    for group in [false, true] {
        let conv = if group { g1() } else { u3() };
        let (path, to) = if group {
            (url::<SendGroupText>(), "g1")
        } else {
            (url::<SendText>(), "u3")
        };
        let mut h = offline(|_| {}, |_| {});
        let server = online(&mut h);
        let answer = h.http.hold(&path);
        h.http.push_err(&path, TransportError::Timeout);
        let id = say(&mut h, &conv, "chào");
        h.requests_to(&path, 1);
        h.run_until("queued", |s, _| s.outbox().iter().any(|e| e.has(id)));
        let from = h.seen.len();
        let push = |msg: &str, client: u64, text: &str| {
            let message = json!({"msgId": msg, "cliMsgId": client.to_string(), "uidFrom": "0",
                "idTo": to, "msgType": "webchat", "content": text, "ts": "1700000000000"});
            let (cmd, list) = if group {
                (521, "groupMsgs")
            } else {
                (501, "msgs")
            };
            assert!(server.push(cmd, 0, &json!({ (list): [message] })));
        };
        push("951", 5, "từ điện thoại");
        push("950", id.0, "chào");
        let lines = |s: &State| {
            s.messages(&conv)
                .map_or(0, |w| w.iter().filter(|m| m.local_id == Some(id)).count())
        };
        h.run_until("both of them", |s, _| {
            assert_eq!(lines(s), 1, "{conv}");
            s.outbox().is_empty()
                && s.messages(&conv).is_some_and(|w| {
                    ["950", "951"]
                        .iter()
                        .all(|msg| w.by_server_id(&MsgId::new(*msg)).is_some())
                })
        });
        told_before_let_go(&h.seen[from..], &conv, id);
        answer.send(()).unwrap();
        // The fake server's answers are one queue: the next is put in only once this send
        // has taken its own.
        answered(&mut h, id);
        h.http.push_ok(&path, 200, &ok(&json!({"msgId": "952"})));
        say(&mut h, &conv, "sau");
        h.run_until("the next, after the failed answer", |s, _| {
            assert_eq!(lines(s), 1, "{conv}");
            s.messages(&conv)
                .is_some_and(|w| w.by_server_id(&MsgId::new("952")).is_some())
        });
        assert_eq!(h.status(&conv, "950"), Some(DeliveryStatus::Sent));
    }
}

/// Until the send of `id` has heard how it ended.
fn answered(h: &mut Harness, id: LocalId) {
    h.run_until("the answer", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::SendAcked { local_id, .. }
                | ClientEvent::SendFailed { local_id, .. } if *local_id == id)
        })
    });
}

/// The message is told as arrived before an announced queue no longer has it.
fn told_before_let_go(seen: &[ClientEvent], conv: &ConvId, id: LocalId) {
    let told = seen.iter().position(|e| {
        matches!(e, ClientEvent::MessageReceived { message, .. } if message.local_id == Some(id))
            || matches!(e, ClientEvent::SendAcked { local_id, .. } if *local_id == id)
    });
    let let_go = seen.iter().position(
        |e| matches!(e, ClientEvent::Outbox(entries) if !entries.iter().any(|e| e.has(id))),
    );
    assert!(told.is_some(), "{conv}");
    assert!(told < let_go, "{conv}: told {told:?}, let go {let_go:?}");
}

/// The line of `id` in `conv` is there once and is not shown as failed, and the queue does not
/// show it as failed or unconfirmed either.
fn not_failed(s: &State, conv: &ConvId, id: LocalId) {
    let lines: Vec<_> = s.messages(conv).map_or_else(Vec::new, |w| {
        w.iter().filter(|m| m.local_id == Some(id)).collect()
    });
    assert_eq!(lines.len(), 1, "{conv}");
    assert!(
        !matches!(lines[0].status, DeliveryStatus::Failed { .. }),
        "{conv}: {:?}",
        lines[0].status
    );
    let entry = s.outbox().iter().find(|e| e.has(id));
    assert!(
        entry.is_none_or(|e| matches!(e.state, OutboxState::Sending | OutboxState::Waiting)),
        "{conv}: {entry:?}"
    );
}

/// Until the line of `id` is sent and out of the queue, never failed on the way; then the
/// answer of its send, which is lost, changes nothing.
fn stays_sent_after_its_lost_answer(
    h: &mut Harness,
    conv: &ConvId,
    id: LocalId,
    answer: tokio::sync::oneshot::Sender<()>,
) {
    h.run_until("queued", |s, _| s.outbox().iter().any(|e| e.has(id)));
    let from = h.seen.len();
    h.run_until("sent", |s, _| {
        not_failed(s, conv, id);
        s.outbox().is_empty()
            && s.messages(conv)
                .and_then(|w| w.by_local_id(id))
                .is_some_and(|m| m.status == DeliveryStatus::Sent)
    });
    told_before_let_go(&h.seen[from..], conv, id);
    answer.send(()).unwrap();
    // The failure is told after the send's last request: seen once the next message's is.
    h.run_until("the failure of the answer", |s, seen| {
        not_failed(s, conv, id);
        seen.iter()
            .any(|e| matches!(e, ClientEvent::SendFailed { local_id, .. } if *local_id == id))
    });
}

#[test]
fn a_file_that_arrived_is_never_shown_as_failed() {
    for group in [false, true] {
        let conv = if group { g1() } else { u3() };
        let (domain, to) = if group {
            ("group", "g1")
        } else {
            ("message", "u3")
        };
        let mut h = offline(|_| {}, |_| {});
        let mut server = online(&mut h);
        uploads(&h);
        let path = format!("{}/api/{domain}/asyncfile/msg", host(DomainType::File));
        let answer = h.http.hold(&path);
        h.http.push_err(&path, TransportError::Timeout);
        let command = h
            .state
            .send_files(
                &conv,
                vec![(
                    MediaSource::Bytes {
                        data: b"abc".to_vec().into(),
                        name: "a.txt".to_owned(),
                    },
                    3,
                )],
                Timestamp(1_800_000_000_000),
            )
            .unwrap();
        let Command::Attach(AttachCommand::SendFiles { ref items, .. }) = command else {
            panic!("{command:?}")
        };
        let id = items[0].local_id;
        h.send(command);
        let upload = format!("{}/api/{domain}/asyncfile/upload", host(DomainType::File));
        h.requests_to(&upload, 1);
        name_uploads(&h, &mut server, &mut 0);
        h.requests_to(&path, 1);
        let message = json!({"msgId": "950", "cliMsgId": id.0.to_string(), "uidFrom": "0",
            "idTo": to, "msgType": "share.file", "ts": "1700000000000",
            "content": {"title": "a.txt", "href": "https://f.zdn.vn/1",
                "params": "{\"fileSize\":\"3\"}"}});
        let (cmd, list) = if group {
            (521, "groupMsgs")
        } else {
            (501, "msgs")
        };
        assert!(server.push(cmd, 0, &json!({ (list): [message] })));
        stays_sent_after_its_lost_answer(&mut h, &conv, id, answer);
    }
}

/// What this computer sends encrypted comes back to it unreadable and is not shown: it still
/// settles the send.
#[test]
fn an_encrypted_message_that_arrived_is_never_shown_as_failed() {
    for file in [false, true] {
        let (phone, mut mine) = devices();
        let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
        mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
            .unwrap();
        let (mut h, mut server) = ready(&mine, &phone);
        uploads(&h);
        let path = if file {
            format!("{}/api/e2ee/pc/message", host(DomainType::ChatE2ee))
        } else {
            url::<SendE2eeText>()
        };
        let answer = h.http.hold(&path);
        h.http.push_err(&path, TransportError::Timeout);
        let id = if file {
            let source = MediaSource::Bytes {
                data: b"abc".to_vec().into(),
                name: "a.txt".to_owned(),
            };
            let now = Timestamp(1_800_000_000_000);
            let command = h.state.send_files(&u3(), vec![(source, 3)], now).unwrap();
            let Command::Attach(AttachCommand::SendFiles { ref items, .. }) = command else {
                panic!("{command:?}")
            };
            let id = items[0].local_id;
            h.send(command);
            let upload = format!("{}/api/message/asyncfile/upload", host(DomainType::File));
            h.requests_to(&upload, 1);
            name_uploads(&h, &mut server, &mut 0);
            id
        } else {
            send_now(&mut h, &u3(), "bí mật")
        };
        h.requests_to(&path, 1);
        let own = json!({"msgId": "950", "cliMsgId": id.0.to_string(), "uidFrom": "0",
            "idTo": PEER, "msgType": "webchat", "content": "unreadable here",
            "ts": "1800000000100", "cmd": 551, "e2ee": "{\"version\":0}",
            "paramsExt": {"platformType": 2}});
        assert!(server.push(551, 0, &json!({"msgs": [own]})));
        stays_sent_after_its_lost_answer(&mut h, &u3(), id, answer);
    }
}

/// An encrypted 1-1 text to `u3` whose send's answer is held, to be lost.
fn encrypted_under_way() -> (
    Harness,
    ServerConn,
    LocalId,
    tokio::sync::oneshot::Sender<()>,
) {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, server) = ready(&mine, &phone);
    let answer = h.http.hold(&url::<SendE2eeText>());
    h.http
        .push_err(&url::<SendE2eeText>(), TransportError::Timeout);
    let id = send_now(&mut h, &u3(), "bí mật");
    h.requests_to(&url::<SendE2eeText>(), 1);
    (h, server, id, answer)
}

/// What the server sends this computer of its own encrypted message to `to`.
fn own_echo(id: LocalId, to: &str, ts: u64) -> Value {
    json!({"msgs": [{"msgId": "950", "cliMsgId": id.0.to_string(), "uidFrom": "0",
        "idTo": to, "msgType": "webchat", "content": "unreadable here", "ts": ts.to_string(),
        "cmd": 551, "e2ee": "{\"version\":0}", "paramsExt": {"platformType": 2}}]})
}

fn from_peer(msg: &str, ts: u64) -> Value {
    json!({"msgs": [{"msgId": msg, "cliMsgId": msg, "uidFrom": PEER, "idTo": UID,
        "msgType": "webchat", "content": msg, "ts": ts.to_string()}]})
}

fn shown(h: &mut Harness, msg: &str) {
    h.run_until("the message", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new(msg)).is_some())
    });
}

#[test]
fn an_echo_in_another_chat_with_the_same_id_settles_nothing() {
    let (mut h, server, id, _answer) = encrypted_under_way();
    assert!(server.push(551, 0, &own_echo(id, "u2", 1_800_000_000_000)));
    // Taken in turn: the echo is done once this one is shown.
    assert!(server.push(501, 0, &from_peer("951", 1_800_000_060_000)));
    shown(&mut h, "951");
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::SendAcked { .. }))
    );
    assert!(h.state.outbox().iter().any(|e| e.has(id)));
}

#[test]
fn a_late_echo_leaves_the_message_at_its_own_time() {
    let (mut h, server, id, answer) = encrypted_under_way();
    assert!(server.push(501, 0, &from_peer("951", 1_800_000_060_000)));
    assert!(server.push(501, 0, &from_peer("952", 1_800_000_600_000)));
    shown(&mut h, "952");
    answer.send(()).unwrap();
    h.run_until("the lost answer", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::SendFailed { .. }))
    });
    assert!(server.push(551, 0, &own_echo(id, PEER, 1_800_000_090_000)));
    h.run_until("settled", |s, _| s.outbox().is_empty());
    h.run_until("sent", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(id))
            .is_some_and(|m| m.status == DeliveryStatus::Sent)
    });
    let window = h.state.messages(&u3()).unwrap();
    let order: Vec<_> = window.iter().map(|m| (m.local_id, m.ts)).collect();
    assert_eq!(
        order,
        [
            (None, Timestamp(1_800_000_060_000)),
            (Some(id), Timestamp(1_800_000_090_000)),
            (None, Timestamp(1_800_000_600_000)),
        ]
    );
}

fn waiting(h: &Harness, what: &str) -> usize {
    h.state
        .outbox()
        .iter()
        .filter(|e| e.conv.as_str() == what)
        .count()
}

#[test]
fn the_echo_before_the_answer_settles_it_whatever_the_answer_says() {
    for lost in [false, true] {
        let mut h = offline(|_| {}, |_| {});
        let conn = online(&mut h);
        let answer = h.http.hold(&url::<SendText>());
        if lost {
            h.http.push_err(&url::<SendText>(), TransportError::Timeout);
        } else {
            h.http
                .push_ok(&url::<SendText>(), 200, &ok(&json!({"msgId": "950"})));
        }
        let id = say(&mut h, &u3(), "chào");
        h.requests_to(&url::<SendText>(), 1);
        assert!(conn.push(501, 0, &echo(id, "950", "chào")));
        h.run_until("the echo", |s, _| s.outbox().is_empty());
        answer.send(()).unwrap();
        answered(&mut h, id);
        h.http
            .push_ok(&url::<SendText>(), 200, &ok(&json!({"msgId": "951"})));
        say(&mut h, &u3(), "sau");
        h.run_until("the next", |s, _| {
            // The next one's answer can be heard before the echo's message is told.
            s.outbox().is_empty()
                && s.messages(&u3()).is_some_and(|w| {
                    ["950", "951"]
                        .iter()
                        .all(|id| w.by_server_id(&MsgId::new(*id)).is_some())
                })
        });
        assert_eq!(h.status(&u3(), "950"), Some(DeliveryStatus::Sent), "{lost}");
        assert_eq!(sent(&h), ["chào", "sau"]);
    }
}

#[test]
fn after_a_restart_the_echo_settles_a_send_that_was_running() {
    let items = [item("u:u3", 4, "đang gửi", Saved::Sending)];
    let mut h = offline(|root| store::save_ok(root, UID, &items), |_| {});
    h.run_until("the queue", |s, _| s.outbox().len() == 1);
    let conn = online(&mut h);
    assert!(conn.push(501, 0, &echo(LocalId(4), "950", "đang gửi")));
    h.run_until("settled", |s, _| s.outbox().is_empty());
    assert!(sent(&h).is_empty());
}

#[test]
fn the_same_text_twice_arrives_twice() {
    let mut h = offline(|_| {}, acks);
    let first = say(&mut h, &u3(), "ừ");
    let second = say(&mut h, &u3(), "ừ");
    assert_ne!(first, second);
    let _conn = online(&mut h);
    h.run_until("both", |s, _| {
        s.outbox().is_empty()
            && s.messages(&u3())
                .is_some_and(|w| w.iter().all(|m| m.server_id.is_some()))
    });
    assert_eq!(sent(&h), ["ừ", "ừ"]);
    let requests = h.requests_to(&url::<SendText>(), 2);
    assert_ne!(
        params(&requests[0])["clientId"],
        params(&requests[1])["clientId"]
    );
}

#[test]
fn what_cannot_be_written_to_disk_is_not_sent_until_it_can() {
    let mut h = offline(
        |root| {
            // In the way of the temporary file every write goes through.
            fs::create_dir_all(root.join(store::DIR).join(format!("{UID}.json.tmp"))).unwrap();
        },
        acks,
    );
    let _conn = online(&mut h);
    say(&mut h, &u3(), "chưa ghi");
    h.run_until("two tries given up", |_, seen| {
        let back = |e: &&ClientEvent| {
            matches!(e, ClientEvent::Outbox(q) if q.iter().any(|e| e.state == OutboxState::Sending))
        };
        seen.iter().filter(back).count() >= 2
    });
    assert!(sent(&h).is_empty());
    fs::remove_dir(
        h.dir
            .path()
            .join(store::DIR)
            .join(format!("{UID}.json.tmp")),
    )
    .unwrap();
    h.run_until("sent", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&h), ["chưa ghi"]);
}

#[test]
fn a_second_process_neither_sends_nor_overwrites_the_stored_queue() {
    let items = [item("u:u3", 1, "của tiến trình kia", Saved::Waiting)];
    let other = std::sync::Mutex::new(None);
    let mut h = offline(
        |root| {
            store::save_ok(root, UID, &items);
            let file = fs::File::create(store::lock_path(root, UID).unwrap()).unwrap();
            file.try_lock().unwrap();
            *other.lock().unwrap() = Some(file);
        },
        acks,
    );
    let _conn = online(&mut h);
    say(&mut h, &u3(), "mới");
    h.run_until("sent", |s, _| {
        s.outbox().is_empty()
            && s.messages(&u3())
                .is_some_and(|w| w.iter().any(|m| m.server_id.is_some()))
    });
    assert_eq!(sent(&h), ["mới"]);
    let kept = store::load(h.dir.path(), UID);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].state, Saved::Waiting);
}

#[test]
fn a_clock_set_back_does_not_make_an_old_message_fresh() {
    let mut old = item("u:u3", 1, "cũ", Saved::Waiting);
    old.waiting_since += 60 * 60 * 1000;
    let mut h = offline(|root| store::save_ok(root, UID, &[old]), acks);
    let _conn = online(&mut h);
    h.run_until("held", |s, _| states(s) == [OutboxState::Held]);
    assert!(sent(&h).is_empty());
}

#[test]
fn a_refusal_in_the_backlog_stops_it() {
    let mut h = offline(
        |_| {},
        |http| {
            http.route(&url::<SendText>(), |_| {
                Ok(reply(super::reactions::api_error(221)))
            });
        },
    );
    say(&mut h, &u3(), "một");
    say(&mut h, &u3(), "hai");
    say(&mut h, &g1(), "ba");
    h.run_until("queued", |s, _| s.outbox_queued() == 3);
    let _conn = online(&mut h);
    h.run_until("stopped", |s, _| {
        matches!(
            states(s).as_slice(),
            [OutboxState::Failed(_), OutboxState::Held, OutboxState::Held]
        )
    });
    assert_eq!(sent(&h), ["một"]);
}

#[test]
fn the_user_stops_the_backlog_and_what_is_on_its_way_ends() {
    let mut h = offline(|_| {}, acks);
    say(&mut h, &u3(), "một");
    say(&mut h, &u3(), "hai");
    h.run_until("queued", |s, _| s.outbox_queued() == 2);
    let answer = h.http.hold(&url::<SendText>());
    let _conn = online(&mut h);
    h.requests_to(&url::<SendText>(), 1);
    h.run_until("on its way", |s, _| {
        states(s) == [OutboxState::Sending, OutboxState::Waiting]
    });
    let stop = h.state.hold_queued().expect("something waits");
    h.send(stop);
    h.run_until("held", |s, _| {
        states(s) == [OutboxState::Sending, OutboxState::Held]
    });
    answer.send(()).unwrap();
    h.run_until("the first one done", |s, _| {
        states(s) == [OutboxState::Held]
    });
    assert_eq!(sent(&h), ["một"]);
}

#[test]
fn a_connection_lost_in_the_backlog_repeats_nothing() {
    let mut h = offline(|_| {}, acks);
    for text in ["một", "hai", "ba"] {
        say(&mut h, &u3(), text);
    }
    h.run_until("queued", |s, _| s.outbox_queued() == 3);
    let answer = h.http.hold(&url::<SendText>());
    let conn = online(&mut h);
    h.requests_to(&url::<SendText>(), 1);
    assert!(conn.close(1006, ""));
    h.run_until("offline", |s, _| s.connection() != ConnectionState::Online);
    answer.send(()).unwrap();
    let _again = online(&mut h);
    h.run_until("all sent", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&h), ["một", "hai", "ba"]);
}

#[test]
fn only_a_user_told_that_encryption_went_sends_without_it() {
    let mut held = item("u:u3", 1, "bí mật", Saved::Held);
    held.encrypted = true;
    let mut h = offline(|root| store::save_ok(root, UID, &[held]), acks);
    let _conn = online(&mut h);
    h.run_until("the queue", |s, _| states(s) == [OutboxState::Held]);
    let command = h.state.send_held().expect("held");
    h.send(command);
    h.run_until("refused", |s, _| {
        matches!(states(s).as_slice(), [OutboxState::Failed(r)] if r == "outbox.reason_was_encrypted")
    });
    assert!(sent(&h).is_empty());
    // Told, the user says send.
    h.send(Command::Outbox(OutboxCommand::Retry {
        local_id: LocalId(1),
    }));
    h.run_until("sent", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&h), ["bí mật"]);
}

#[test]
fn what_waits_for_a_chat_that_is_deleted_or_blocked_stays_unsent() {
    for (command, reason) in [
        (
            Command::List(zalor_model::ListCommand::Delete {
                ticket: 1,
                conv: u3(),
                last: None,
            }),
            "outbox.reason_chat_deleted",
        ),
        (
            Command::Contacts(ContactsCommand::Block {
                user: UserId::new("u3"),
            }),
            "outbox.reason_blocked",
        ),
    ] {
        let mut h = offline(|_| {}, acks);
        say(&mut h, &u3(), "chờ");
        say(&mut h, &g1(), "đi");
        h.run_until("queued", |s, _| s.outbox_queued() == 2);
        h.send(command);
        h.run_until("stopped", |s, _| {
            states(s).first() == Some(&OutboxState::Failed(reason.to_owned()))
        });
        let _conn = online(&mut h);
        h.run_until("the other sent", |s, _| s.outbox().len() == 1);
        assert_eq!(sent(&h), ["đi"]);
        assert_eq!(waiting(&h, "u:u3"), 1);
    }
}

#[test]
fn one_file_of_a_waiting_batch_can_be_cancelled() {
    let mut h = offline(|_| {}, |_| {});
    let file = |id: u64, name: &str| OutgoingItem {
        local_id: LocalId(id),
        source: MediaSource::Bytes {
            data: b"abc".to_vec().into(),
            name: name.to_owned(),
        },
        size: 3,
    };
    h.send(Command::Attach(zalor_model::AttachCommand::SendFiles {
        conv: u3(),
        items: vec![file(11, "a.txt"), file(12, "b.txt")],
    }));
    h.run_until("queued", |s, _| {
        s.outbox().first().is_some_and(|e| e.rows.len() == 2)
    });
    h.send(Command::Attach(zalor_model::AttachCommand::Cancel {
        local_id: LocalId(11),
    }));
    h.run_until("one left", |s, _| {
        s.outbox()
            .first()
            .is_some_and(|e| e.rows.len() == 1 && e.has(LocalId(12)))
    });
}

#[test]
fn a_reply_to_a_message_recalled_meanwhile_loses_the_quote_and_waits() {
    let mut reply = item("u:u3", 1, "đúng vậy", Saved::Held);
    reply.payload = Payload::Rich {
        text: zalor_model::RichText::plain("đúng vậy".to_owned()),
        quote: Some(Quote {
            msg: MsgId::new("60"),
            owner: UserId::new("u3"),
            cli_msg_id: 2,
            msg_type: 1,
            ts: Timestamp(1_700_000_000_060),
            text: "hi".into(),
            preview: "hi".into(),
            partial: None,
        }),
        urgency: None,
    };
    let mut h = offline(|root| store::save_ok(root, UID, &[reply]), acks);
    h.run_until("the queue", |s, _| states(s) == [OutboxState::Held]);
    let conn = online(&mut h);
    let recall = json!({"msgs": [{"msgId": "990", "cliMsgId": "99", "uidFrom": "u3",
        "idTo": UID, "msgType": "chat.delete", "ts": "1700000000099",
        "content": [{"globalDelMsgId": "60", "uidTo": UID, "uidFrom": "u3", "actionType": 1,
            "type": 1}]}]});
    assert!(conn.push(501, 0, &recall));
    h.run_until("the quote is gone", |s, _| {
        states(s) == [OutboxState::Failed("outbox.reason_quote_recalled".into())]
    });
    let entry = &h.state.outbox()[0];
    assert!(entry.editable.as_deref().is_some_and(|(_, q)| q.is_none()));
    assert!(sent(&h).is_empty());
}

/// What a crash can leave between two writes: a half-written new file beside the old queue, and
/// copies whose message was never written or is already gone. (A crash after "sending" was
/// written is `after_a_restart_each_message_is_where_it_was`.)
#[test]
fn a_crash_between_writes_sends_once_and_leaves_no_copy_behind() {
    let items = [item("u:u3", 1, "một lần", Saved::Waiting)];
    let mut left = Vec::new();
    let mut h = offline(
        |root| {
            store::save_ok(root, UID, &items);
            let queue = store::path(root, UID).unwrap();
            std::fs::write(queue.with_extension("json.tmp"), b"[{\"half").unwrap();
            let copy = queue.with_extension("").join("99").join("ảnh.jpg");
            std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
            std::fs::write(&copy, b"x").unwrap();
            left.push(copy);
        },
        acks,
    );
    h.run_until("the queue", |s, _| s.outbox().len() == 1);
    assert!(!left[0].exists(), "a copy without its message");
    let _conn = online(&mut h);
    h.run_until("sent", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&h), ["một lần"]);
}

/// The user presses "Edit" as the message leaves: it is not handed back, so it is not sent
/// twice.
#[test]
fn a_message_on_its_way_is_not_taken_back_for_editing() {
    let mut h = offline(|_| (), acks);
    let answer = h.http.hold(&url::<SendText>());
    let id = say(&mut h, &u3(), "đang đi");
    let _conn = online(&mut h);
    h.run_until("sending", |s, _| states(s) == [OutboxState::Sending]);
    h.send(Command::Outbox(OutboxCommand::Edit { local_id: id }));
    h.run_until("answered", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::OutboxTaken { taken: false, .. }))
    });
    assert!(h.state.taken_back(&u3()).is_none());
    assert_eq!(states(&h.state), [OutboxState::Sending]);
    drop(answer);
}

#[test]
fn a_waiting_message_taken_back_leaves_the_queue_and_is_not_sent() {
    let mut h = offline(|_| (), acks);
    let id = say(&mut h, &u3(), "sửa lại");
    h.run_until("waiting", |s, _| s.outbox().len() == 1);
    let edit = h.state.edit_queued(id).expect("editable");
    h.send(edit);
    h.run_until("taken", |s, _| s.outbox().is_empty());
    assert_eq!(
        h.state.taken_back(&u3()).map(|t| t.0.text.as_str()),
        Some("sửa lại")
    );
    let _conn = online(&mut h);
    assert!(sent(&h).is_empty());
}
