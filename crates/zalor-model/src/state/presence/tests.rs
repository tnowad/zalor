use crate::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, IncomingMessage,
    MessageBody, MsgId, State, Timestamp, UserId,
};

use super::*;

fn uid(s: &str) -> UserId {
    UserId::new(s)
}

fn conv(s: &str) -> ConvId {
    ConvId::new(s)
}

fn t(ms: i64) -> Timestamp {
    Timestamp(ms)
}

/// Signed in as `me`, with a 1-1 chat `u:alice` and a group `g:team`.
fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: uid("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![
        Conversation::new(
            conv("u:alice"),
            ConversationKind::Direct { peer: uid("alice") },
            "Alice",
        ),
        Conversation::new(
            conv("g:team"),
            ConversationKind::Group { member_count: 4 },
            "Team",
        ),
    ]));
    s
}

fn msg(id: &str, sender: &str, ts: i64) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: uid(sender),
        ts: t(ts),
        body: MessageBody::Text("x".into()),
        reactions: crate::Reactions::default(),
    }
}

fn receive(s: &mut State, c: &str, id: &str, sender: &str, ts: i64) {
    s.apply(ClientEvent::MessageReceived {
        conv: conv(c),
        message: msg(id, sender, ts),
    });
}

fn typing(s: &mut State, c: &str, user: &str, activity: Activity, at: i64) {
    s.apply(ClientEvent::Typing {
        conv: conv(c),
        user: uid(user),
        activity,
        client_id: None,
        at: t(at),
        on_pc: false,
    });
}

#[test]
fn typing_expires_after_ten_seconds_and_is_refreshed() {
    let mut s = state();
    typing(&mut s, "g:team", "bob", Activity::Typing, 1_000);
    typing(&mut s, "g:team", "cat", Activity::Typing, 4_000);
    let names = |s: &State, now| -> Vec<String> {
        s.typers(&conv("g:team"), t(now))
            .iter()
            .map(|x| x.user.to_string())
            .collect()
    };
    assert_eq!(names(&s, 5_000), ["bob", "cat"]);
    assert_eq!(s.next_presence_deadline(), Some(t(11_000)));
    // bob's expires at 11 s, cat's at 14 s.
    assert_eq!(names(&s, 11_000), ["cat"]);
    // A repeat from bob replaces his entry instead of adding a second one.
    typing(&mut s, "g:team", "bob", Activity::Typing, 12_000);
    assert_eq!(names(&s, 13_000), ["bob", "cat"]);
    assert!(s.expire_presence(t(14_000)));
    assert_eq!(names(&s, 14_000), ["bob"]);
    assert!(!s.expire_presence(t(14_000)));
    assert!(s.expire_presence(t(22_000)));
    assert_eq!(s.next_presence_deadline(), None);
}

#[test]
fn file_sending_lasts_twenty_seconds_and_cancels_by_client_id() {
    let mut s = state();
    s.apply(ClientEvent::Typing {
        conv: conv("u:alice"),
        user: uid("alice"),
        activity: Activity::SendingFile,
        client_id: Some("c1".into()),
        at: t(0),
        on_pc: false,
    });
    assert_eq!(s.typers(&conv("u:alice"), t(19_999)).len(), 1);
    assert!(s.typers(&conv("u:alice"), t(20_000)).is_empty());
    // Another send's cancellation does not end this one.
    s.apply(ClientEvent::TypingStopped {
        conv: conv("u:alice"),
        user: uid("alice"),
        client_id: Some("other".into()),
    });
    assert_eq!(s.typers(&conv("u:alice"), t(1)).len(), 1);
    s.apply(ClientEvent::TypingStopped {
        conv: conv("u:alice"),
        user: uid("alice"),
        client_id: Some("c1".into()),
    });
    assert!(s.typers(&conv("u:alice"), t(1)).is_empty());
}

#[test]
fn a_hidden_typing_indicator_shows_nobody() {
    let mut s = state();
    typing(&mut s, "u:alice", "alice", Activity::Typing, 0);
    s.set_typing_shown(false);
    assert!(s.typers(&conv("u:alice"), t(1)).is_empty());
    s.set_typing_shown(true);
    assert_eq!(s.typers(&conv("u:alice"), t(1)).len(), 1);
}

