//! A message goes with its chat's disappearing time, whatever order things happen in: typed
//! before the server's list is read, a stale list after a change, a change on its way, or a
//! change made elsewhere while the connection was down.

use zalo_client::api::message_actions::ForwardUsers;
use zalo_client::api::unverified::SendText;
use zalo_client::api::vanish::{GetAutoDeleteConvers, UpdateAutoDeleteConvers};
use zalo_client::http::TransportError;
use zalor_model::outbox::OutboxState;
use zalor_model::{MessageBody, UserId, VanishCommand};

use super::outbox::{acks, offline, online, say};
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

const HOUR: i64 = 3_600_000;

/// The server's list, which a test changes.
type Server = Arc<Mutex<i64>>;

fn lists(server: &Server, http: &ScriptedTransport) {
    let server = server.clone();
    http.route(&url::<GetAutoDeleteConvers>(), move |_| {
        let ttl = *server.lock().unwrap();
        let convers = json!([{"destId": "u3", "isGroup": 0, "ttl": ttl}]);
        Ok(reply(encrypted(&json!({ "convers": convers }))))
    });
}

fn server(ttl: i64) -> Server {
    Arc::new(Mutex::new(ttl))
}

/// The ttl of every 1-1 text asked of the server.
fn ttls(h: &Harness, n: usize) -> Vec<i64> {
    h.requests_to(&url::<SendText>(), n)
        .iter()
        .map(|r| params(r)["ttl"].as_i64().unwrap_or(0))
        .collect()
}

fn change(h: &Harness, ttl_ms: i64) {
    h.send(Command::Vanish(VanishCommand::Set { conv: u3(), ttl_ms }));
}

fn loaded(h: &mut Harness) {
    h.run_until("the times", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::Vanish(zalor_model::VanishEvent::Loaded(_))))
    });
}

#[test]
fn typed_before_the_times_are_read_goes_with_its_time() {
    let mut first = None;
    let mut h = offline(
        |_| (),
        |http| {
            acks(http);
            // The read that follows the chat list does not answer.
            first = Some(http.hold(&url::<GetAutoDeleteConvers>()));
            lists(&server(HOUR), http);
        },
    );
    h.requests_to(&url::<GetAutoDeleteConvers>(), 1);
    let _conn = online(&mut h);
    say(&mut h, &u3(), "ngay khi mở");
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
    drop(first);
    assert_eq!(ttls(&h, 1), [HOUR]);
}

#[test]
fn a_list_asked_before_a_change_does_not_undo_it() {
    let mut first = None;
    let mut h = offline(
        |_| (),
        |http| {
            acks(http);
            first = Some(http.hold(&url::<GetAutoDeleteConvers>()));
            // What it answers: the list from before the change.
            lists(&server(0), http);
            http.route(&url::<UpdateAutoDeleteConvers>(), |_| {
                Ok(reply(ok(&json!({}))))
            });
        },
    );
    h.requests_to(&url::<GetAutoDeleteConvers>(), 1);
    let _conn = online(&mut h);
    change(&h, HOUR);
    h.run_until("changed", |s, _| s.conv_ttl(&u3()) == HOUR);
    first.unwrap().send(()).unwrap();
    loaded(&mut h);
    assert_eq!(h.state.conv_ttl(&u3()), HOUR);
    say(&mut h, &u3(), "sau khi đổi");
    assert_eq!(ttls(&h, 1), [HOUR]);
}

#[test]
fn typed_while_the_change_is_on_its_way_waits_for_it() {
    let mut held = None;
    let mut h = offline(
        |_| (),
        |http| {
            acks(http);
            lists(&server(0), http);
            held = Some(http.hold(&url::<UpdateAutoDeleteConvers>()));
            http.route(&url::<UpdateAutoDeleteConvers>(), |_| {
                Ok(reply(ok(&json!({}))))
            });
        },
    );
    loaded(&mut h);
    let _conn = online(&mut h);
    change(&h, HOUR);
    h.requests_to(&url::<UpdateAutoDeleteConvers>(), 1);
    say(&mut h, &u3(), "vừa đổi xong");
    // A chat that nothing changes goes at once.
    say(&mut h, &g1(), "không liên quan");
    h.requests_to(&url::<SendGroupText>(), 1);
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
    held.unwrap().send(()).unwrap();
    assert_eq!(ttls(&h, 1), [HOUR]);
}

