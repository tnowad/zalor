//! The stored snapshot, the cloud segment log and what a restore keeps.

use super::*;
use crate::*;

#[test]
fn snapshot_restores_the_chat_list_and_messages_without_a_network_round() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("alice"),
        display_name: "Alice".into(),
        avatar_url: Some("https://cdn.test/a.jpg".into()),
    }]));
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: (0..80)
            .map(|i| incoming(&format!("m{i}"), "alice", 1000 + i, &format!("t{i}")))
            .collect(),
        has_older: true,
    });
    let snapshot = s.snapshot(50).expect("signed in");
    let json = serde_json::to_string(&snapshot).unwrap();
    let snapshot: Snapshot = serde_json::from_str(&json).unwrap();

    // A fresh start: no events, no commands.
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(snapshot)));
    assert_eq!(fresh.account().map(|a| a.user_id.clone()), Some(me()));
    assert_eq!(order(&fresh), order(&s));
    assert_eq!(fresh.display_name(&UserId::new("alice")), "Alice");
    assert_eq!(texts(&fresh, "a").len(), 50, "the latest page only");
    assert_eq!(texts(&fresh, "a").last().map(String::as_str), Some("t79"));
    assert!(fresh.messages(&conv("b")).is_none());

    // Opening still asks for the fresh page; it merges without duplicates.
    let commands = fresh.open_conversation(&conv("a"));
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::LoadHistory { before: None, .. }))
    );
    fresh.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: (30..90)
            .map(|i| incoming(&format!("m{i}"), "alice", 1000 + i, &format!("t{i}")))
            .collect(),
        has_older: true,
    });
    let after = texts(&fresh, "a");
    assert_eq!(after.len(), 60);
    assert_eq!(after.last().map(String::as_str), Some("t89"));
    let mut sorted = after.clone();
    sorted.sort_by_key(|t| t[1..].parse::<u32>().unwrap());
    assert_eq!(after, sorted, "no reordering");
}

/// A cloud page of `conv` (numeric server ids `base..base + 5`) reaches the state, history and
/// segment log alike.
fn cloud_page(s: &mut State, name: &str, base: i64) {
    let ids: Vec<String> = (0..5).map(|i| (base + i).to_string()).collect();
    s.apply(ClientEvent::CloudPageLoaded {
        conv: conv(name),
        before: None,
        ids: ids.iter().map(MsgId::new).collect(),
        has_more: true,
        at: Timestamp(5_000),
    });
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv(name),
        messages: ids
            .iter()
            .enumerate()
            .map(|(i, id)| incoming(id, "alice", 1000 + i64::try_from(i).unwrap(), "t"))
            .collect(),
        has_older: true,
    });
}

/// A restored conversation whose newest cached message is the one the server's chat list ends
/// with, and whose cached messages the cloud segment log proves contiguous, needs no history
/// request on open (the PC client's `isVerifiedSegment`); one the list is ahead of, one with no
/// segment, or one a live message touched first, still does.
#[test]
fn a_verified_cached_page_is_not_fetched_on_open() {
    let mut s = signed_in();
    cloud_page(&mut s, "a", 100);
    cloud_page(&mut s, "b", 200);
    // `c` was loaded without the cloud (no segment recorded).
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("c"),
        messages: (0..5)
            .map(|i| incoming(&format!("{}", 300 + i), "alice", 1000 + i, "t"))
            .collect(),
        has_older: true,
    });
    let snapshot = s.snapshot(50).expect("signed in");
    let list_with = |name: &str, ts: i64| {
        let mut c = direct(name, "alice", ts);
        c.last_message = Some(Preview {
            sender: UserId::new("alice"),
            text: "t".into(),
            ts: Timestamp(ts),
        });
        c
    };
    let asks = |commands: &[Command]| {
        commands
            .iter()
            .any(|c| matches!(c, Command::LoadHistory { before: None, .. }))
    };

    // Before the server's list is in, nothing is known: open fetches.
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(snapshot.clone())));
    assert!(asks(&fresh.open_conversation(&conv("a"))));

    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(snapshot)));
    // `a` ends at the cached message; `b` has a newer one.
    fresh.apply(ClientEvent::ConversationsLoaded(vec![
        list_with("a", 1004),
        list_with("b", 1010),
        list_with("c", 1004),
    ]));
    let commands = fresh.open_conversation(&conv("a"));
    assert!(!asks(&commands), "{commands:?}");
    assert_eq!(texts(&fresh, "a").len(), 5, "the cached page is shown");
    assert!(
        fresh.messages(&conv("a")).unwrap().has_older(),
        "paging back works"
    );
    assert!(asks(&fresh.open_conversation(&conv("b"))));
    assert!(
        asks(&fresh.open_conversation(&conv("c"))),
        "the tip matches but nothing proves the page contiguous"
    );
}