#[test]
fn typing_ends_with_the_message_and_own_typing_is_ignored() {
    let mut s = state();
    typing(&mut s, "u:alice", "alice", Activity::Typing, 0);
    typing(&mut s, "u:alice", "me", Activity::Typing, 0);
    assert_eq!(s.typers(&conv("u:alice"), t(1)).len(), 1);
    receive(&mut s, "u:alice", "10", "alice", 500);
    assert!(s.typers(&conv("u:alice"), t(501)).is_empty());
}

#[test]
fn own_typing_is_throttled_per_conversation() {
    let mut s = state();
    let cmd = Command::SendTyping {
        conv: conv("u:alice"),
    };
    assert_eq!(
        s.typing_input(&conv("u:alice"), t(1_000)),
        Some(cmd.clone())
    );
    assert_eq!(s.typing_input(&conv("u:alice"), t(5_000)), None);
    assert_eq!(s.typing_input(&conv("u:alice"), t(10_999)), None);
    // Another conversation has its own clock.
    assert!(s.typing_input(&conv("g:team"), t(5_000)).is_some());
    assert_eq!(
        s.typing_input(&conv("u:alice"), t(11_000)),
        Some(cmd.clone())
    );
    // A clock that went back does not block forever.
    assert_eq!(s.typing_input(&conv("u:alice"), t(0)), Some(cmd));
    // No such conversation: nothing to send.
    assert_eq!(s.typing_input(&conv("u:nobody"), t(0)), None);
}

fn group_with_own_message(s: &mut State) {
    receive(s, "g:team", "100", "bob", 1_000);
    receive(s, "g:team", "110", "me", 2_000);
    receive(s, "g:team", "120", "me", 3_000);
}

fn seen(s: &mut State, c: &str, msg: &str, users: &[&str]) {
    s.apply(ClientEvent::SeenBy {
        conv: conv(c),
        msg: MsgId::new(msg),
        users: users.iter().map(|u| uid(u)).collect(),
    });
}

