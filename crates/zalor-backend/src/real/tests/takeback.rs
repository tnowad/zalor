//! What the user takes back while it is on its way: it is not shown as gone, it is said when it
//! may still arrive, and what did not leave after all does not leave later. Each order is
//! forced by holding a request.

use zalo_client::api::unverified::SendText;
use zalo_client::http::TransportError;
use zalor_model::outbox::{OutboxCommand, OutboxState};
use zalor_model::{AttachCommand, ClientEvent, LocalId, MediaSource, OutgoingItem};

use super::e2ee::{refused, restored_after, send_now};
use super::outbox::{acks, offline, online, say, sent, states, wait_until};
use super::*;
use crate::real::e2ee::shared::tests::Other;
use crate::real::e2ee::store_path;
use crate::real::e2ee::trust::STATE_UNKNOWN;

fn refused_too_late(events: &[ClientEvent], id: LocalId) -> bool {
    events.iter().any(
        |e| matches!(e, ClientEvent::OutboxRemoved { local_id, removed: false } if *local_id == id),
    )
}

fn voice_url() -> String {
    format!("{}/api/message/voicemp3", host(DomainType::File))
}

/// A text whose request is held and then finds no connection: `while_held` happens between.
fn unsent_after(while_held: impl FnOnce(&mut Harness, LocalId)) -> (Harness, ServerConn, LocalId) {
    let mut h = offline(|_| {}, |_| {});
    let conn = online(&mut h);
    let answer = h.http.hold(&url::<SendText>());
    // A route: the script is one queue for all addresses, and others' requests would take it.
    h.http.route(&url::<SendText>(), |_| {
        Err(TransportError::Connect("down".into()))
    });
    let id = say(&mut h, &u3(), "đang đi");
    h.requests_to(&url::<SendText>(), 1);
    h.run_until("on its way", |s, _| states(s) == [OutboxState::Sending]);
    while_held(&mut h, id);
    answer.send(()).unwrap();
    (h, conn, id)
}

#[test]
fn a_delete_that_comes_too_late_is_said_and_the_message_stays_in_view() {
    let mut h = offline(|_| {}, |_| {});
    let _conn = online(&mut h);
    let answer = h.http.hold(&url::<SendText>());
    h.http.route(&url::<SendText>(), |_| {
        Ok(reply(ok(&json!({"msgId": "950"}))))
    });
    let id = say(&mut h, &u3(), "đang đi");
    h.requests_to(&url::<SendText>(), 1);
    // Asked from a view that had not heard yet that it left.
    h.send(Command::Outbox(OutboxCommand::Delete { local_id: id }));
    h.run_until("told", |_, seen| refused_too_late(seen, id));
    let shown = h
        .state
        .messages(&u3())
        .is_some_and(|w| w.iter().any(|m| m.local_id == Some(id)));
    assert!(shown, "shown as gone");
    answer.send(()).unwrap();
    h.run_until("arrived", |s, _| s.outbox().is_empty());
}

#[test]
fn a_chat_deleted_while_its_message_is_on_its_way_is_not_sent_later() {
    let (mut h, _conn, id) = unsent_after(|h, id| {
        let command = h.state.delete_conversation(&u3()).unwrap();
        h.send(command);
        h.run_until("told", |_, seen| refused_too_late(seen, id));
    });
    h.run_until("stopped", |s, _| {
        states(s) == [OutboxState::Failed("outbox.reason_chat_deleted".into())]
    });
    assert_eq!(sent(&h), ["đang đi"], "{id}: not asked again");
}

#[test]
fn what_is_held_while_on_its_way_does_not_go_again_by_itself() {
    let (mut h, _conn, _) = unsent_after(|h, _| {
        h.send(Command::Outbox(OutboxCommand::Hold));
        // Answered after the command before it was taken.
        h.send(Command::Outbox(OutboxCommand::Edit {
            local_id: LocalId(1),
        }));
        h.run_until("taken", |_, seen| {
            seen.iter()
                .any(|e| matches!(e, ClientEvent::OutboxTaken { .. }))
        });
    });
    h.run_until("held", |s, _| states(s) == [OutboxState::Held]);
    assert_eq!(sent(&h), ["đang đi"]);
}

fn file(id: u64) -> OutgoingItem {
    OutgoingItem {
        local_id: LocalId(id),
        source: MediaSource::Bytes {
            data: b"abc".to_vec().into(),
            name: format!("{id}.txt"),
        },
        size: 3,
    }
}

fn upload_url() -> String {
    format!("{}/api/message/asyncfile/upload", host(DomainType::File))
}

/// Two files of one batch, the first upload held.
fn batch_under_way() -> (Harness, ServerConn, tokio::sync::oneshot::Sender<()>) {
    let mut h = offline(|_| {}, |_| {});
    let conn = online(&mut h);
    let release = h.http.hold(&upload_url());
    h.send(Command::Attach(AttachCommand::SendFiles {
        conv: u3(),
        items: vec![file(11), file(12)],
    }));
    h.requests_to(&upload_url(), 1);
    // Heard by the model too: what is waited for from here on is news.
    h.run_until("on its way", |s, _| states(s) == [OutboxState::Sending]);
    (h, conn, release)
}

