//! The notification center: mentions and reactions becoming notices, the unread rule, the
//! five-minute bump rule, the three-day window and the clean-up.

use crate::notices::{BUMP_AFTER_MS, MAX_REACTIONS, NoticeKind, NoticeStore, ReactionNotice};
use crate::*;

fn me() -> UserId {
    UserId::new("me")
}

fn rich(text: &str, uid: &str, kind: MentionKind) -> MessageBody {
    MessageBody::RichText(RichText {
        text: text.into(),
        mentions: vec![Mention {
            uid: uid.into(),
            pos: 0,
            len: 3,
            kind,
        }],
        ..RichText::default()
    })
}

fn msg(server: &str, ts: i64, sender: &str, body: MessageBody) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(ts),
        body,
        reactions: Reactions::default(),
    }
}

fn mention(server: &str, ts: i64) -> IncomingMessage {
    msg(server, ts, "bob", rich("@Me x", "me", MentionKind::User))
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let group = |id: &str| {
        Conversation::new(
            ConvId::new(id),
            ConversationKind::Group { member_count: 3 },
            "Team",
        )
    };
    s.apply(ClientEvent::ConversationsLoaded(vec![
        group("g"),
        group("h"),
    ]));
    s
}

fn receive(s: &mut State, conv: &str, m: IncomingMessage) {
    s.apply(ClientEvent::MessageReceived {
        conv: ConvId::new(conv),
        message: m,
    });
}

/// A moment after every reaction made during the test, and well inside the three days.
fn far() -> Timestamp {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    Timestamp(i64::try_from(ms).unwrap() + 1000)
}

#[test]
fn mentions_of_me_and_all_are_notices_other_text_is_not() {
    let mut s = state();
    receive(&mut s, "g", mention("1", 100));
    receive(
        &mut s,
        "g",
        msg("2", 200, "bob", rich("@All hi", "-1", MentionKind::All)),
    );
    receive(
        &mut s,
        "g",
        msg("3", 300, "bob", rich("@Eve hi", "eve", MentionKind::User)),
    );
    receive(
        &mut s,
        "g",
        msg("4", 400, "bob", MessageBody::Text("@Me".into())),
    );
    // Own message mentioning myself does not count (`fromUid != "0"`).
    receive(
        &mut s,
        "g",
        msg("5", 500, "me", rich("@Me", "me", MentionKind::User)),
    );
    let ids: Vec<_> = s
        .mention_notices()
        .iter()
        .map(|n| n.server_id.as_str())
        .collect();
    assert_eq!(ids, ["2", "1"], "newest send time first");
    assert_eq!(s.mention_notices()[0].kind, NoticeKind::All);
    assert_eq!(s.mention_notices()[1].kind, NoticeKind::Me);
    // Delivered again (history over realtime): still one row.
    receive(&mut s, "g", mention("1", 100));
    assert_eq!(s.mention_notices().len(), 2);
}

#[test]
fn a_mention_is_unread_until_its_chat_is_read_or_it_is_dismissed() {
    let mut s = state();
    let g = ConvId::new("g");
    receive(&mut s, "g", mention("1", 100));
    receive(&mut s, "g", mention("2", 200));
    assert!(s.mention_notices().iter().all(|n| s.mention_unread(n)));
    s.dismiss_mention(&g, &MsgId::new("2"));
    let unread: Vec<_> = s
        .mention_notices()
        .iter()
        .filter(|n| s.mention_unread(n))
        .map(|n| n.server_id.as_str())
        .collect();
    assert_eq!(unread, ["1"]);
    // Opening the chat clears its unread count: nothing is unread any more.
    s.open_conversation(&g);
    assert!(s.mention_notices().iter().all(|n| !s.mention_unread(n)));
}

#[test]
fn a_message_in_the_open_chat_is_never_unread_and_history_feeds_the_list() {
    let mut s = state();
    s.open_conversation(&ConvId::new("g"));
    receive(&mut s, "g", mention("1", 100));
    s.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("h"),
        messages: vec![mention("2", 50)],
        has_older: false,
    });
    assert_eq!(s.mention_notices().len(), 2);
    assert!(s.mention_notices().iter().all(|n| !n.unread));
}

fn reacted_state() -> State {
    let mut s = state();
    let g = ConvId::new("g");
    s.apply(ClientEvent::HistoryLoaded {
        conv: g.clone(),
        messages: vec![
            msg("m1", 10, "me", MessageBody::Text("mine".into())),
            msg("x", 20, "bob", MessageBody::Text("theirs".into())),
        ],
        has_older: false,
    });
    s
}

fn react(s: &mut State, msg: &str, user: &str, emoji: Option<&str>) {
    s.apply(ClientEvent::ReactionChanged {
        conv: ConvId::new("g"),
        msg: MsgId::new(msg),
        user: UserId::new(user),
        emoji: emoji.map(str::to_owned),
        action: None,
    });
}