/// The segment log survives the cache file, `hasMore` and the 5-minute rule decide scroll-top.
#[test]
fn the_segment_log_gates_scrolling_back() {
    let mut s = signed_in();
    cloud_page(&mut s, "a", 100);
    let mut s = {
        let json = serde_json::to_string(&s.snapshot(50).unwrap()).unwrap();
        let mut fresh = State::new();
        fresh.apply(ClientEvent::Restored(Box::new(
            serde_json::from_str::<Snapshot>(&json).unwrap(),
        )));
        fresh
    };
    let asks = |c: Option<Command>| {
        matches!(
            c,
            Some(Command::LoadHistory {
                before: Some(_),
                ..
            })
        )
    };
    // Five minutes later the cursor (100) is inside the verified range: the page is still
    // fetched (no local store), but a cursor newer than the newest cloud id is held back for
    // five minutes after the newest page was learned.
    assert!(asks(
        s.request_older_at(&conv("a"), Timestamp(5_000 + 600_000))
    ));
    s.windows.get_mut(&conv("a")).unwrap().loading_older = false;

    // The server says there is nothing older: scroll-top makes no call and stops offering it.
    s.apply(ClientEvent::CloudPageLoaded {
        conv: conv("a"),
        before: Some(MsgId::new("100")),
        ids: vec![MsgId::new("99"), MsgId::new("90")],
        has_more: false,
        at: Timestamp(6_000),
    });
    s.windows.get_mut(&conv("a")).unwrap().has_older = true;
    // The oldest loaded message is 100; it is above `first_cloud_id` (90): ask.
    assert!(asks(s.request_older_at(&conv("a"), Timestamp(900_000))));
    s.windows.get_mut(&conv("a")).unwrap().loading_older = false;
    // `reset_cloud_old` re-opens it, `hasMore` 0 is gone.
    s.apply(ClientEvent::CloudSegmentsReset(vec![conv("a")]));
    assert!(asks(s.request_older_at(&conv("a"), Timestamp(900_000))));
}

#[test]
fn nothing_older_on_the_server_ends_scroll_top_without_a_call() {
    let mut s = signed_in();
    s.apply(ClientEvent::CloudPageLoaded {
        conv: conv("a"),
        before: None,
        ids: vec![MsgId::new("100"), MsgId::new("101")],
        has_more: false,
        at: Timestamp(1),
    });
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![
            incoming("100", "alice", 1, "t"),
            incoming("101", "alice", 2, "t"),
        ],
        // A stale flag (restored cache): the window still offers older pages.
        has_older: true,
    });
    assert!(s.messages(&conv("a")).unwrap().has_older());
    assert_eq!(s.request_older_at(&conv("a"), Timestamp(10_000_000)), None);
    assert!(!s.messages(&conv("a")).unwrap().has_older());
    // `reset_cloud_old` after a fresh offer.
    s.windows.get_mut(&conv("a")).unwrap().has_older = true;
    s.apply(ClientEvent::CloudSegmentsReset(vec![conv("a")]));
    assert!(
        s.request_older_at(&conv("a"), Timestamp(10_000_000))
            .is_some()
    );
}