#[test]
fn a_file_cancelled_before_its_turn_in_a_batch_is_not_uploaded() {
    let (mut h, _conn, release) = batch_under_way();
    h.send(Command::Attach(AttachCommand::Cancel {
        local_id: LocalId(12),
    }));
    h.send(Command::Attach(AttachCommand::Cancel {
        local_id: LocalId(11),
    }));
    h.run_until("both cancelled", |s, _| s.outbox().is_empty());
    drop(release);
    assert_eq!(h.http.requests_to(&upload_url()).len(), 1);
}

#[test]
fn signing_out_stops_the_rest_of_a_batch() {
    let (mut h, _conn, release) = batch_under_way();
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    // Nobody is left to take the answer: the send was dropped with the account.
    let mut release = release;
    h.rt.block_on(async {
        tokio::time::timeout(WAIT, release.closed())
            .await
            .expect("the upload is still awaited");
    });
    assert_eq!(h.http.requests_to(&upload_url()).len(), 1);
}

/// A voice message is one request that sends: once made, a cancel cannot take it back.
#[test]
fn a_cancel_after_the_sending_request_is_said_not_claimed() {
    let mut h = offline(|_| {}, acks);
    let _conn = online(&mut h);
    let release = h.http.hold(&voice_url());
    h.http
        .route(&voice_url(), |_| Ok(reply(ok(&json!({"msgId": "960"})))));
    let id = LocalId(21);
    h.send(Command::Attach(AttachCommand::SendVoice {
        conv: u3(),
        item: file(21),
        duration_ms: 1000,
    }));
    h.requests_to(&voice_url(), 1);
    h.send(Command::Attach(AttachCommand::Cancel { local_id: id }));
    h.send(Command::Outbox(OutboxCommand::Delete { local_id: id }));
    h.run_until("the cancel was taken", |_, seen| refused_too_late(seen, id));
    release.send(()).unwrap();
    h.run_until("sent", |s, seen| {
        s.outbox().is_empty()
            && seen
                .iter()
                .filter(|e| matches!(e, ClientEvent::OutboxRemoved { removed: false, .. }))
                .count()
                == 2
    });
    assert!(
        !h.seen.iter().any(|e| {
            matches!(e, ClientEvent::SendFailed { reason, .. } if reason == "cancelled")
        })
    );
}

/// Messages that wait for a key store that another process keeps and that cannot vouch for
/// their chats: `first` gets "một" and "ba", `second` gets "hai" between them.
struct StoreShut {
    h: Harness,
    _conn: ServerConn,
    other: Other,
    kept: Vec<u8>,
}

impl StoreShut {
    fn new(first: &ConvId, second: &ConvId) -> Self {
        let mut other = None;
        let (mut h, conn) = restored_after(
            Some(&zalo_e2ee::E2eeStore::default()),
            |dir| {
                let mut holder = Other::on_plain(dir, UID);
                assert_eq!(holder.ask("encrypt-and-hold 9999"), "held");
                other = Some(holder);
            },
            crate::real::e2ee::shared::WAIT_OPEN,
        );
        acks(&h.http);
        let ordinary = send_now(&mut h, &g1(), "trước");
        h.run_until("an ordinary ack", |s, _| {
            s.messages(&g1())
                .and_then(|w| w.by_local_id(ordinary))
                .is_some_and(|m| m.server_id.is_some())
        });
        let path = store_path(h.dir.path(), UID);
        let kept = std::fs::read(&path).unwrap();
        std::fs::write(&path, b"{").unwrap();
        let one = send_now(&mut h, first, "một");
        assert_eq!(refused(&mut h, first, one), STATE_UNKNOWN);
        let two = send_now(&mut h, second, "hai");
        // In the chat of "một" it waits behind that, without being tried.
        if first != second {
            assert_eq!(refused(&mut h, second, two), STATE_UNKNOWN);
        }
        send_now(&mut h, first, "ba");
        h.run_until("three waiting", |s, _| s.outbox().len() == 3);
        assert_eq!(sent(&h), ["trước"]);
        Self {
            h,
            _conn: conn,
            other: other.unwrap(),
            kept,
        }
    }

    fn open_store(&mut self) {
        std::fs::write(store_path(self.h.dir.path(), UID), &self.kept).unwrap();
        assert_eq!(self.other.ask(""), "released");
    }
}