fn seen_by(s: &State, c: &str, id: &str) -> Vec<String> {
    let m = s
        .messages(&conv(c))
        .unwrap()
        .by_server_id(&MsgId::new(id))
        .unwrap();
    s.seen_by(&conv(c), m)
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn seen_marks_aggregate_per_member_up_to_a_message() {
    let mut s = state();
    group_with_own_message(&mut s);
    seen(&mut s, "g:team", "110", &["bob", "cat"]);
    assert_eq!(seen_by(&s, "g:team", "110"), ["bob", "cat"]);
    assert!(seen_by(&s, "g:team", "120").is_empty());
    // Reading a later message covers the earlier ones too.
    seen(&mut s, "g:team", "120", &["cat", "dan"]);
    assert_eq!(seen_by(&s, "g:team", "110"), ["bob", "cat", "dan"]);
    assert_eq!(seen_by(&s, "g:team", "120"), ["cat", "dan"]);
    // A late receipt for an older message never moves a mark back.
    seen(&mut s, "g:team", "110", &["cat"]);
    assert_eq!(seen_by(&s, "g:team", "120"), ["cat", "dan"]);
    // The account itself (another device) is not a reader.
    seen(&mut s, "g:team", "120", &["me"]);
    assert_eq!(seen_by(&s, "g:team", "120"), ["cat", "dan"]);
    // Incoming messages have no readers.
    assert!(seen_by(&s, "g:team", "100").is_empty());
}

#[test]
fn a_mark_for_an_unloaded_message_compares_by_id() {
    let mut s = state();
    group_with_own_message(&mut s);
    seen(&mut s, "g:team", "999", &["bob"]);
    assert_eq!(seen_by(&s, "g:team", "120"), ["bob"]);
    seen(&mut s, "g:team", "50", &["cat"]);
    assert_eq!(seen_by(&s, "g:team", "110"), ["bob"]);
}

#[test]
fn a_seen_mark_bumps_the_revision_of_the_newest_own_message() {
    let mut s = state();
    group_with_own_message(&mut s);
    let rev = |s: &State, id: &str| {
        s.messages(&conv("g:team"))
            .unwrap()
            .by_server_id(&MsgId::new(id))
            .unwrap()
            .rev
    };
    let (old, newest) = (rev(&s, "110"), rev(&s, "120"));
    seen(&mut s, "g:team", "110", &["bob"]);
    assert_eq!(rev(&s, "110"), old);
    assert_eq!(rev(&s, "120"), newest + 1);
    // No change, no bump.
    seen(&mut s, "g:team", "110", &["bob"]);
    assert_eq!(rev(&s, "120"), newest + 1);
}

#[test]
fn receipt_labels() {
    let mut s = state();
    receive(&mut s, "u:alice", "1", "me", 100);
    receive(&mut s, "g:team", "2", "me", 100);
    let label = |s: &State, c: &str, id: &str| {
        let m = s
            .messages(&conv(c))
            .unwrap()
            .by_server_id(&MsgId::new(id))
            .unwrap();
        s.receipt_label(&conv(c), m)
    };
    assert_eq!(label(&s, "u:alice", "1"), Some(ReceiptLabel::Sent));
    s.apply(ClientEvent::Receipt {
        conv: conv("u:alice"),
        msg: MsgId::new("1"),
        seen: false,
    });
    assert_eq!(label(&s, "u:alice", "1"), Some(ReceiptLabel::Received));
    s.apply(ClientEvent::Receipt {
        conv: conv("u:alice"),
        msg: MsgId::new("1"),
        seen: true,
    });
    assert_eq!(label(&s, "u:alice", "1"), Some(ReceiptLabel::Seen));
    seen(&mut s, "g:team", "2", &["bob", "cat"]);
    assert_eq!(label(&s, "g:team", "2"), Some(ReceiptLabel::Seen));
}

#[test]
fn one_to_one_status_for_a_receipt_without_readers() {
    let mut s = state();
    receive(&mut s, "u:alice", "1", "me", 100);
    s.apply(ClientEvent::Receipt {
        conv: conv("u:alice"),
        msg: MsgId::new("1"),
        seen: true,
    });
    let m = s
        .messages(&conv("u:alice"))
        .unwrap()
        .by_server_id(&MsgId::new("1"))
        .unwrap();
    // No member list came with the receipt: the reader is the peer.
    assert_eq!(s.seen_readers(&conv("u:alice"), m), [&uid("alice")]);
    let roster = s.receipt_roster(&conv("u:alice"), m);
    assert_eq!((roster.seen, roster.received), (vec![uid("alice")], vec![]));
}

#[test]
fn groups_over_the_limit_show_no_seen_status() {
    let mut s = state();
    receive(&mut s, "g:team", "2", "me", 100);
    let big = Conversation::new(
        conv("g:big"),
        ConversationKind::Group {
            member_count: MAX_GROUP_SEEN_MEMBERS + 1,
        },
        "Big",
    );
    let edge = Conversation::new(
        conv("g:edge"),
        ConversationKind::Group {
            member_count: MAX_GROUP_SEEN_MEMBERS,
        },
        "Edge",
    );
    s.apply(ClientEvent::ConversationsLoaded(vec![big, edge]));
    for c in ["g:big", "g:edge"] {
        receive(&mut s, c, "5", "me", 100);
        seen(&mut s, c, "5", &["bob"]);
    }
    let label = |s: &State, c: &str| {
        let m = s
            .messages(&conv(c))
            .unwrap()
            .by_server_id(&MsgId::new("5"))
            .unwrap();
        s.receipt_label(&conv(c), m)
    };
    assert_eq!(label(&s, "g:edge"), Some(ReceiptLabel::Seen));
    // Over the limit a read message shows nothing (the sent and received ones still do).
    assert_eq!(label(&s, "g:big"), None);
    s.apply(ClientEvent::Receipt {
        conv: conv("g:big"),
        msg: MsgId::new("5"),
        seen: false,
    });
    assert_eq!(label(&s, "g:big"), None);
}

#[test]
fn pending_and_failed_labels() {
    let mut s = state();
    receive(&mut s, "u:alice", "1", "me", 100);
    let mut m = s
        .messages(&conv("u:alice"))
        .unwrap()
        .by_server_id(&MsgId::new("1"))
        .unwrap()
        .clone();
    m.status = DeliveryStatus::Pending;
    assert_eq!(
        s.receipt_label(&conv("u:alice"), &m),
        Some(ReceiptLabel::Sending)
    );
    m.status = DeliveryStatus::Failed { reason: "x".into() };
    assert_eq!(
        s.receipt_label(&conv("u:alice"), &m),
        Some(ReceiptLabel::Failed)
    );
}

#[test]
fn online_status_active_for_three_minutes_then_last_seen() {
    let mut s = state();
    let alice = uid("alice");
    assert_eq!(s.online_status(&alice, t(0)), OnlineStatus::Unknown);
    s.apply(ClientEvent::LastOnline {
        users: vec![(alice.clone(), t(1_000_000))],
    });
    assert_eq!(s.online_status(&alice, t(1_000_000)), OnlineStatus::Active);
    assert_eq!(
        s.online_status(&alice, t(1_000_000 + ACTIVE_MS)),
        OnlineStatus::Active
    );
    assert_eq!(
        s.online_status(&alice, t(1_000_001 + ACTIVE_MS)),
        OnlineStatus::LastSeen(t(1_000_000))
    );
    // Older values never move it back; a far-future one is not trusted.
    s.apply(ClientEvent::LastOnline {
        users: vec![(alice.clone(), t(5))],
    });
    assert_eq!(s.last_active(&alice), Some(t(1_000_000)));
    assert_eq!(s.online_status(&alice, t(0)), OnlineStatus::Unknown);
    // Activity (a message, typing) counts as a sign of life.
    receive(&mut s, "u:alice", "1", "alice", 2_000_000);
    assert_eq!(s.last_active(&alice), Some(t(2_000_000)));
    typing(&mut s, "u:alice", "alice", Activity::Typing, 2_500_000);
    assert_eq!(s.last_active(&alice), Some(t(2_500_000)));
    // The account's own activity is not tracked.
    s.apply(ClientEvent::LastOnline {
        users: vec![(uid("me"), t(9))],
    });
    assert_eq!(s.last_active(&uid("me")), None);
}

#[test]
fn last_online_lookup_is_skipped_when_active_or_recent() {
    let mut s = state();
    let ask = |s: &mut State, now| s.refresh_last_online(&conv("u:alice"), t(now));
    let cmd = Command::LoadLastOnline { user: uid("alice") };
    assert_eq!(ask(&mut s, 1_000), Some(cmd.clone()));
    assert_eq!(ask(&mut s, 2_000), None);
    assert_eq!(ask(&mut s, 61_000), Some(cmd));
    s.apply(ClientEvent::LastOnline {
        users: vec![(uid("alice"), t(100_000))],
    });
    // Known to be active: nothing to ask.
    assert_eq!(ask(&mut s, 200_000), None);
    // Groups have no peer.
    assert_eq!(s.refresh_last_online(&conv("g:team"), t(0)), None);
}

/// Official Accounts and My Cloud show no online dot or last-seen line (as the official
/// client), so no lookup is ever made for them, even when their user is known to be active.
#[test]
fn special_chats_have_no_presence_and_no_lookup() {
    let mut s = state();
    let mut oa = Conversation::new(
        conv("u:oa"),
        ConversationKind::Direct { peer: uid("oa") },
        "Zalo",
    );
    oa.special = SpecialChat::Official { verified: true };
    let mut cloud = Conversation::new(
        conv("u:cloud"),
        ConversationKind::Direct { peer: uid("cloud") },
        "My Cloud",
    );
    cloud.special = SpecialChat::MyCloud;
    s.apply(ClientEvent::ConversationsLoaded(vec![oa, cloud]));
    s.apply(ClientEvent::LastOnline {
        users: vec![(uid("oa"), t(100_000)), (uid("cloud"), t(100_000))],
    });
    for c in ["u:oa", "u:cloud"] {
        assert_eq!(s.presence_peer(&conv(c)), None, "{c}");
        assert_eq!(s.refresh_last_online(&conv(c), t(0)), None, "{c}");
        assert_eq!(s.refresh_last_online(&conv(c), t(10_000_000)), None, "{c}");
    }
    assert_eq!(s.presence_peer(&conv("u:alice")), Some(&uid("alice")));
}
