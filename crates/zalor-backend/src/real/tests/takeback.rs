//! What the user takes back while it is on its way: it is not shown as gone, it is said when it
//! may still arrive, and what did not leave after all does not leave later. Each order is
//! forced by holding a request.

use zalo_client::api::unverified::SendText;
use zalo_client::http::TransportError;
use zalor_model::outbox::{OutboxCommand, OutboxState};
use zalor_model::{AttachCommand, ClientEvent, LocalId, MediaSource, OutgoingItem};

use super::outbox::{acks, offline, online, say, sent, states};
use super::*;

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