/// `command` takes back what waits in `first`: when the store opens, only `second`'s goes.
/// Had the others been released they would have gone around it, "một" ahead of it.
fn taken_back_while_the_store_is_shut(
    first: &ConvId,
    second: &ConvId,
    reason: &str,
    command: impl FnOnce(&mut Harness) -> Command,
) {
    let mut shut = StoreShut::new(first, second);
    let command = command(&mut shut.h);
    shut.h.send(command);
    let stopped = OutboxState::Failed(reason.to_owned());
    shut.h.run_until("stopped", |s, _| {
        states(s).iter().filter(|x| **x == stopped).count() == 2
    });
    shut.open_store();
    shut.h.run_until("only the other goes", |s, _| {
        states(s) == [stopped.clone(), stopped.clone()]
    });
    assert_eq!(sent(&shut.h), ["trước", "hai"]);
}

#[test]
fn with_nothing_taken_back_what_waited_for_the_store_goes_once_each_and_in_order() {
    let mut shut = StoreShut::new(&g1(), &u3());
    shut.open_store();
    shut.h.run_until("all gone", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&shut.h), ["trước", "một", "hai", "ba"]);
}

#[test]
fn a_chat_deleted_while_its_messages_wait_for_the_store_gets_none_of_them() {
    taken_back_while_the_store_is_shut(&g1(), &u3(), "outbox.reason_chat_deleted", |h| {
        h.state.delete_conversation(&g1()).unwrap()
    });
}

#[test]
fn a_person_blocked_while_messages_wait_for_the_store_gets_none_of_them() {
    taken_back_while_the_store_is_shut(&u3(), &g1(), "outbox.reason_blocked", |_| {
        Command::Contacts(zalor_model::ContactsCommand::Block {
            user: UserId::new("u3"),
        })
    });
}

#[test]
fn a_group_left_while_messages_wait_for_the_store_gets_none_of_them() {
    taken_back_while_the_store_is_shut(&g1(), &u3(), "outbox.reason_left", |h| {
        use zalo_client::api::group_admin::LeaveGroup;
        h.http
            .route(&url::<LeaveGroup>(), |_| Ok(reply(ok(&json!({})))));
        Command::GroupAdmin(zalor_model::AdminCommand::Leave {
            conv: g1(),
            silent: false,
        })
    });
}

#[test]
fn what_is_held_while_it_waits_for_the_store_goes_only_when_asked() {
    let mut shut = StoreShut::new(&g1(), &g1());
    shut.h.send(Command::Outbox(OutboxCommand::Hold));
    shut.h.run_until("held", |s, _| {
        states(s) == [OutboxState::Held, OutboxState::Held, OutboxState::Held]
    });
    // Written after the hold, in another chat: it shows that the store opened.
    let later = send_now(&mut shut.h, &u3(), "sau");
    assert_eq!(refused(&mut shut.h, &u3(), later), STATE_UNKNOWN);
    shut.open_store();
    shut.h.run_until("only the later one goes", |s, _| {
        states(s) == [OutboxState::Held, OutboxState::Held, OutboxState::Held]
    });
    assert_eq!(sent(&shut.h), ["trước", "sau"]);
    let command = shut.h.state.send_held().expect("held");
    shut.h.send(command);
    shut.h.run_until("all gone", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&shut.h), ["trước", "sau", "một", "hai", "ba"]);
}

#[test]
fn signing_out_while_messages_wait_for_the_store_sends_none_of_them() {
    let mut shut = StoreShut::new(&g1(), &u3());
    shut.h.send(Command::Logout);
    shut.h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    shut.open_store();
    let queue = crate::real::stores::outbox_store::path(shut.h.dir.path(), UID).unwrap();
    wait_until("the queue is gone with the account", || !queue.exists());
    assert_eq!(sent(&shut.h), ["trước"]);
}

fn delete_u3(h: &mut Harness) {
    let command = h.state.delete_conversation(&u3()).unwrap();
    h.send(command);
}

#[test]
fn a_chat_deleted_before_a_file_is_asked_for_says_nothing_of_it() {
    let (mut h, _conn, release) = batch_under_way();
    delete_u3(&mut h);
    h.run_until("both stopped", |s, _| s.outbox().is_empty());
    drop(release);
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::OutboxRemoved { removed: false, .. })),
        "neither may still arrive"
    );
    assert_eq!(h.state.info(), None);
    assert_eq!(h.http.requests_to(&upload_url()).len(), 1);
}

#[test]
fn a_chat_deleted_while_a_voice_message_is_being_sent_is_told_of_it() {
    let mut h = offline(|_| {}, acks);
    let _conn = online(&mut h);
    let release = h.http.hold(&voice_url());
    h.http
        .route(&voice_url(), |_| Ok(reply(ok(&json!({"msgId": "961"})))));
    h.send(Command::Attach(AttachCommand::SendVoice {
        conv: u3(),
        item: file(22),
        duration_ms: 1000,
    }));
    h.requests_to(&voice_url(), 1);
    h.run_until("on its way", |s, _| states(s) == [OutboxState::Sending]);
    delete_u3(&mut h);
    h.run_until("told", |_, seen| refused_too_late(seen, LocalId(22)));
    assert!(h.state.info().is_some(), "the user sees it");
    release.send(()).unwrap();
    h.run_until("arrived", |s, _| s.outbox().is_empty());
}
