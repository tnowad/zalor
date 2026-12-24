//! A message goes with its chat's disappearing time, whatever order things happen in: typed
//! before the server's list is read, a stale list after a change, a change on its way, or a
//! change made elsewhere while the connection was down.

use zalo_client::api::message_actions::ForwardUsers;
use zalo_client::api::unverified::SendText;
use zalo_client::api::vanish::{GetAutoDeleteConvers, UpdateAutoDeleteConvers};
use zalo_client::http::TransportError;
use zalor_model::VanishCommand;
use zalor_model::outbox::OutboxState;

use super::outbox::{acks, offline, online, say};
use super::*;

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
    assert_eq!(ttls(&h, 1), [HOUR]);
    drop(first);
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
fn a_time_that_cannot_be_read_holds_the_message() {
    let mut h = offline(
        |_| (),
        |http| {
            acks(http);
            http.route(&url::<GetAutoDeleteConvers>(), |_| {
                Err(TransportError::Timeout)
            });
        },
    );
    let _conn = online(&mut h);
    say(&mut h, &u3(), "chờ đã");
    h.requests_to(&url::<GetAutoDeleteConvers>(), 4);
    h.run_until("waiting", |s, _| !s.outbox().is_empty());
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
    assert!(
        h.state
            .outbox()
            .iter()
            .all(|e| !matches!(e.state, OutboxState::Failed(_)))
    );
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
