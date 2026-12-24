//! Starring on the state: the list, recall / delete clean-up and the cache.

use crate::*;

fn me() -> UserId {
    UserId::new("me")
}

fn msg(server: &str, ts: i64, body: MessageBody) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: UserId::new("bob"),
        ts: Timestamp(ts),
        body,
        reactions: Reactions::default(),
    }
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let conv = |id: &str| {
        Conversation::new(
            ConvId::new(id),
            ConversationKind::Direct {
                peer: UserId::new("bob"),
            },
            "Bob",
        )
    };
    s.apply(ClientEvent::ConversationsLoaded(vec![conv("a"), conv("b")]));
    s.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("a"),
        messages: vec![
            msg("1", 100, MessageBody::Text("one".into())),
            msg("2", 200, MessageBody::Text("two".into())),
            msg("3", 300, MessageBody::Recalled),
        ],
        has_older: false,
    });
    s
}

fn uid(s: &State, conv: &str, server: &str) -> u64 {
    s.messages(&ConvId::new(conv))
        .unwrap()
        .by_server_id(&MsgId::new(server))
        .unwrap()
        .uid
}

#[test]
fn star_and_unstar_a_message() {
    let mut s = state();
    let a = ConvId::new("a");
    let changes = s.changes();
    assert!(s.set_starred(&a, uid(&s, "a", "1"), true, Timestamp(1000)));
    assert!(s.changes() > changes, "the cache is saved");
    assert!(s.is_starred(&a, &MsgId::new("1")));
    assert!(s.set_starred(&a, uid(&s, "a", "2"), true, Timestamp(2000)));
    let order: Vec<_> = s.starred().iter().map(|m| m.server_id.as_str()).collect();
    assert_eq!(order, ["2", "1"], "newest star first");
    assert_eq!(s.starred()[1].body, MessageBody::Text("one".into()));
    assert_eq!(s.starred()[1].ts, Timestamp(100));
    // Twice: nothing changes.
    assert!(!s.set_starred(&a, uid(&s, "a", "1"), true, Timestamp(3000)));
    assert!(s.set_starred(&a, uid(&s, "a", "1"), false, Timestamp(3000)));
    assert!(!s.is_starred(&a, &MsgId::new("1")));
}

#[test]
fn a_recalled_message_cannot_be_starred() {
    let mut s = state();
    let a = ConvId::new("a");
    assert!(!s.set_starred(&a, uid(&s, "a", "3"), true, Timestamp(1)));
    assert!(s.starred().is_empty());
}

#[test]
fn recall_delete_and_conversation_removal_drop_stars() {
    let mut s = state();
    let a = ConvId::new("a");
    for id in ["1", "2"] {
        s.set_starred(&a, uid(&s, "a", id), true, Timestamp(10));
    }
    s.apply(ClientEvent::MessageRecalled {
        conv: a.clone(),
        msg: MsgId::new("1"),
    });
    assert!(!s.is_starred(&a, &MsgId::new("1")));
    s.apply(ClientEvent::MessageDeleted {
        conv: a.clone(),
        msg: MsgId::new("2"),
    });
    assert!(s.starred().is_empty());
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: vec![msg("9", 900, MessageBody::Text("nine".into()))],
        has_older: false,
    });
    s.set_starred(&a, uid(&s, "a", "9"), true, Timestamp(11));
    assert_eq!(s.starred().len(), 1);
    s.delete_conversation(&a);
    assert!(s.starred().is_empty());
}

#[test]
fn stars_survive_the_cache_and_an_old_cache_has_none() {
    let mut s = state();
    let a = ConvId::new("a");
    s.set_starred(&a, uid(&s, "a", "1"), true, Timestamp(10));
    s.set_starred(&a, uid(&s, "a", "2"), true, Timestamp(20));
    let snapshot = s.snapshot(50).unwrap();
    let json = serde_json::to_string(&snapshot).unwrap();
    let back: Snapshot = serde_json::from_str(&json).unwrap();
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(back)));
    assert_eq!(fresh.starred(), s.starred());

    // A cache written before stars existed still loads.
    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
    value.as_object_mut().unwrap().remove("starred");
    let old: Snapshot = serde_json::from_value(value).unwrap();
    assert!(old.starred.is_empty());
    // And a snapshot without stars does not even write the key.
    let plain = state().snapshot(50).unwrap();
    assert!(!serde_json::to_string(&plain).unwrap().contains("starred"));
}