#[test]
fn only_reactions_of_others_on_own_messages_are_notices() {
    let mut s = reacted_state();
    react(&mut s, "x", "bob", Some("❤"));
    react(&mut s, "m1", "me", Some("👍"));
    assert!(s.reaction_notices(far()).is_empty());
    react(&mut s, "m1", "bob", Some("❤"));
    let list = s.reaction_notices(far());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].icon, "❤");
    assert_eq!(list[0].reactor, UserId::new("bob"));
    assert_eq!(list[0].body, MessageBody::Text("mine".into()));
    assert!(list[0].unread);
    // Taking every reaction back removes the row (the own one counts: `mapHasItem(reactions)`).
    react(&mut s, "m1", "bob", None);
    assert_eq!(s.reaction_notices(far()).len(), 1);
    react(&mut s, "m1", "me", None);
    assert!(s.reaction_notices(far()).is_empty());
}

#[test]
fn reaction_rows_older_than_three_days_are_hidden() {
    let mut s = reacted_state();
    react(&mut s, "m1", "bob", Some("❤"));
    let at = s.reaction_notices(far())[0].updated.0;
    assert_eq!(s.reaction_notices(Timestamp(at + 3 * 86_400_000)).len(), 1);
    assert!(
        s.reaction_notices(Timestamp(at + 3 * 86_400_000 + 1))
            .is_empty()
    );
}

#[test]
fn the_chat_being_opened_reads_its_reactions() {
    let mut s = reacted_state();
    react(&mut s, "m1", "bob", Some("❤"));
    assert!(s.reaction_notices(far())[0].unread);
    s.open_conversation(&ConvId::new("g"));
    assert!(!s.reaction_notices(far())[0].unread);
}

fn item(msg: &str, updated: i64, icon: &str) -> ReactionNotice {
    ReactionNotice {
        conv: ConvId::new("g"),
        server_id: MsgId::new(msg),
        ts: Timestamp(1),
        body: MessageBody::Text(msg.into()),
        reactor: UserId::new("bob"),
        icon: icon.into(),
        updated: Timestamp(updated),
        unread: true,
    }
}

fn order(s: &NoticeStore) -> Vec<String> {
    s.reactions()
        .iter()
        .map(|r| r.server_id.as_str().to_owned())
        .collect()
}

#[test]
fn the_store_bumps_a_reacted_message_only_after_five_minutes() {
    let mut store = NoticeStore::default();
    store.add_reaction(item("a", 1_000, "x"));
    store.add_reaction(item("b", 2_000, "x"));
    assert_eq!(order(&store), ["b", "a"]);
    // A second reaction on "a" within five minutes: updated in place, time kept.
    store.add_reaction(item("a", 1_000 + BUMP_AFTER_MS - 1, "y"));
    assert_eq!(order(&store), ["b", "a"]);
    assert_eq!(store.reactions()[1].icon, "y");
    assert_eq!(store.reactions()[1].updated, Timestamp(1_000));
    // Five minutes later: to the top with the new time.
    store.add_reaction(item("a", 1_000 + BUMP_AFTER_MS, "z"));
    assert_eq!(order(&store), ["a", "b"]);
    assert_eq!(
        store.reactions()[0].updated,
        Timestamp(1_000 + BUMP_AFTER_MS)
    );
}

#[test]
fn the_reaction_cache_keeps_a_hundred() {
    let mut store = NoticeStore::default();
    for i in 0..MAX_REACTIONS + 20 {
        store.add_reaction(item(&format!("m{i}"), i64::try_from(i).unwrap(), "x"));
    }
    assert_eq!(store.reactions().len(), MAX_REACTIONS);
    assert_eq!(store.reactions()[0].server_id, MsgId::new("m119"));
}

#[test]
fn recall_delete_and_conversation_removal_drop_notices() {
    let mut s = state();
    let g = ConvId::new("g");
    for (id, ts) in [("1", 100), ("2", 200), ("3", 300)] {
        receive(&mut s, "g", mention(id, ts));
    }
    s.apply(ClientEvent::MessageRecalled {
        conv: g.clone(),
        msg: MsgId::new("1"),
    });
    s.apply(ClientEvent::MessageDeleted {
        conv: g.clone(),
        msg: MsgId::new("2"),
    });
    assert_eq!(s.mention_notices().len(), 1);
    s.drop_notices_of(&g, &MsgId::new("3"));
    assert!(s.mention_notices().is_empty());
    receive(&mut s, "g", mention("4", 400));
    s.delete_conversation(&g);
    assert!(s.mention_notices().is_empty());
}

#[test]
fn notices_survive_the_cache_and_an_old_cache_has_none() {
    let mut s = state();
    receive(&mut s, "g", mention("1", 100));
    let snapshot = s.snapshot(50).unwrap();
    let json = serde_json::to_string(&snapshot).unwrap();
    let back: Snapshot = serde_json::from_str(&json).unwrap();
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(back)));
    assert_eq!(fresh.mention_notices(), s.mention_notices());
    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
    value.as_object_mut().unwrap().remove("notices");
    let old: Snapshot = serde_json::from_value(value).unwrap();
    assert!(old.notices.is_empty());
    let plain = state().snapshot(50).unwrap();
    assert!(!serde_json::to_string(&plain).unwrap().contains("notices"));
}
