//! Ids of new messages when the clock went back: never one the queue holds, and a message that
//! comes with a taken one gets another, so that none is dropped or left on its way.

use zalor_model::LocalId;
use zalor_model::outbox::OutboxCommand;

use super::outbox::{acks, item, offline, online, sent};
use super::*;
use crate::real::stores::outbox_store::{self as store, Saved};

/// The clock when the queued message was written; an hour more than it says afterwards.
const WRITTEN: u64 = 1_800_000_000_000;
const HOUR: u64 = 3_600_000;

fn kept() -> Harness {
    let items = [item("u:u3", WRITTEN, "cũ", Saved::Waiting)];
    let mut h = offline(move |root| store::save_ok(root, UID, &items), acks);
    h.run_until("the queue", |s, _| s.outbox().len() == 1);
    h
}

fn text(local_id: u64, text: &str) -> Command {
    Command::SendText {
        conv: u3(),
        local_id: LocalId(local_id),
        text: text.into(),
    }
}

#[test]
fn an_hour_back_over_a_restart_every_message_is_still_sent_once() {
    let mut h = kept();
    let now = Timestamp(i64::try_from(WRITTEN - HOUR).unwrap());
    let command = h.state.send_text(&u3(), "mới", now).unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}");
    };
    assert!(local_id.0 > WRITTEN, "{local_id:?}");
    h.send(command);
    let _conn = online(&mut h);
    h.run_until("both sent", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&h), ["cũ", "mới"]);
}

#[test]
fn a_taken_id_is_changed_and_the_same_message_again_is_queued_once() {
    let mut h = kept();
    h.send(text(WRITTEN, "mới"));
    h.run_until("the new id", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::LocalIdChanged { from, to, .. }
                if from.0 == WRITTEN && to.0 > WRITTEN)
        })
    });
    h.run_until("both queued", |s, _| s.outbox().len() == 2);
    // A second click: the same words under the same id.
    h.send(text(WRITTEN, "cũ"));
    // Commands are taken in turn: it has been once this one is answered. Only then may the
    // queue start to send, or the click could come after the first "cũ" had gone.
    h.send(Command::Outbox(OutboxCommand::Delete {
        local_id: LocalId(1),
    }));
    h.run_until("the click taken", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::OutboxRemoved { removed: false, .. }))
    });
    let _conn = online(&mut h);
    h.run_until("both sent", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&h), ["cũ", "mới"]);
}
