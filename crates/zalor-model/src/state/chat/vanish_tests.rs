//! Disappearing messages on the state (`state/chat/vanish.rs`).

use crate::vanish::{DAY_MS, Denied, HOUR_MS};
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

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let direct = Conversation::new(
        ConvId::new("a"),
        ConversationKind::Direct {
            peer: UserId::new("alice"),
        },
        "Alice",
    );
    let group = Conversation::new(
        ConvId::new("g"),
        ConversationKind::Group { member_count: 3 },
        "Team",
    );
    s.apply(ClientEvent::ConversationsLoaded(vec![direct, group]));
    s
}

fn change(conv: &str, ttl_ms: i64, actor: &str, ts: i64) -> VanishEvent {
    VanishEvent::Changed(TtlChange {
        conv: ConvId::new(conv),
        ttl_ms,
        actor: UserId::new(actor),
        ts: Timestamp(ts),
        sub_act: 0,
        show_line: true,
    })
}

fn texts(s: &State, conv: &str) -> Vec<String> {
    s.messages(&ConvId::new(conv))
        .map(|w| w.iter().map(|m| m.body.preview_text()).collect())
        .unwrap_or_default()
}

#[test]
fn only_the_owner_sets_a_groups_time() {
    let mut s = state();
    let g = ConvId::new("g");
    assert_eq!(s.ttl_denied(&g), Some(Denied::NotOwner));
    assert!(s.set_conv_ttl(&g, DAY_MS).is_none());
    assert_eq!(s.ttl_denied(&ConvId::new("a")), None);
    assert!(s.ttl_row_shown(&g), "the row shows, with the reason");
}

#[test]
fn only_the_pickers_durations_are_sent_and_a_repeat_is_not() {
    let mut s = state();
    let a = ConvId::new("a");
    assert!(s.set_conv_ttl(&a, 12345).is_none());
    assert_eq!(
        s.set_conv_ttl(&a, DAY_MS),
        Some(Command::Vanish(VanishCommand::Set {
            conv: a.clone(),
            ttl_ms: DAY_MS
        }))
    );
    s.apply(ClientEvent::Vanish(change("a", DAY_MS, "me", 10)));
    assert_eq!(s.conv_ttl(&a), DAY_MS);
    assert!(s.set_conv_ttl(&a, DAY_MS).is_none(), "already so");
    assert!(s.set_conv_ttl(&a, 0).is_some(), "Never turns it off");
}

#[test]
fn a_change_leaves_a_line_once_even_when_it_echoes() {
    let mut s = state();
    s.apply(ClientEvent::Vanish(change("a", DAY_MS, "me", 1_000)));
    s.apply(ClientEvent::Vanish(change("a", DAY_MS, "me", 3_000)));
    // Kept as data, with the English sentence in front.
    let kept = texts(&s, "a");
    assert_eq!(kept.len(), 1);
    let line = crate::system_line::decode(&kept[0]).unwrap();
    assert_eq!(
        line.fallback,
        "You set the disappearing time for messages to 1 day."
    );
    assert_eq!(line.key, "vanish.line_set");
    s.apply(ClientEvent::Vanish(change("a", 0, "alice", 60_000)));
    assert_eq!(texts(&s, "a").len(), 2);
    assert_eq!(s.conv_ttl(&ConvId::new("a")), 0);
}

#[test]
fn a_change_without_a_line_still_sets_the_time() {
    let mut s = state();
    s.apply(ClientEvent::Vanish(VanishEvent::Changed(TtlChange {
        show_line: false,
        ..match change("a", HOUR_MS, "alice", 5) {
            VanishEvent::Changed(c) => c,
            _ => unreachable!(),
        }
    })));
    assert_eq!(s.conv_ttl(&ConvId::new("a")), HOUR_MS);
    assert!(texts(&s, "a").is_empty());
}

#[test]
fn the_first_own_change_asks_for_the_introduction_once() {
    let mut s = state();
    s.apply(ClientEvent::Vanish(change("a", HOUR_MS, "alice", 1)));
    assert!(!s.vanish().intro_due(), "somebody else's change");
    s.apply(ClientEvent::Vanish(change("a", DAY_MS, "me", 100_000)));
    assert!(s.vanish().intro_due());
    s.vanish.intro_done();
    s.apply(ClientEvent::Vanish(change("a", 0, "me", 200_000)));
    s.apply(ClientEvent::Vanish(change("a", HOUR_MS, "me", 300_000)));
    assert!(!s.vanish().intro_due());
}

