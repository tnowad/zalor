use super::*;
use crate::domain::{Account, Conversation, ConversationKind, IncomingMessage};
use crate::reactions::Reactions;
use crate::{ClientEvent, Command, MsgId, State, UserId};
use OutboxState::{Sending, Waiting};

fn conv(id: &str) -> ConvId {
    ConvId::new(id)
}

fn chat(id: &str) -> Conversation {
    Conversation::new(
        conv(id),
        ConversationKind::Direct {
            peer: UserId::new(id),
        },
        id,
    )
}

fn login(id: &str) -> ClientEvent {
    ClientEvent::LoggedIn(Account {
        user_id: UserId::new(id),
        display_name: id.into(),
        phone: None,
        avatar_url: None,
    })
}

fn state() -> State {
    let mut s = State::new();
    s.apply(login("me"));
    s.apply(ClientEvent::ConversationsLoaded(vec![
        chat("u:1"),
        chat("u:2"),
    ]));
    s
}

fn entry(c: &str, id: u64, text: &str, st: OutboxState) -> OutboxEntry {
    OutboxEntry {
        conv: conv(c),
        queued_at: Timestamp(i64::try_from(id).unwrap()),
        state: st,
        rows: vec![OutboxRow {
            local_id: LocalId(id),
            body: MessageBody::Text(text.into()),
        }],
        editable: Some(Box::new((RichText::plain(text), None))),
    }
}

