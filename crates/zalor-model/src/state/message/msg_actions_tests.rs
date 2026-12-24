//! Forward, delete for me, add members, the "new messages" mark and search.

use crate::group_invite::{InviteProblem, Refusal, ReportLine};
use crate::*;

fn me() -> UserId {
    UserId::new("me")
}

fn user(id: &str) -> UserId {
    UserId::new(id)
}

fn direct(id: &str, peer: &str, unread: u32) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new(id),
        ConversationKind::Direct { peer: user(peer) },
        peer,
    );
    c.unread = unread;
    c
}

fn group(id: &str, members: u32) -> Conversation {
    Conversation::new(
        ConvId::new(id),
        ConversationKind::Group {
            member_count: members,
        },
        "Team",
    )
}

fn msg(server: &str, sender: &str, ts: i64, body: MessageBody) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: user(sender),
        ts: Timestamp(ts),
        body,
        reactions: Reactions::default(),
    }
}

fn text(server: &str, sender: &str, ts: i64, t: &str) -> IncomingMessage {
    msg(server, sender, ts, MessageBody::Text(t.into()))
}

fn state(convs: Vec<Conversation>) -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(convs));
    s
}

fn uid_of(s: &State, conv: &str, server: &str) -> u64 {
    s.messages(&ConvId::new(conv))
        .and_then(|w| w.by_server_id(&MsgId::new(server)))
        .map(|m| m.uid)
        .unwrap()
}

#[test]
fn divider_sits_above_the_oldest_unread_message() {
    let mut s = state(vec![direct("a", "alice", 2)]);
    let a = ConvId::new("a");
    let cmds = s.open_conversation(&a);
    assert!(matches!(cmds[0], Command::LoadHistory { .. }));
    // Nothing loaded yet: no place for the divider.
    assert_eq!(s.first_unread(&a), None);
    assert_eq!(s.unread_at_open(&a), 2);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: vec![
            text("1", "alice", 10, "old"),
            text("2", "me", 20, "mine"),
            text("3", "alice", 30, "new 1"),
            text("4", "alice", 40, "new 2"),
        ],
        has_older: true,
    });
    assert_eq!(s.first_unread(&a), Some(uid_of(&s, "a", "3")));
    // A message that arrives while the chat is open does not move the divider.
    s.apply(ClientEvent::MessageReceived {
        conv: a.clone(),
        message: text("5", "alice", 50, "later"),
    });
    assert_eq!(s.first_unread(&a), Some(uid_of(&s, "a", "3")));
    // Leaving the chat takes it away.
    s.close_conversation();
    assert_eq!(s.first_unread(&a), None);
}

#[test]
fn divider_waits_for_older_pages_when_more_are_unread_than_loaded() {
    let mut s = state(vec![direct("a", "alice", 3)]);
    let a = ConvId::new("a");
    s.open_conversation(&a);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: vec![text("2", "alice", 20, "x"), text("3", "alice", 30, "y")],
        has_older: true,
    });
    assert_eq!(s.first_unread(&a), None, "the third unread is not loaded");
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: vec![text("1", "alice", 10, "w")],
        has_older: false,
    });
    assert_eq!(s.first_unread(&a), Some(uid_of(&s, "a", "1")));
}

#[test]
fn no_divider_without_unread_messages() {
    let mut s = state(vec![direct("a", "alice", 0)]);
    let a = ConvId::new("a");
    s.open_conversation(&a);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: vec![text("1", "alice", 10, "x")],
        has_older: false,
    });
    assert_eq!(s.first_unread(&a), None);
}

fn loaded() -> State {
    let mut s = state(vec![direct("a", "alice", 0), direct("b", "bob", 0)]);
    let a = ConvId::new("a");
    s.open_conversation(&a);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a,
        messages: vec![
            text("1", "alice", 10, "Hello"),
            msg("2", "alice", 20, MessageBody::Recalled),
            text("3", "me", 30, "Hi"),
        ],
        has_older: false,
    });
    s
}