#[test]
fn a_cursor_learned_from_polling_is_held_back_for_five_minutes() {
    let mut s = signed_in();
    s.apply(ClientEvent::CloudPageLoaded {
        conv: conv("a"),
        before: None,
        ids: vec![MsgId::new("100"), MsgId::new("90")],
        has_more: true,
        at: Timestamp(1_000),
    });
    // Live messages 150+ arrive but the window never held 100 (tail not adjacent): the oldest
    // loaded id is newer than the newest cloud id.
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![incoming("150", "alice", 5, "t")],
        has_older: true,
    });
    assert_eq!(
        s.request_older_at(&conv("a"), Timestamp(1_000 + 299_999)),
        None
    );
    assert!(s.messages(&conv("a")).unwrap().has_older(), "still offered");
    assert!(
        s.request_older_at(&conv("a"), Timestamp(1_000 + 300_000))
            .is_some()
    );
}

/// A live message that arrives before the list cannot prove the cached page has no gap.
#[test]
fn a_live_message_before_the_list_keeps_the_fetch() {
    let mut s = signed_in();
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![incoming("a1", "alice", 1000, "t")],
        has_older: true,
    });
    let snapshot = s.snapshot(50).expect("signed in");
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(snapshot)));
    fresh.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("a9", "alice", 1900, "live"),
    });
    let mut c = direct("a", "alice", 1900);
    c.last_message = Some(Preview {
        sender: UserId::new("alice"),
        text: "live".into(),
        ts: Timestamp(1900),
    });
    fresh.apply(ClientEvent::ConversationsLoaded(vec![c]));
    assert!(
        fresh
            .open_conversation(&conv("a"))
            .iter()
            .any(|c| matches!(c, Command::LoadHistory { before: None, .. }))
    );
}

#[test]
fn snapshot_of_another_account_is_ignored() {
    let s = signed_in();
    let snapshot = s.snapshot(50).unwrap();
    let mut other = State::new();
    other.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("someone"),
        ..account()
    }));
    other.apply(ClientEvent::Restored(Box::new(snapshot)));
    assert_eq!(other.conversations().len(), 0);
}

/// Template bodies and special chats survive the cache; presence (typing, last online) is
/// ephemeral: it is neither stored nor counted as a change worth saving.
#[test]
fn snapshot_keeps_templates_and_special_chats_but_not_presence() {
    let mut s = signed_in();
    let mut oa = direct("oa", "oa1", 300);
    oa.special = SpecialChat::Official { verified: true };
    s.apply(ClientEvent::ConversationsLoaded(vec![oa]));
    let template = Template {
        kind: TemplateKind::OaList,
        header: Some(TemplateItem {
            title: "Hello".into(),
            ..TemplateItem::default()
        }),
        buttons: vec![TemplateButton {
            action: None,
            label: "Open".into(),
            url: Some("https://oa.test".into()),
        }],
        preview: "Hello".into(),
        ..Template::default()
    };
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("oa"),
        messages: vec![IncomingMessage {
            body: MessageBody::Template(Box::new(template.clone())),
            ..incoming("t1", "oa1", 1000, "")
        }],
        has_older: false,
    });

    let before = s.changes();
    s.apply(ClientEvent::Typing {
        conv: conv("a"),
        user: UserId::new("alice"),
        activity: Activity::Typing,
        client_id: None,
        at: Timestamp(5000),
        on_pc: false,
    });
    s.apply(ClientEvent::LastOnline {
        users: vec![(UserId::new("bob"), Timestamp(4000))],
    });
    assert_eq!(
        s.changes(),
        before,
        "presence is not saved, so nothing to write"
    );

    let json = serde_json::to_string(&s.snapshot(50).unwrap()).unwrap();
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(
        serde_json::from_str(&json).unwrap(),
    )));
    assert_eq!(
        fresh.conversation(&conv("oa")).map(|c| c.special),
        Some(SpecialChat::Official { verified: true })
    );
    let restored = fresh.messages(&conv("oa")).unwrap();
    assert_eq!(
        restored.last().map(|m| m.body.clone()),
        Some(MessageBody::Template(Box::new(template)))
    );
    assert!(fresh.typers(&conv("a"), Timestamp(5001)).is_empty());
    assert_eq!(fresh.last_active(&UserId::new("bob")), None);

    // A cache written before special chats existed still loads.
    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
    for c in value["conversations"].as_array_mut().unwrap() {
        c.as_object_mut().unwrap().remove("special");
    }
    let old: Snapshot = serde_json::from_value(value).unwrap();
    assert!(
        old.conversations
            .iter()
            .all(|c| c.special == SpecialChat::None)
    );
}