#[test]
fn a_change_with_a_lost_answer_is_read_back_before_the_next_message() {
    let list = server(0);
    let mut h = offline(
        |_| (),
        |http| {
            acks(http);
            lists(&list, http);
        },
    );
    loaded(&mut h);
    let _conn = online(&mut h);
    let held = h.http.hold(&url::<UpdateAutoDeleteConvers>());
    h.http
        .push_err(&url::<UpdateAutoDeleteConvers>(), TransportError::Timeout);
    change(&h, HOUR);
    h.requests_to(&url::<UpdateAutoDeleteConvers>(), 1);
    say(&mut h, &u3(), "máy chủ đã nhận");
    // The server took it; only the answer was lost.
    *list.lock().unwrap() = HOUR;
    held.send(()).unwrap();
    assert_eq!(ttls(&h, 1), [HOUR]);
}

#[test]
fn after_a_reconnect_the_times_are_read_again_before_anything_goes() {
    for typed_offline in [false, true] {
        let list = server(0);
        let mut h = offline(
            |_| (),
            |http| {
                acks(http);
                lists(&list, http);
            },
        );
        loaded(&mut h);
        let conn = online(&mut h);
        assert!(conn.close(1006, ""));
        h.run_until("offline", |s, _| s.connection() != ConnectionState::Online);
        // Changed on the phone meanwhile.
        *list.lock().unwrap() = HOUR;
        if typed_offline {
            say(&mut h, &u3(), "lúc mất mạng");
        }
        let _conn = online(&mut h);
        if !typed_offline {
            say(&mut h, &u3(), "vừa có mạng");
        }
        assert_eq!(ttls(&h, 1), [HOUR], "{typed_offline}");
    }
}

#[test]
fn the_note_of_a_forward_carries_the_time() {
    let mut h = offline(
        |_| (),
        |http| {
            acks(http);
            lists(&server(HOUR), http);
            http.route(&url::<ForwardUsers>(), |_| Ok(reply(encrypted(&json!({})))));
        },
    );
    let conn = online(&mut h);
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [{"msgId": "71", "cliMsgId": "71",
            "uidFrom": "u5", "idTo": "g1", "dName": "N", "msgType": "webchat",
            "content": "xin chào", "ts": "1800000000070"}]}),
    );
    let msg = MsgId::new("71");
    h.run_until("the message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&msg).is_some())
    });
    h.send(Command::Forward {
        conv: g1(),
        msg,
        targets: vec![u3()],
        note: Some("xem nhé".into()),
        drop_caption: false,
    });
    assert_eq!(ttls(&h, 1), [HOUR]);
}

/// The three ways the list cannot be had.
#[derive(Clone, Copy, Debug)]
enum Broken {
    Refuses,
    Nonsense,
    Silent,
}

const BROKEN: [Broken; 3] = [Broken::Refuses, Broken::Nonsense, Broken::Silent];

/// A backend whose list cannot be had, over the cache `stored` of an earlier run.
struct Unreadable {
    h: Harness,
    _silent: Vec<tokio::sync::oneshot::Sender<()>>,
}

fn unreadable(how: Broken, stored: Option<i64>) -> Unreadable {
    let mut silent = Vec::new();
    let h = offline(
        |root| {
            std::fs::write(root.join(SHORT_TTL_WAIT), b"").unwrap();
            if let Some(ttl) = stored {
                write_cache(root, ttl);
            }
        },
        |http| {
            acks(http);
            if matches!(how, Broken::Silent) {
                silent.extend((0..8).map(|_| http.hold(&url::<GetAutoDeleteConvers>())));
            }
            http.route(&url::<GetAutoDeleteConvers>(), move |_| match how {
                Broken::Refuses => Ok(reply(
                    json!({"error_code": 112, "error_message": "no", "data": null}).to_string(),
                )),
                // Well formed, and nothing like the list.
                Broken::Nonsense => Ok(reply(encrypted(&json!({"items": 3})))),
                Broken::Silent => Err(TransportError::Timeout),
            });
        },
    );
    Unreadable { h, _silent: silent }
}

/// The cache of an earlier run, in which the chat with `u3` had the time `ttl`.
pub(super) fn write_cache(root: &std::path::Path, ttl: i64) {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(zalor_model::Account {
        user_id: UserId::new(UID),
        display_name: "me".into(),
        phone: None,
        avatar_url: None,
    }));
    let mut snapshot = s.snapshot(10).unwrap();
    snapshot.vanish.conversations = vec![(u3(), ttl)];
    let file = crate::cache::path_for(root, UID)
        .unwrap()
        .with_extension("json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, serde_json::to_vec(&snapshot).unwrap()).unwrap();
}

fn notices(s: &State, conv: &ConvId) -> usize {
    s.messages(conv).map_or(0, |w| {
        w.iter()
            .filter(|m| matches!(m.body, MessageBody::Notice(_)))
            .count()
    })
}