#[test]
fn expired_messages_leave_the_log_the_preview_and_the_stars() {
    let mut s = state();
    let a = ConvId::new("a");
    s.open_conversation(&a);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: vec![
            msg("1", "alice", 1_000),
            msg("2", "alice", 2_000),
            msg("3", "alice", 3_000),
        ],
        has_older: false,
    });
    s.apply(ClientEvent::Vanish(VanishEvent::MessageTtls(vec![
        (MsgId::new("1"), HOUR_MS),
        (MsgId::new("2"), DAY_MS),
    ])));
    let uid2 = s
        .messages(&a)
        .and_then(|w| w.by_server_id(&MsgId::new("2")))
        .map(|m| m.uid)
        .unwrap();
    assert!(s.set_starred(&a, uid2, true, Timestamp(5)));

    assert!(s.sweep_vanished(1_000 + HOUR_MS - 1).is_empty());
    assert_eq!(texts(&s, "a").len(), 3);

    let commands = s.sweep_vanished(1_000 + HOUR_MS);
    assert_eq!(
        commands,
        [Command::Vanish(VanishCommand::Purge {
            conv: a.clone(),
            ids: vec![MsgId::new("1")]
        })]
    );
    assert_eq!(texts(&s, "a"), ["t2", "t3"]);

    let commands = s.sweep_vanished(2_000 + DAY_MS);
    assert_eq!(commands.len(), 1);
    assert_eq!(texts(&s, "a"), ["t3"], "a message without a ttl stays");
    assert!(!s.is_starred(&a, &MsgId::new("2")));
    assert_eq!(
        s.conversation(&a)
            .and_then(|c| c.last_message.as_ref())
            .map(|p| p.text.as_str()),
        Some("t3")
    );
    assert!(
        s.sweep_vanished(i64::MAX).is_empty(),
        "nothing left to time"
    );
}

#[test]
fn a_message_sent_in_a_timed_chat_carries_the_chats_time() {
    let mut s = state();
    let a = ConvId::new("a");
    s.apply(ClientEvent::Vanish(change("a", HOUR_MS, "alice", 1)));
    s.open_conversation(&a);
    s.send_text(&a, "hi", Timestamp(5_000));
    let m = s.messages(&a).unwrap().iter().last().unwrap().clone();
    assert_eq!(s.message_ttl(&m), HOUR_MS);
    // Pending sends are kept even when they would be due.
    assert!(s.sweep_vanished(10 * HOUR_MS).is_empty());
}

#[test]
fn the_snapshot_keeps_the_times_and_the_restore_sweeps() {
    let mut s = state();
    let a = ConvId::new("a");
    s.apply(ClientEvent::Vanish(VanishEvent::Loaded(vec![(
        a.clone(),
        DAY_MS,
    )])));
    s.open_conversation(&a);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: vec![msg("1", "alice", 1_000), msg("2", "alice", 2_000)],
        has_older: false,
    });
    s.apply(ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(
        MsgId::new("1"),
        HOUR_MS,
    )])));
    let snapshot = s.snapshot(50).unwrap();
    assert_eq!(snapshot.vanish.conversations, [(a.clone(), DAY_MS)]);
    assert_eq!(snapshot.vanish.messages, [(MsgId::new("1"), HOUR_MS)]);

    let mut fresh = State::new();
    fresh.restore(snapshot);
    assert_eq!(fresh.conv_ttl(&a), DAY_MS);
    assert_eq!(texts(&fresh, "a"), ["t1", "t2"]);
    fresh.sweep_vanished(1_000 + HOUR_MS);
    assert_eq!(texts(&fresh, "a"), ["t2"]);
}

#[test]
fn a_failed_change_is_shown_as_the_states_error() {
    let mut s = state();
    s.apply(ClientEvent::Vanish(VanishEvent::SetFailed {
        conv: ConvId::new("a"),
        reason: "nope".into(),
    }));
    assert_eq!(s.last_error().and_then(|t| t.lines().next()), Some("nope"));
}

#[test]
fn recalled_deleted_and_disappeared_messages_are_withdrawn() {
    let mut s = state();
    let a = ConvId::new("a");
    s.open_conversation(&a);
    assert_eq!(s.next_vanish_ms(), None);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: ["1", "2", "3"]
            .iter()
            .zip(1..)
            .map(|(id, n)| msg(id, "alice", n * 1_000))
            .collect(),
        has_older: false,
    });
    s.apply(ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(
        MsgId::new("3"),
        HOUR_MS,
    )])));
    assert_eq!(s.next_vanish_ms(), Some(3_000 + HOUR_MS));
    s.apply(ClientEvent::MessageRecalled {
        conv: a.clone(),
        msg: MsgId::new("1"),
    });
    s.apply(ClientEvent::MessageDeleted {
        conv: a.clone(),
        msg: MsgId::new("2"),
    });
    s.sweep_vanished(3_000 + HOUR_MS);
    let gone: Vec<_> = s.take_withdrawn().into_iter().map(|(_, m)| m).collect();
    assert_eq!(gone, ["1", "2", "3"].map(MsgId::new));
    assert!(s.take_withdrawn().is_empty());
    assert_eq!(s.next_vanish_ms(), None);
}
