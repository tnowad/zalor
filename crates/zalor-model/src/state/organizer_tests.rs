//! The Media Box fold, the collections and their clean-up, and the cache round trip.

use crate::*;

const A: &str = "a";

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let conv = |id: &str, ts: i64, official: bool| {
        let mut c = Conversation::new(
            ConvId::new(id),
            ConversationKind::Direct {
                peer: UserId::new(id),
            },
            id,
        );
        c.last_activity = Timestamp(ts);
        if official {
            c.special = SpecialChat::Official { verified: true };
            c.unread = 1;
        }
        c
    };
    s.apply(ClientEvent::ConversationsLoaded(vec![
        conv(A, 30, false),
        conv("oa1", 20, true),
        conv("oa2", 10, true),
    ]));
    let msg = |id: &str, ts: i64| IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new(A),
        ts: Timestamp(ts),
        body: MessageBody::Text(format!("text {id}")),
        reactions: Reactions::default(),
    };
    s.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new(A),
        messages: vec![msg("1", 1), msg("2", 2)],
        has_older: false,
    });
    s
}

fn names(list: &[ListEntry<'_>]) -> Vec<String> {
    list.iter()
        .map(|e| match e {
            ListEntry::Conversation(c) => c.name.clone(),
            ListEntry::Strangers { count, .. } => format!("strangers {count}"),
            ListEntry::MediaBox { count, unread, .. } => format!("media {count}/{unread}"),
        })
        .collect()
}

#[test]
fn official_accounts_fold_pin_and_unfold() {
    let mut s = state();
    assert_eq!(names(&s.chat_list(ChatTab::Focused)), [A, "media 2/2"]);
    assert_eq!(s.media_box(ChatTab::Focused).count(), 2);
    assert!(s.organize(|o| {
        o.media_box_pinned = true;
        true
    }));
    assert_eq!(names(&s.chat_list(ChatTab::Focused)), ["media 2/2", A]);
    assert_eq!(
        names(&s.chat_list_folding(ChatTab::Focused, false)),
        [A, "oa1", "oa2"]
    );
    s.organize(|o| {
        o.media_box_off = true;
        true
    });
    assert_eq!(names(&s.chat_list(ChatTab::Focused)), [A, "oa1", "oa2"]);
    assert_eq!(s.media_box(ChatTab::Focused).count(), 0);
}

fn uid(s: &State, server: &str) -> u64 {
    s.messages(&ConvId::new(A))
        .unwrap()
        .by_server_id(&MsgId::new(server))
        .unwrap()
        .uid
}

#[test]
fn collections_keep_copies_until_the_message_goes() {
    let mut s = state();
    let conv = ConvId::new(A);
    let mut id = 0;
    assert!(!s.organize(|o| o.collections.create(" \n ").is_some()));
    assert!(s.organize(|o| {
        id = o.collections.create("  Trips \n2026 ").unwrap();
        true
    }));
    assert_eq!(
        s.organizer().collections.get(id).unwrap().name,
        "Trips  2026"
    );
    let (one, two) = (uid(&s, "1"), uid(&s, "2"));
    assert!(s.collect_message(id, &conv, one, Timestamp(100)));
    assert!(!s.collect_message(id, &conv, one, Timestamp(101)), "once");
    assert!(s.collect_message(id, &conv, two, Timestamp(102)));
    let held = |s: &State| s.organizer().collections.get(id).unwrap().items.len();
    assert_eq!(held(&s), 2);
    s.apply(ClientEvent::MessageRecalled {
        conv: conv.clone(),
        msg: MsgId::new("1"),
    });
    assert_eq!(held(&s), 1);

    // Through the cache and back.
    let snapshot = s.snapshot(10).unwrap();
    let mut back = State::new();
    back.restore(snapshot);
    assert_eq!(held(&back), 1);

    assert!(s.organize(|o| o.collections.rename(id, "Work")));
    assert!(s.organize(|o| o.collections.delete(id)));
    assert!(s.organizer().collections.all().is_empty());
}

#[test]
fn sign_out_forgets_the_organizer() {
    let mut s = state();
    s.organize(|o| o.collections.create("x").is_some());
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(s.organizer().is_empty());
    assert!(!s.organize(|o| o.collections.create("y").is_some()));
}

#[test]
fn a_due_task_is_reminded_of_once() {
    let mut s = State::new();
    s.apply(crate::ClientEvent::LoggedIn(crate::Account {
        user_id: crate::UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let now = 1_800_000_000_000;
    let task = |id: &str, due: i64, creator: &str| crate::Task {
        id: id.into(),
        creator: crate::UserId::new(creator),
        assignees: Vec::new(),
        watchers: Vec::new(),
        content: "x".into(),
        description: String::new(),
        due: Some(due),
        date_type: 0,
        status: crate::TodoStatus::Waiting,
        updated: 0,
        conv: None,
        msg_id: None,
        schedule: None,
    };
    s.apply(crate::ClientEvent::Todo(crate::TodoEvent::Synced {
        deleted: Vec::new(),
        tasks: vec![
            task("soon", now + 60_000, "me"),
            task("later", now + 7_200_000, "me"),
            task("old", now - 2 * 86_400_000, "me"),
            task("theirs", now, "other"),
        ],
    }));
    let ids = |s: &mut State, at| {
        s.take_task_reminders(crate::Timestamp(at))
            .into_iter()
            .map(|t| t.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&mut s, now), ["soon"]);
    assert!(ids(&mut s, now).is_empty());
    assert_eq!(ids(&mut s, now + 3_600_000), ["later"]);
    s.organize(|o| {
        o.tasks_reminded.clear();
        o.task_reminders_off = true;
        true
    });
    assert!(ids(&mut s, now).is_empty());
}