fn rows(s: &State, c: &str) -> Vec<(String, DeliveryStatus)> {
    s.messages(&conv(c))
        .map(|w| {
            w.iter()
                .map(|m| (m.body.preview_text(), m.status.clone()))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_restored_queue_shows_its_rows_once_also_before_the_chats_are_there() {
    let mut s = State::new();
    s.apply(login("me"));
    let queue = vec![entry("u:1", 5, "một", OutboxState::Waiting)];
    s.apply(ClientEvent::Outbox(queue.clone()));
    assert!(rows(&s, "u:1").is_empty(), "no such chat yet");
    s.apply(ClientEvent::ConversationsLoaded(vec![chat("u:1")]));
    s.apply(ClientEvent::Outbox(queue));
    assert_eq!(rows(&s, "u:1"), [("một".into(), DeliveryStatus::Pending)]);
    assert_eq!(
        s.conversation(&conv("u:1"))
            .unwrap()
            .last_message
            .as_ref()
            .unwrap()
            .text,
        "một"
    );
    assert!(s.outbox_waiting(LocalId(5)));
}

#[test]
fn a_typed_send_is_not_doubled_by_the_queue_and_its_ack_and_echo_settle_it() {
    let mut s = state();
    let Some(Command::SendText { local_id, .. }) = s.send_text(&conv("u:1"), "hi", Timestamp(9))
    else {
        panic!("no send");
    };
    s.apply(ClientEvent::Outbox(vec![entry(
        "u:1",
        local_id.0,
        "hi",
        OutboxState::Sending,
    )]));
    assert_eq!(rows(&s, "u:1").len(), 1);
    let echo = ClientEvent::MessageReceived {
        conv: conv("u:1"),
        message: IncomingMessage {
            server_id: MsgId::new("77"),
            local_id: Some(local_id),
            sender: UserId::new("me"),
            ts: Timestamp(10),
            body: MessageBody::Text("hi".into()),
            reactions: Reactions::default(),
        },
    };
    s.apply(echo.clone());
    s.apply(ClientEvent::Outbox(Vec::new()));
    s.apply(echo);
    assert_eq!(rows(&s, "u:1"), [("hi".into(), DeliveryStatus::Sent)]);
}

#[test]
fn an_unconfirmed_message_is_sent_again_only_after_a_yes() {
    let mut s = state();
    s.apply(ClientEvent::Outbox(vec![entry(
        "u:1",
        5,
        "a",
        OutboxState::Unconfirmed,
    )]));
    assert_eq!(
        rows(&s, "u:1")[0].1,
        DeliveryStatus::Failed {
            reason: REASON_UNCONFIRMED.into()
        }
    );
    assert_eq!(s.retry_send(&conv("u:1"), LocalId(5)), None);
    assert!(s.outbox_question().is_some());
    assert_eq!(s.answer_outbox_question(false), None);
    assert_eq!(s.retry_send(&conv("u:1"), LocalId(5)), None);
    assert_eq!(
        s.answer_outbox_question(true),
        Some(Command::Outbox(OutboxCommand::Retry {
            local_id: LocalId(5)
        }))
    );
}

#[test]
fn delete_and_edit_take_the_row_out_but_never_one_on_its_way() {
    let mut s = state();
    s.apply(ClientEvent::Outbox(vec![
        entry("u:1", 5, "a", OutboxState::Sending),
        entry("u:1", 6, "b", OutboxState::Waiting),
        entry("u:2", 7, "c", OutboxState::Failed("x".into())),
    ]));
    assert_eq!(s.delete_queued(LocalId(5)), None);
    assert_eq!(s.edit_queued(LocalId(5)), None);
    let edit = Command::Outbox(OutboxCommand::Edit {
        local_id: LocalId(6),
    });
    assert_eq!(s.edit_queued(LocalId(6)), Some(edit));
    assert_eq!(rows(&s, "u:1").len(), 2, "until the client answers");
    assert!(s.taken_back(&conv("u:1")).is_none());
    s.apply(ClientEvent::OutboxTaken {
        local_id: LocalId(6),
        taken: true,
    });
    let (text, quote) = s.taken_back(&conv("u:1")).unwrap();
    assert_eq!((text.text.as_str(), quote.is_none()), ("b", true));
    s.taken_back_done(&conv("u:1"));
    assert!(s.taken_back(&conv("u:1")).is_none());
    // Too late: nothing is handed out, and the user is told.
    s.apply(ClientEvent::OutboxTaken {
        local_id: LocalId(5),
        taken: false,
    });
    assert!(s.taken_back(&conv("u:1")).is_none());
    assert!(s.info().is_some_and(|i| i.contains("outbox.edit_too_late")));
    assert_eq!(rows(&s, "u:1").len(), 1);
    assert!(s.delete_queued(LocalId(7)).is_some());
    assert_eq!(rows(&s, "u:2").len(), 1, "until the client answers");
    s.apply(ClientEvent::OutboxRemoved {
        local_id: LocalId(7),
        removed: true,
    });
    assert_eq!(rows(&s, "u:1").len(), 1);
    assert!(rows(&s, "u:2").is_empty());
    assert!(s.conversation(&conv("u:2")).unwrap().last_message.is_none());
    // Too late is said, never shown as gone.
    s.apply(ClientEvent::OutboxRemoved {
        local_id: LocalId(5),
        removed: false,
    });
    assert_eq!(rows(&s, "u:1").len(), 1);
    assert!(
        s.info()
            .is_some_and(|i| i.contains("outbox.already_sending"))
    );
}

#[test]
fn progress_counts_through_the_backlog_and_starts_again_when_it_is_empty() {
    let mut s = state();
    let all = |states: &[OutboxState]| {
        states
            .iter()
            .zip(1..)
            .map(|(st, i)| entry("u:1", i, "x", st.clone()))
            .collect::<Vec<_>>()
    };
    s.apply(ClientEvent::Outbox(all(&[Waiting, Waiting, Waiting])));
    assert_eq!(s.outbox_progress(), None, "nothing is on its way");
    s.apply(ClientEvent::Outbox(all(&[Sending, Waiting, Waiting])));
    assert_eq!(s.outbox_progress(), Some(Progress { at: 1, of: 3 }));
    let mut rest = all(&[Waiting, Sending, Waiting]);
    rest.remove(0);
    s.apply(ClientEvent::Outbox(rest));
    assert_eq!(s.outbox_progress(), Some(Progress { at: 2, of: 3 }));
    s.apply(ClientEvent::Outbox(Vec::new()));
    assert_eq!(s.outbox_progress(), None);
    s.apply(ClientEvent::Outbox(all(&[Sending])));
    assert_eq!(s.outbox_progress(), None, "one message needs no count");
}

#[test]
fn another_account_never_sees_the_queue() {
    let mut s = state();
    s.apply(ClientEvent::Outbox(vec![entry(
        "u:1",
        5,
        "a",
        OutboxState::Waiting,
    )]));
    s.apply(login("other"));
    assert!(s.outbox().is_empty());
    s.apply(ClientEvent::ConversationsLoaded(vec![chat("u:1")]));
    assert!(rows(&s, "u:1").is_empty());
}

/// Only what is on its way holds up a change of account.
#[test]
fn what_waits_does_not_count_as_sending() {
    let mut s = state();
    assert!(!s.sending());
    s.send_text(&conv("u:1"), "vừa viết", Timestamp(1)).unwrap();
    assert!(s.sending(), "not in the queue yet: it may be on its way");
    let id = s.messages(&conv("u:1")).unwrap().iter().last().unwrap();
    let id = id.local_id.unwrap().0;
    for waiting in [
        OutboxState::Waiting,
        OutboxState::Held,
        OutboxState::Unconfirmed,
        OutboxState::Failed("x".into()),
    ] {
        s.apply(ClientEvent::Outbox(vec![entry(
            "u:1",
            id,
            "vừa viết",
            waiting,
        )]));
        assert!(!s.sending());
    }
    s.apply(ClientEvent::Outbox(vec![entry(
        "u:1",
        id,
        "vừa viết",
        OutboxState::Sending,
    )]));
    assert!(s.sending());
}

#[test]
fn taking_out_an_unconfirmed_message_says_it_may_have_arrived() {
    for edit in [false, true] {
        let mut s = state();
        s.apply(ClientEvent::Outbox(vec![entry(
            "u:1",
            5,
            "không rõ",
            OutboxState::Unconfirmed,
        )]));
        s.apply(if edit {
            ClientEvent::OutboxTaken {
                local_id: LocalId(5),
                taken: true,
            }
        } else {
            ClientEvent::OutboxRemoved {
                local_id: LocalId(5),
                removed: true,
            }
        });
        assert!(rows(&s, "u:1").is_empty());
        assert!(s.info().is_some_and(|i| i.contains("outbox.maybe_arrived")));
    }
}

#[test]
fn a_clock_that_went_back_gives_no_id_the_queue_holds() {
    let mut s = state();
    let hour = 3_600_000;
    let kept = u64::try_from(2 * hour).unwrap();
    s.apply(ClientEvent::Outbox(vec![entry(
        "u:1",
        kept,
        "cũ",
        OutboxState::Held,
    )]));
    let Some(Command::SendText { local_id, .. }) =
        s.send_text(&conv("u:1"), "mới", Timestamp(hour))
    else {
        panic!("no send");
    };
    assert!(local_id.0 > kept, "{local_id:?}");
    assert_eq!(rows(&s, "u:1").len(), 2);
}

#[test]
fn a_message_given_another_id_keeps_its_row_and_the_other_keeps_its_own() {
    let mut s = state();
    // Written before the queue was told: the same id as a message in it.
    s.send_text(&conv("u:1"), "mới", Timestamp(5));
    s.apply(ClientEvent::LocalIdChanged {
        conv: conv("u:1"),
        from: LocalId(5),
        to: LocalId(9),
    });
    s.apply(ClientEvent::Outbox(vec![
        entry("u:1", 5, "cũ", OutboxState::Held),
        entry("u:1", 9, "mới", OutboxState::Waiting),
    ]));
    let mut texts: Vec<String> = rows(&s, "u:1").into_iter().map(|r| r.0).collect();
    texts.sort();
    assert_eq!(texts, ["cũ", "mới"]);
    let window = s.messages(&conv("u:1")).unwrap();
    for (id, text) in [(5, "cũ"), (9, "mới")] {
        let row = window.by_local_id(LocalId(id)).unwrap();
        assert_eq!(row.body.preview_text(), text);
    }
}
