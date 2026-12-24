//! Recall and multi-message forward commands (`state/message/recall.rs`).

use crate::recall::{MAX_PER_RECALL, RECALL_MAX_MS, RecallRefusal};
use crate::*;

fn msg(server: &str, sender: &str, ts: i64) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(ts),
        body: MessageBody::Text(format!("t{server}")),
        reactions: Reactions::default(),
    }
}

fn loaded(messages: Vec<IncomingMessage>) -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    let conv = |id: &str, peer: &str| {
        Conversation::new(
            ConvId::new(id),
            ConversationKind::Direct {
                peer: UserId::new(peer),
            },
            peer,
        )
    };
    s.apply(ClientEvent::ConversationsLoaded(vec![
        conv("a", "alice"),
        conv("b", "bob"),
    ]));
    let a = ConvId::new("a");
    s.open_conversation(&a);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a,
        messages,
        has_older: false,
    });
    s
}

fn uid(s: &State, server: &str) -> u64 {
    s.messages(&ConvId::new("a"))
        .and_then(|w| w.by_server_id(&MsgId::new(server)))
        .map(|m| m.uid)
        .unwrap()
}

#[test]
fn recall_takes_only_young_own_messages() {
    let now = 1_000_000_000;
    let mut s = loaded(vec![
        msg("1", "alice", now - 1000),
        msg("2", "me", now - 1000),
        msg("3", "me", now - RECALL_MAX_MS - 5),
    ]);
    let a = ConvId::new("a");
    let (theirs, mine, old) = (uid(&s, "1"), uid(&s, "2"), uid(&s, "3"));
    assert!(!s.can_recall(&a, theirs, now));
    assert!(s.can_recall(&a, mine, now));
    assert!(!s.can_recall(&a, old, now));
    assert!(!s.can_recall_all(&a, &[mine, theirs], now));
    assert_eq!(
        s.recall(&a, &[mine, mine], now),
        Ok(Command::Recall {
            conv: a.clone(),
            msgs: vec![MsgId::new("2")],
        })
    );
    assert_eq!(s.recall(&a, &[old], now), Err(RecallRefusal::Expired));
    assert_eq!(
        s.recall(&a, &[mine, theirs], now),
        Err(RecallRefusal::Unavailable)
    );
    assert_eq!(s.recall(&a, &[], now), Err(RecallRefusal::Unavailable));
}

#[test]
fn recall_refuses_more_than_the_limit() {
    let uids: Vec<u64> = (0..=MAX_PER_RECALL as u64).collect();
    let mut s = loaded(vec![msg("1", "me", 1)]);
    assert_eq!(
        s.recall(&ConvId::new("a"), &uids, 2),
        Err(RecallRefusal::TooMany)
    );
}

#[test]
fn forward_many_goes_oldest_first_and_needs_every_message_forwardable() {
    let mut s = loaded(vec![
        msg("1", "alice", 10),
        msg("2", "me", 20),
        IncomingMessage {
            body: MessageBody::Recalled,
            ..msg("3", "alice", 30)
        },
    ]);
    let a = ConvId::new("a");
    let (u1, u2, u3) = (uid(&s, "1"), uid(&s, "2"), uid(&s, "3"));
    let b = [ConvId::new("b")];
    assert_eq!(
        s.forward_many(&a, &[u2, u1], &b, " hi "),
        Some(Command::ForwardMany {
            conv: a.clone(),
            msgs: vec![MsgId::new("1"), MsgId::new("2")],
            targets: vec![ConvId::new("b")],
            note: Some("hi".into()),
            drop_caption: false,
        })
    );
    assert!(!s.can_forward_all(&a, &[u1, u3]));
    assert!(s.forward_many(&a, &[u1, u3], &b, "").is_none());
    assert!(s.forward_many(&a, &[u1], &[], "").is_none());
}

#[test]
fn a_failed_recall_shows_the_originals_two_errors() {
    let mut s = loaded(vec![]);
    s.apply(ClientEvent::RecallFailed {
        conv: ConvId::new("a"),
        code: Some(211),
        reason: String::new(),
    });
    assert!(
        s.last_error()
            .unwrap()
            .contains("hasn't supported recalling")
    );
    s.apply(ClientEvent::RecallFailed {
        conv: ConvId::new("a"),
        code: Some(5),
        reason: String::new(),
    });
    assert_eq!(
        s.last_error().and_then(|t| t.lines().next()),
        Some("Recall of messages failed (5)")
    );
}