/// A finished call is one line, whichever of the client's own line and the server's call log
/// comes first.
#[test]
fn a_call_and_its_server_log_are_one_line() {
    let ended = |s: &mut State| {
        s.apply(ClientEvent::CallEnded {
            call_id: Some(7),
            conv: conv("a"),
            peer: UserId::new("alice"),
            outgoing: true,
            video: false,
            outcome: CallOutcome::Completed,
            duration_s: 65,
            ts: Timestamp(70_000),
        });
    };
    let log = |ts: i64| {
        let mut m = incoming("900", "me", ts, "");
        m.body = MessageBody::Call(crate::CallRecord {
            outgoing: true,
            video: false,
            outcome: CallOutcome::Completed,
            duration_s: 64,
        });
        ClientEvent::MessageReceived {
            conv: conv("a"),
            message: m,
        }
    };
    let mut s = signed_in();
    ended(&mut s);
    s.apply(log(71_500));
    assert_eq!(texts(&s, "a"), ["[Call] out voice 65 completed"]);
    let line = s.messages(&conv("a")).unwrap().last().unwrap();
    assert_eq!(line.server_id, Some(MsgId::new("900")));
    // The same log loaded again with the history is still one line.
    s.apply(log(71_500));
    assert_eq!(texts(&s, "a").len(), 1);

    let mut s = signed_in();
    s.apply(log(71_500));
    ended(&mut s);
    assert_eq!(texts(&s, "a"), ["[Call] out voice 64 completed"]);

    // A log an hour later is another call.
    let mut s = signed_in();
    ended(&mut s);
    s.apply(log(70_000 + 3_600_000));
    assert_eq!(texts(&s, "a").len(), 2);
}

/// A photo's or video's caption is drawn under it; file names and the placeholder video name
/// are not captions.
#[test]
fn only_photos_and_videos_have_captions() {
    let a = |kind, name: &str| Attachment {
        kind,
        name: name.into(),
        ..Attachment::default()
    };
    let image = AttachmentKind::Image {
        width: 1,
        height: 1,
    };
    let video = AttachmentKind::Video {
        width: 1,
        height: 1,
    };
    assert_eq!(a(image, " hello ").caption(), Some("hello"));
    assert_eq!(a(video, "clip").caption(), Some("clip"));
    assert_eq!(a(video, "video.mp4").caption(), None);
    assert_eq!(a(image, "").caption(), None);
    assert_eq!(a(AttachmentKind::File, "a.pdf").caption(), None);
}

#[test]
fn a_notice_update_rewrites_the_line_and_moves_its_rev() {
    let mut s = signed_in();
    let mut m = incoming("n1", "alice", 300, "");
    m.body = MessageBody::Notice("Ba was added to the group by Someone".into());
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: m,
    });
    let before = s.messages(&conv("a")).unwrap().last().unwrap().rev;
    s.apply(ClientEvent::NoticeUpdated {
        conv: conv("a"),
        msg: MsgId::new("n1"),
        text: "Ba was added to the group by Lan".into(),
    });
    let m = s.messages(&conv("a")).unwrap().last().unwrap();
    assert_eq!(
        m.body,
        MessageBody::Notice("Ba was added to the group by Lan".into())
    );
    assert!(m.rev > before, "the log lays the row out again");
    // Only system lines are rewritten.
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("t1", "alice", 301, "hi"),
    });
    s.apply(ClientEvent::NoticeUpdated {
        conv: conv("a"),
        msg: MsgId::new("t1"),
        text: "x".into(),
    });
    let m = s.messages(&conv("a")).unwrap().last().unwrap();
    assert_ne!(m.body, MessageBody::Notice("x".into()));
}