/// Waits until `n` messages of ours in `conv` have the server's id.
fn acked(h: &mut Harness, conv: &ConvId, n: usize) {
    h.run_until("acked", |s, _| {
        s.outbox().is_empty()
            && s.messages(conv).is_some_and(|w| {
                w.iter()
                    .filter(|m| m.local_id.is_some() && m.server_id.is_some())
                    .count()
                    >= n
            })
    });
}

/// A text of `u3`'s that arrives, with or without a time.
pub(super) fn arrives(h: &mut Harness, conn: &ServerConn, ttl: i64) {
    // A new id each time: the ttl of a message is noted by id for the whole process, so tests
    // running side by side would hand each other's times over.
    static NEXT: AtomicU64 = AtomicU64::new(7_700_000);
    let now = super::super::map::now().millis().to_string();
    let id = NEXT.fetch_add(1, Ordering::Relaxed).to_string();
    assert!(conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": id, "cliMsgId": id, "uidFrom": "u3", "idTo": UID,
            "msgType": "webchat", "content": "mới", "ts": now, "ttl": ttl}]}),
    ));
    h.run_until("the message", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new(id.as_str())).is_some())
    });
}

#[test]
fn with_no_sign_of_a_time_messages_go_within_the_bound() {
    for how in BROKEN {
        let mut t = unreadable(how, None);
        let h = &mut t.h;
        // The read that follows the chat list, first: asked after a send's own, it would cut
        // the pause and be a second one.
        h.requests_to(&url::<GetAutoDeleteConvers>(), 1);
        let _conn = online(h);
        say(h, &u3(), "một");
        say(h, &u3(), "hai");
        say(h, &g1(), "nhóm");
        acked(h, &u3(), 2);
        acked(h, &g1(), 1);
        assert_eq!(ttls(h, 2), [0, 0], "{how:?}");
        h.requests_to(&url::<SendGroupText>(), 1);
        assert_eq!(super::outbox::sent(h).len(), 3, "{how:?}: nothing twice");
        assert_eq!(notices(&h.state, &u3()), 1, "{how:?}: said once");
        // One read serves them all.
        if !matches!(how, Broken::Silent) {
            assert_eq!(h.http.requests_to(&url::<GetAutoDeleteConvers>()).len(), 1);
        }
    }
}

#[test]
fn a_time_the_cache_knows_is_kept() {
    for how in BROKEN {
        let mut t = unreadable(how, Some(HOUR));
        let h = &mut t.h;
        let _conn = online(h);
        say(h, &u3(), "giữ giờ");
        acked(h, &u3(), 1);
        assert_eq!(ttls(h, 1), [HOUR], "{how:?}");
        assert_eq!(notices(&h.state, &u3()), 1, "{how:?}");
    }
}

#[test]
fn a_recent_message_with_a_time_is_a_sign() {
    let mut t = unreadable(Broken::Refuses, None);
    let h = &mut t.h;
    let conn = online(h);
    arrives(h, &conn, HOUR);
    say(h, &u3(), "theo tin mới");
    assert_eq!(ttls(h, 1), [HOUR]);
}

#[test]
fn contradicting_signs_hold_that_message_until_the_user_chooses() {
    for chosen in [0, HOUR] {
        let mut t = unreadable(Broken::Refuses, Some(HOUR));
        let h = &mut t.h;
        let conn = online(h);
        arrives(h, &conn, 0);
        let id = say(h, &u3(), "chọn đã");
        say(h, &g1(), "nhóm vẫn đi");
        h.run_until("asked", |s, _| {
            s.outbox().len() == 1 && s.outbox()[0].state == OutboxState::AskTime(HOUR)
        });
        h.requests_to(&url::<SendGroupText>(), 1);
        assert!(h.http.requests_to(&url::<SendText>()).is_empty());
        let command = h.state.send_with_time(id, chosen).unwrap();
        h.send(command);
        acked(h, &u3(), 1);
        assert_eq!(ttls(h, 1), [chosen]);
        assert_eq!(super::outbox::sent(h).len(), 2);
    }
}

#[test]
fn a_change_that_never_answers_holds_the_message_and_not_the_chat() {
    let mut held = Vec::new();
    let mut h = offline(
        |root| std::fs::write(root.join(SHORT_TTL_WAIT), b"").unwrap(),
        |http| {
            acks(http);
            lists(&server(0), http);
            held.push(http.hold(&url::<UpdateAutoDeleteConvers>()));
        },
    );
    loaded(&mut h);
    let _conn = online(&mut h);
    change(&h, HOUR);
    h.requests_to(&url::<UpdateAutoDeleteConvers>(), 1);
    say(&mut h, &u3(), "đang đổi");
    // The change is given up after the bound; the list is read again and says off.
    acked(&mut h, &u3(), 1);
    assert_eq!(ttls(&h, 1), [0]);
    drop(held);
}