#[test]
fn forward_command_shape() {
    let mut s = loaded();
    let a = ConvId::new("a");
    let uid = uid_of(&s, "a", "1");
    let cmd = s
        .forward(
            &a,
            uid,
            &[ConvId::new("b"), ConvId::new("b"), ConvId::new("missing")],
            "  look  ",
        )
        .unwrap();
    assert_eq!(
        cmd,
        Command::Forward {
            conv: a.clone(),
            msg: MsgId::new("1"),
            targets: vec![ConvId::new("b")],
            note: Some("look".into()),
            drop_caption: false,
        }
    );
    let cmd = s.forward(&a, uid, &[ConvId::new("b")], " ").unwrap();
    assert!(matches!(cmd, Command::Forward { note: None, .. }));
    // Nobody to forward to, a recalled message, an unknown message.
    assert!(s.forward(&a, uid, &[], "").is_none());
    assert!(
        s.forward(&a, uid_of(&s, "a", "2"), &[ConvId::new("b")], "")
            .is_none()
    );
    assert!(s.forward(&a, 9999, &[ConvId::new("b")], "").is_none());
}

#[test]
fn forward_results_show_a_line() {
    let mut s = loaded();
    s.apply(ClientEvent::Forwarded {
        sent: vec![ConvId::new("b")],
        failed: vec![],
    });
    assert_eq!(
        s.info().and_then(|t| t.lines().next()),
        Some("Forwarded to 1 conversation")
    );
    s.apply(ClientEvent::Forwarded {
        sent: vec![],
        failed: vec![(ConvId::new("a"), "refused".into())],
    });
    assert!(s.last_error().unwrap().contains("refused"));
}

#[test]
fn delete_for_me_removes_the_message_and_fixes_the_preview() {
    let mut s = loaded();
    let a = ConvId::new("a");
    let mine = uid_of(&s, "a", "3");
    let cmd = s.delete_for_me(&a, mine).unwrap();
    assert_eq!(
        cmd,
        Command::DeleteMessage {
            conv: a.clone(),
            msg: MsgId::new("3"),
            only_me: true,
        }
    );
    // Nothing changes until the server confirms.
    assert_eq!(s.messages(&a).unwrap().len(), 3);
    s.apply(ClientEvent::MessageDeleted {
        conv: a.clone(),
        msg: MsgId::new("3"),
    });
    let w = s.messages(&a).unwrap();
    assert_eq!(w.len(), 2);
    assert!(w.by_server_id(&MsgId::new("3")).is_none());
    // Applying it twice (the echo from another device) is harmless.
    s.apply(ClientEvent::MessageDeleted {
        conv: a.clone(),
        msg: MsgId::new("3"),
    });
    assert_eq!(s.messages(&a).unwrap().len(), 2);
    assert_eq!(
        s.conversation(&a)
            .and_then(|c| c.last_message.as_ref())
            .map(|p| p.text.as_str()),
        Some(RECALLED_TEXT)
    );
    // Pending sends have no server id to delete.
    s.send_text(&a, "pending", Timestamp(99)).unwrap();
    let pending = s.messages(&a).unwrap().last().unwrap().uid;
    assert!(s.delete_for_me(&a, pending).is_none());
    s.apply(ClientEvent::DeleteFailed {
        conv: a,
        msg: MsgId::new("3"),
        reason: "offline".into(),
    });
    assert_eq!(
        s.last_error().and_then(|t| t.lines().next()),
        Some("offline")
    );
}

#[test]
fn add_members_flow() {
    let mut s = state(vec![group("g", 3), direct("a", "alice", 0)]);
    let g = ConvId::new("g");
    s.apply(ClientEvent::GroupMembersLoaded {
        conv: g.clone(),
        members: GroupMembers {
            members: vec![me(), user("u1")],
            admins: vec![],
            owner: None,
        },
        profiles: vec![],
    });
    // Existing members, the account itself and repeats are left out.
    let cmd = s
        .add_members(&g, &[user("u1"), me(), user("u2"), user("u2"), user("u3")])
        .unwrap();
    assert_eq!(
        cmd,
        Command::AddMembers {
            conv: g.clone(),
            users: vec![user("u2"), user("u3")],
        }
    );
    assert!(s.add_members(&g, &[user("u1")]).is_none());
    assert!(s.add_members(&ConvId::new("a"), &[user("u2")]).is_none());
    s.apply(ClientEvent::MembersAdded {
        conv: g.clone(),
        added: vec![user("u2")],
        refused: vec![Refusal {
            problem: InviteProblem::AlreadyMember,
            users: vec![user("u3")],
        }],
    });
    let report = s.invites().report.clone().unwrap();
    assert_eq!(report.added, 1);
    assert_eq!(
        report.lines,
        [ReportLine::Person(user("u3"), InviteProblem::AlreadyMember)]
    );
    s.dismiss_invite_report();
    assert!(matches!(
        s.conversation(&g).unwrap().kind,
        ConversationKind::Group { member_count: 4 }
    ));
    assert!(
        s.composer()
            .members(&g)
            .unwrap()
            .members
            .contains(&user("u2"))
    );
    // Nobody added: the report says so.
    s.apply(ClientEvent::MembersAdded {
        conv: g,
        added: vec![],
        refused: vec![Refusal {
            problem: InviteProblem::Stranger,
            users: vec![user("u3"), user("u4")],
        }],
    });
    let report = s.invites().report.clone().unwrap();
    assert_eq!((report.added, report.lines.len()), (0, 2));
}

#[test]
fn search_is_accent_insensitive_and_chronological() {
    let mut s = state(vec![direct("a", "alice", 0)]);
    let a = ConvId::new("a");
    s.open_conversation(&a);
    s.apply(ClientEvent::HistoryLoaded {
        conv: a.clone(),
        messages: vec![
            text("1", "alice", 10, "Đi Đà Nẵng nhé"),
            text("2", "me", 20, "ok"),
            msg(
                "3",
                "alice",
                30,
                MessageBody::Link(LinkPreview {
                    url: "https://x.test".into(),
                    title: "Vé đà nẵng".into(),
                    ..LinkPreview::default()
                }),
            ),
            msg("4", "alice", 40, MessageBody::Notice("da nang".into())),
        ],
        has_older: false,
    });
    let hits = s.search(&a, "da nang");
    let uids: Vec<u64> = hits.iter().map(|h| h.uid).collect();
    assert_eq!(uids, vec![uid_of(&s, "a", "1"), uid_of(&s, "a", "3")]);
    assert_eq!(hits[0].ranges.len(), 1);
    assert!(s.search(&a, "").is_empty());
    assert!(s.search(&a, "hà nội").is_empty());
    assert!(s.search(&ConvId::new("zzz"), "da").is_empty());
}

#[test]
fn receipt_roster_splits_seen_and_received() {
    let mut s = state(vec![group("g", 4)]);
    let g = ConvId::new("g");
    s.open_conversation(&g);
    s.apply(ClientEvent::HistoryLoaded {
        conv: g.clone(),
        messages: vec![msg("1", "me", 10, MessageBody::Text("hi".into()))],
        has_older: false,
    });
    let m = s.messages(&g).unwrap().last().unwrap().clone();
    // Without the member list only the readers are known.
    s.apply(ClientEvent::SeenBy {
        conv: g.clone(),
        msg: MsgId::new("1"),
        users: vec![user("u2")],
    });
    let r = s.receipt_roster(&g, &m);
    assert_eq!(r.seen, vec![user("u2")]);
    assert!(!r.members_known);
    assert!(r.received.is_empty());
    s.apply(ClientEvent::GroupMembersLoaded {
        conv: g.clone(),
        members: GroupMembers {
            members: vec![me(), user("u1"), user("u2"), user("u3")],
            admins: vec![],
            owner: None,
        },
        profiles: vec![],
    });
    let r = s.receipt_roster(&g, &m);
    assert!(r.members_known);
    assert_eq!(r.seen, vec![user("u2")]);
    assert_eq!(r.received, vec![user("u1"), user("u3")]);
    assert_eq!(r.all().count(), 3);
}
