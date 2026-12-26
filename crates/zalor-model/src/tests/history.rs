//! History paging, reactions, pins, sessions and previews.

use super::*;
use crate::*;

#[test]
fn history_paging_prepends_and_dedupes() {
    let mut s = signed_in();
    s.open_conversation(&conv("a"));
    assert_eq!(s.request_older(&conv("a")), None, "first page in flight");

    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![
            incoming("m3", "alice", 30, "c"),
            incoming("m4", "me", 40, "d"),
        ],
        has_older: true,
    });
    assert_eq!(texts(&s, "a"), ["c", "d"]);
    assert!(s.messages(&conv("a")).unwrap().last().unwrap().outgoing);

    let cmd = s.request_older(&conv("a"));
    assert_eq!(
        cmd,
        Some(Command::LoadHistory {
            conv: conv("a"),
            before: Some(MsgId::new("m3")),
            limit: HISTORY_PAGE
        })
    );
    assert_eq!(s.request_older(&conv("a")), None, "one page at a time");

    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![
            incoming("m2", "alice", 20, "b"),
            incoming("m1", "alice", 10, "a"),
            incoming("m3", "alice", 30, "c"),
        ],
        has_older: false,
    });
    assert_eq!(texts(&s, "a"), ["a", "b", "c", "d"]);
    assert_eq!(s.request_older(&conv("a")), None, "no more history");
    assert_eq!(
        s.conversation(&conv("a")).unwrap().unread,
        0,
        "history is not unread"
    );
}

#[test]
fn window_keeps_only_the_newest_messages_and_has_older_stays_set() {
    let mut s = signed_in();
    let total = MAX_WINDOW_MESSAGES + 12;
    for i in 0..total {
        s.apply(ClientEvent::MessageReceived {
            conv: conv("b"),
            message: incoming(
                &format!("m{i}"),
                "bob",
                10_000 + i64::try_from(i).unwrap(),
                &format!("t{i}"),
            ),
        });
    }
    let window = s.messages(&conv("b")).unwrap();
    assert_eq!(window.len(), MAX_WINDOW_MESSAGES);
    assert!(
        window.has_older(),
        "the evicted rows are still on the server"
    );
    let loaded = texts(&s, "b");
    assert_eq!(
        loaded.first(),
        Some(&format!("t{}", total - MAX_WINDOW_MESSAGES)),
        "the oldest rows went first"
    );
    assert_eq!(loaded.last(), Some(&format!("t{}", total - 1)));
}

#[test]
fn recent_messages_still_dedupe_after_eviction() {
    let mut s = signed_in();
    let total = MAX_WINDOW_MESSAGES + 3;
    for i in 0..total {
        s.apply(ClientEvent::MessageReceived {
            conv: conv("b"),
            message: incoming(
                &format!("m{i}"),
                "bob",
                20_000 + i64::try_from(i).unwrap(),
                &format!("t{i}"),
            ),
        });
    }
    let before = texts(&s, "b");
    let newest = total - 1;
    // The realtime echo of the newest message arrives twice more.
    for _ in 0..2 {
        s.apply(ClientEvent::MessageReceived {
            conv: conv("b"),
            message: incoming(
                &format!("m{newest}"),
                "bob",
                20_000 + i64::try_from(newest).unwrap(),
                "again",
            ),
        });
    }
    assert_eq!(texts(&s, "b"), before, "no duplicate rows, no eviction");
    assert_eq!(s.messages(&conv("b")).unwrap().len(), MAX_WINDOW_MESSAGES);
}

#[test]
fn snapshot_after_eviction_has_the_newest_messages() {
    let mut s = signed_in();
    let total = MAX_WINDOW_MESSAGES + 20;
    for i in 0..total {
        s.apply(ClientEvent::MessageReceived {
            conv: conv("b"),
            message: incoming(
                &format!("m{i}"),
                "bob",
                30_000 + i64::try_from(i).unwrap(),
                &format!("t{i}"),
            ),
        });
    }
    let snapshot = s.snapshot(10).expect("signed in");
    let cached = snapshot
        .messages
        .iter()
        .find(|c| c.conv == conv("b"))
        .expect("a cached page for b");
    let got: Vec<String> = cached
        .messages
        .iter()
        .map(|m| match &m.body {
            MessageBody::Text(text) => text.clone(),
            other => other.preview_text(),
        })
        .collect();
    let want: Vec<String> = (total - 10..total).map(|i| format!("t{i}")).collect();
    assert_eq!(got, want);
}

#[test]
fn history_over_the_cap_also_evicts_the_oldest() {
    let mut s = signed_in();
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("b"),
        messages: (0..MAX_WINDOW_MESSAGES)
            .map(|i| {
                incoming(
                    &format!("m{i}"),
                    "bob",
                    40_000 + i64::try_from(i).unwrap(),
                    &format!("t{i}"),
                )
            })
            .collect(),
        has_older: true,
    });
    assert_eq!(s.messages(&conv("b")).unwrap().len(), MAX_WINDOW_MESSAGES);
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("b"),
        messages: (0..30_i64)
            .map(|i| incoming(&format!("h{i}"), "bob", 30_000 + i, &format!("h{i}")))
            .collect(),
        has_older: true,
    });
    let window = s.messages(&conv("b")).unwrap();
    assert_eq!(window.len(), MAX_WINDOW_MESSAGES);
    assert!(window.has_older(), "the server still has older pages");
    let loaded = texts(&s, "b");
    assert_eq!(
        loaded.first().map(String::as_str),
        Some("t0"),
        "the older page was the oldest, so it was dropped"
    );
    assert_eq!(loaded.last().map(String::as_str), Some("t499"));
}

#[test]
fn message_for_unknown_conversation_creates_placeholder() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("dung"),
        display_name: "Dũng".into(),
        avatar_url: None,
    }]));
    let follow = s.apply(ClientEvent::MessageReceived {
        conv: conv("new"),
        message: incoming("m1", "dung", 999, "chào"),
    });
    assert_eq!(follow, vec![Command::LoadConversations]);
    let c = s.conversation(&conv("new")).unwrap();
    assert_eq!(c.name, "Dũng");
    assert_eq!(c.unread, 1);
    assert_eq!(order(&s)[0], "new");
}

#[test]
fn reactions_count_every_tap_and_clear_per_user() {
    let mut s = signed_in();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "hi"),
    });
    let react = |user: &str, emoji: Option<&str>| ClientEvent::ReactionChanged {
        conv: conv("a"),
        msg: MsgId::new("m1"),
        user: UserId::new(user),
        emoji: emoji.map(str::to_owned),
        action: None,
    };
    let reactions = |s: &State| {
        s.messages(&conv("a"))
            .unwrap()
            .last()
            .unwrap()
            .reactions
            .clone()
    };

    s.apply(react("bob", Some("❤")));
    s.apply(react("bob", Some("❤")));
    s.apply(react("bob", Some("😆")));
    s.apply(react("alice", Some("😆")));
    s.apply(react("alice", Some("😆")));
    let r = reactions(&s);
    assert_eq!(r.total(), 5);
    assert_eq!(r.summary(), vec![("😆", 3), ("❤", 2)]);
    assert_eq!(
        r.users("😆").collect::<Vec<_>>(),
        vec![(&UserId::new("alice"), 2), (&UserId::new("bob"), 1)]
    );
    assert_eq!(r.of_user(&UserId::new("bob")), vec![("❤", 2), ("😆", 1)]);
    assert_eq!(r.last_of(&UserId::new("bob")), Some("😆"));
    assert_eq!(r.people()[0].1, 3);

    // Taking back removes all of that user's reactions, nobody else's.
    s.apply(react("bob", None));
    let r = reactions(&s);
    assert_eq!(r.summary(), vec![("😆", 2)]);
    assert!(r.of_user(&UserId::new("bob")).is_empty());
    s.apply(react("alice", None));
    assert!(reactions(&s).is_empty());
    // A reaction to an unknown message is ignored.
    s.apply(ClientEvent::ReactionChanged {
        conv: conv("a"),
        msg: MsgId::new("nope"),
        user: UserId::new("bob"),
        emoji: Some("❤".into()),
        action: None,
    });
}

#[test]
fn a_reaction_bursts_once_and_never_for_echoes_repeats_or_removals() {
    let mut s = signed_in();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "hi"),
    });
    let uid = s.messages(&conv("a")).unwrap().last().unwrap().uid;

    let seen = |s: &State| {
        s.reaction_bursts_since(0)
            .map(|b| (b.uid, b.icon.clone(), b.source))
            .collect::<Vec<_>>()
    };
    assert_eq!(s.reaction_burst_count(), 0);
    let event = |user: UserId, emoji: Option<&str>, action: &str| ClientEvent::ReactionChanged {
        conv: conv("a"),
        msg: MsgId::new("m1"),
        user,
        emoji: emoji.map(str::to_owned),
        action: Some(action.to_owned()),
    };
    s.react(&conv("a"), uid, Some("👍"));
    assert_eq!(seen(&s), vec![(uid, "👍".to_owned(), BurstSource::Local)]);
    // The echo, somebody else (once, though delivered twice), and another device of one's own.
    s.apply(event(me(), Some("👍"), "a1"));
    s.apply(event(UserId::new("u2"), Some("❤"), "a2"));
    s.apply(event(UserId::new("u2"), Some("❤"), "a2"));
    s.apply(event(me(), Some("😮"), "a3"));
    // Taking back, here and there, animates nothing.
    s.react(&conv("a"), uid, None);
    s.apply(event(UserId::new("u2"), None, "a4"));
    assert_eq!(
        seen(&s)[1..],
        [
            (uid, "❤".to_owned(), BurstSource::Other),
            (uid, "😮".to_owned(), BurstSource::OwnElsewhere),
        ]
    );
    assert_eq!(s.reaction_bursts_since(2).count(), 1);
    assert_eq!(s.reaction_bursts_since(3).count(), 0);
}

#[test]
fn own_reactions_are_optimistic_and_settled_by_the_echo() {
    let mut s = signed_in();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "hi"),
    });
    let uid = s.messages(&conv("a")).unwrap().last().unwrap().uid;
    let mine = |s: &State| {
        s.messages(&conv("a"))
            .unwrap()
            .last()
            .unwrap()
            .reactions
            .of_user(&me())
            .into_iter()
            .map(|(i, n)| (i.to_owned(), n))
            .collect::<Vec<_>>()
    };
    let command = |emoji: Option<&str>| Command::React {
        conv: conv("a"),
        msg: MsgId::new("m1"),
        emoji: emoji.map(str::to_owned),
    };
    // Nothing to take back yet.
    assert_eq!(s.react(&conv("a"), uid, None), None);
    assert_eq!(
        s.react(&conv("a"), uid, Some("👍")),
        Some(command(Some("👍")))
    );
    assert_eq!(mine(&s), vec![("👍".to_owned(), 1)]);
    // The echo settles the pending reaction instead of counting it twice.
    let echo = |emoji: Option<&str>| ClientEvent::ReactionChanged {
        conv: conv("a"),
        msg: MsgId::new("m1"),
        user: me(),
        emoji: emoji.map(str::to_owned),
        action: None,
    };
    s.apply(echo(Some("👍")));
    assert_eq!(mine(&s), vec![("👍".to_owned(), 1)]);
    // The same icon again counts once more; an echo from another device of ours counts too.
    s.react(&conv("a"), uid, Some("👍"));
    s.apply(echo(Some("👍")));
    s.apply(echo(Some("❤")));
    assert_eq!(mine(&s), vec![("👍".to_owned(), 2), ("❤".to_owned(), 1)]);
    // Unknown message, unknown conversation, an unsent message.
    assert_eq!(s.react(&conv("a"), uid + 100, Some("👍")), None);
    assert_eq!(s.react(&conv("zz"), uid, Some("👍")), None);
    send(&mut s, "a", "pending", 1_000);
    let pending = s.messages(&conv("a")).unwrap().last().unwrap().uid;
    assert_eq!(s.react(&conv("a"), pending, Some("👍")), None);
}

#[test]
fn failed_reactions_roll_back_and_show_the_error() {
    let mut s = signed_in();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "hi"),
    });
    let uid = s.messages(&conv("a")).unwrap().last().unwrap().uid;
    let total = |s: &State| {
        s.messages(&conv("a"))
            .unwrap()
            .last()
            .unwrap()
            .reactions
            .of_user(&me())
            .iter()
            .map(|(_, n)| n)
            .sum::<u32>()
    };
    s.react(&conv("a"), uid, Some("😮"));
    s.react(&conv("a"), uid, Some("😮"));
    assert_eq!(total(&s), 2);
    s.apply(ClientEvent::ReactionFailed {
        conv: conv("a"),
        msg: MsgId::new("m1"),
        emoji: Some("😮".into()),
        reason: "error 112".into(),
    });
    assert_eq!(total(&s), 1);
    assert!(s.last_error().unwrap().contains("error 112"));

    // A failed removal puts the reactions back.
    assert!(s.react(&conv("a"), uid, None).is_some());
    assert_eq!(total(&s), 0);
    s.apply(ClientEvent::ReactionFailed {
        conv: conv("a"),
        msg: MsgId::new("m1"),
        emoji: None,
        reason: "offline".into(),
    });
    assert_eq!(total(&s), 1);
}

#[test]
fn pins_load_once_and_follow_changes() {
    let mut s = signed_in();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "hi"),
    });
    let uid = s.messages(&conv("a")).unwrap().last().unwrap().uid;
    let pin = |id: &str| PinnedMessage {
        msg: MsgId::new(id),
        sender: UserId::new("alice"),
        sender_name: "Alice".into(),
        preview: "hi".into(),
        ts: Timestamp(300),
        pinned_at: Timestamp(400),
        pinned_by: Some(UserId::new("alice")),
        picture: None,
    };
    assert!(
        s.open_conversation(&conv("a"))
            .contains(&Command::LoadPins { conv: conv("a") })
    );
    s.close_conversation();
    assert!(
        !s.open_conversation(&conv("a"))
            .contains(&Command::LoadPins { conv: conv("a") })
    );
    s.apply(ClientEvent::PinsLoaded {
        conv: conv("a"),
        pins: vec![pin("old")],
    });
    assert!(s.pins(&conv("a")).unwrap().is_loaded());

    // Pinning waits for the client; asking twice sends one command.
    assert_eq!(
        s.set_pinned(&conv("a"), uid, true),
        Some(Command::Pin {
            conv: conv("a"),
            msg: MsgId::new("m1")
        })
    );
    assert_eq!(s.set_pinned(&conv("a"), uid, true), None);
    assert!(s.pins(&conv("a")).unwrap().is_busy(&MsgId::new("m1")));
    s.apply(ClientEvent::PinAdded {
        conv: conv("a"),
        pin: pin("m1"),
    });
    let ids = |s: &State| {
        s.pins(&conv("a"))
            .unwrap()
            .items()
            .iter()
            .map(|p| p.msg.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&s), vec!["m1", "old"]);
    assert!(s.is_pinned(&conv("a"), &MsgId::new("m1")));
    // Already pinned: nothing to do. Unpin, then a failure keeps the board and shows why.
    assert_eq!(s.set_pinned(&conv("a"), uid, true), None);
    assert!(s.set_pinned(&conv("a"), uid, false).is_some());
    s.apply(ClientEvent::PinFailed {
        conv: conv("a"),
        msg: MsgId::new("m1"),
        reason: "Could not unpin: error 316".into(),
    });
    assert_eq!(ids(&s), vec!["m1", "old"]);
    assert!(!s.pins(&conv("a")).unwrap().is_busy(&MsgId::new("m1")));
    assert!(s.last_error().unwrap().contains("316"));
    s.apply(ClientEvent::PinRemoved {
        conv: conv("a"),
        msg: MsgId::new("old"),
    });
    assert_eq!(ids(&s), vec!["m1"]);
    // A pin pushed again moves to the top without a duplicate.
    s.apply(ClientEvent::PinAdded {
        conv: conv("a"),
        pin: pin("x"),
    });
    s.apply(ClientEvent::PinAdded {
        conv: conv("a"),
        pin: pin("m1"),
    });
    assert_eq!(ids(&s), vec!["m1", "x"]);
}

#[test]
fn revisions_bump_on_change() {
    let mut s = signed_in();
    let rev0 = s.conversation(&conv("a")).unwrap().rev;
    let local = send(&mut s, "a", "x", 1_000);
    let rev1 = s.conversation(&conv("a")).unwrap().rev;
    assert!(rev1 > rev0);
    let w_rev = s.messages(&conv("a")).unwrap().rev();
    let m_rev = s.messages(&conv("a")).unwrap().last().unwrap().rev;
    s.apply(ClientEvent::SendAcked {
        conv: conv("a"),
        local_id: local,
        server_id: MsgId::new("s"),
        ts: Timestamp(1_000),
    });
    let w = s.messages(&conv("a")).unwrap();
    assert!(w.rev() > w_rev);
    assert!(w.last().unwrap().rev > m_rev);
}

#[test]
fn logout_clears_account_data() {
    let mut s = signed_in();
    s.open_conversation(&conv("a"));
    s.apply(ClientEvent::LoggedOut {
        reason: Some("kicked by another session".into()),
    });
    assert_eq!(s.session(), &Session::SignedOut);
    assert_eq!(s.conversations().len(), 0);
    assert!(s.active().is_none());
    assert_eq!(
        s.last_error().and_then(|t| t.lines().next()),
        Some("kicked by another session")
    );
}

#[test]
fn an_expired_session_keeps_the_chats_and_offers_a_new_login() {
    let mut s = signed_in();
    s.apply(ClientEvent::Connection(ConnectionState::Online));
    assert_eq!(s.log_in_again(), None, "nothing expired yet");
    s.apply(ClientEvent::SessionExpired);
    assert!(s.session_expired());
    assert_eq!(s.connection(), ConnectionState::Offline);
    // Not the takeover banner, and the account stays signed in with its chats.
    assert_eq!(s.terminated(), None);
    assert!(s.account().is_some());
    assert_eq!(s.conversations().len(), 2);

    assert_eq!(s.log_in_again(), Some(Command::LogInAgain));
    assert!(!s.session_expired());
    assert!(matches!(s.session(), Session::QrLogin(_)));
    // The chats stay while the QR login runs, and so does the cache.
    assert_eq!(s.conversations().len(), 2);
    assert_eq!(s.snapshot(10).map(|n| n.account.user_id), Some(me()));
    assert_eq!(s.log_in_again(), None, "only once");

    // The same account signs in again: nothing was dropped.
    s.apply(ClientEvent::LoggedIn(account()));
    assert_eq!(s.conversations().len(), 2);
    assert!(matches!(s.session(), Session::SignedIn(_)));
}

#[test]
fn another_account_after_an_expiry_clears_the_chats() {
    let mut s = signed_in();
    s.apply(ClientEvent::SessionExpired);
    s.log_in_again();
    let mut other = account();
    other.user_id = UserId::new("someone-else");
    s.apply(ClientEvent::LoggedIn(other));
    assert_eq!(s.conversations().len(), 0);
    assert_eq!(
        s.account().map(|a| a.user_id.clone()),
        Some(UserId::new("someone-else"))
    );
    // The old account is not remembered for the next expiry.
    s.apply(ClientEvent::SessionExpired);
    s.log_in_again();
    s.apply(ClientEvent::LoggedIn(account()));
    assert_eq!(s.conversations().len(), 0);
}

#[test]
fn an_expired_session_with_no_account_still_asks_for_a_login() {
    let mut s = State::new();
    s.apply(ClientEvent::SessionExpired);
    assert!(s.session_expired());
    assert_eq!(s.log_in_again(), Some(Command::LogInAgain));
    assert!(matches!(s.session(), Session::QrLogin(_)));
    assert!(s.snapshot(10).is_none());
}

#[test]
fn logging_out_after_an_expiry_forgets_the_account() {
    let mut s = signed_in();
    s.apply(ClientEvent::SessionExpired);
    s.log_in_again();
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(s.snapshot(10).is_none());
    assert!(!s.session_expired());
}

#[test]
fn a_server_reason_is_never_read_as_a_kept_line() {
    let mut s = signed_in();
    s.apply(ClientEvent::Error {
        message: "no\n\u{1e}info.saved_to\u{1d}path\u{1d}/x".into(),
    });
    assert_eq!(s.last_error().and_then(crate::system_line::decode), None);
}

#[test]
fn display_names() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("alice"),
        display_name: "Ngọc Ánh".into(),
        avatar_url: None,
    }]));
    assert_eq!(s.display_name(&me()), "Tôi");
    assert_eq!(s.display_name(&UserId::new("alice")), "Ngọc Ánh");
    assert_eq!(s.display_name(&UserId::new("ghost")), "ghost");
}

#[test]
fn preview_text_per_body() {
    assert_eq!(MessageBody::Text("a\nb".into()).preview_text(), "a");
    let file = MessageBody::Attachment(Attachment {
        kind: AttachmentKind::File,
        name: "báo cáo.pdf".into(),
        size: 1,
        url: None,
        ..Attachment::default()
    });
    assert_eq!(file.preview_text(), "[File] báo cáo.pdf");
    let sticker = MessageBody::Sticker(Sticker {
        id: 1,
        category: 2,
        url: None,
    });
    assert_eq!(sticker.preview_text(), "[Sticker]");
    let video = MessageBody::Attachment(Attachment {
        kind: AttachmentKind::Video {
            width: 1,
            height: 1,
        },
        thumb_url: Some("t".into()),
        url: Some("v".into()),
        ..Attachment::default()
    });
    assert_eq!(video.preview_text(), "[Video]");
    let MessageBody::Attachment(a) = &video else {
        unreachable!()
    };
    assert_eq!((a.preview_url(), a.viewer_url()), (Some("t"), Some("v")));
    let link = MessageBody::Link(LinkPreview {
        url: "https://x.test".into(),
        ..LinkPreview::default()
    });
    assert_eq!(link.preview_text(), "[Link] https://x.test");
    assert_eq!(MessageBody::Recalled.preview_text(), RECALLED_TEXT);
    let notice = MessageBody::Notice("An joined".into());
    assert!(notice.is_notice() && notice.text().is_none());
    assert_eq!(
        MessageBody::Unsupported {
            msg_type: "chat.x".into()
        }
        .preview_text(),
        "Unsupported message (type chat.x)"
    );
    let rich = MessageBody::RichText(RichText {
        text: "a\nb".into(),
        ..RichText::default()
    });
    assert_eq!(
        (rich.preview_text().as_str(), rich.text()),
        ("a", Some("a\nb"))
    );
}

/// The open conversation keeps what was paged back to, past the cap, until it is left.
#[test]
fn paging_back_past_the_cap_keeps_the_older_page() {
    let mut s = signed_in();
    let _ = s.open_conversation(&conv("b"));
    let page = |prefix: &str, from: i64, n: i64| ClientEvent::LocalHistoryLoaded {
        conv: conv("b"),
        messages: (0..n)
            .map(|i| incoming(&format!("{prefix}{i}"), "bob", from + i, "x"))
            .collect(),
        has_older: true,
    };
    let cap = i64::try_from(MAX_WINDOW_MESSAGES).unwrap();
    s.apply(page("m", 40_000, cap));
    for step in 1..=3 {
        s.apply(page(&format!("h{step}-"), 40_000 - step * 100, 50));
    }
    assert_eq!(
        s.messages(&conv("b")).unwrap().len(),
        MAX_WINDOW_MESSAGES + 150
    );
    let _ = s.open_conversation(&conv("a"));
    assert_eq!(
        s.messages(&conv("b")).unwrap().len(),
        MAX_WINDOW_MESSAGES,
        "back to the usual size"
    );
    assert!(s.messages(&conv("b")).unwrap().has_older());
}

#[test]
fn the_history_log_has_what_arrives_and_every_later_change() {
    let mut s = signed_in();
    let quiet = incoming("q1", "bob", 1_000, "not logged");
    s.apply(ClientEvent::MessageReceived {
        conv: conv("b"),
        message: quiet,
    });
    assert!(s.take_history_ops().is_empty(), "nobody writes a history");
    s.keep_history();
    assert_eq!(s.history_seed().len(), 1);
    let m = incoming("n1", "bob", 2_000, "hi");
    let arrived = ClientEvent::MessageReceived {
        conv: conv("b"),
        message: m.clone(),
    };
    s.apply(arrived.clone());
    s.apply(arrived);
    s.apply(ClientEvent::LocalHistoryLoaded {
        conv: conv("b"),
        messages: vec![incoming("old", "bob", 500, "from disk")],
        has_older: false,
    });
    s.apply(ClientEvent::MessageRecalled {
        conv: conv("b"),
        msg: MsgId::new("not-loaded"),
    });
    s.apply(ClientEvent::MessageDeleted {
        conv: conv("b"),
        msg: MsgId::new("n1"),
    });
    let ops = s.take_history_ops();
    assert!(
        matches!(
            ops.as_slice(),
            [
                HistoryOp::Put { message, .. },
                HistoryOp::Recall { .. },
                HistoryOp::Delete { .. },
            ] if message.server_id == m.server_id
        ),
        "{ops:?}"
    );
}

#[test]
fn a_search_answer_counts_only_for_the_search_asked() {
    let mut s = signed_in();
    let filter = crate::search_filter::Filter::default();
    let c = conv("a");
    s.request_history_search(&c, "new", &filter);
    let before = s.history_answers();
    let answer = |query: &str| ClientEvent::HistorySearched {
        conv: conv("a"),
        query: query.into(),
        filter: crate::search_filter::Filter::default(),
        hits: vec![(MsgId::new("1"), Timestamp(10))],
    };
    s.apply(answer("old"));
    assert!(s.history_hits(&c, "new", &filter).is_empty());
    assert_eq!(s.history_answers(), before);
    s.apply(answer("new"));
    assert_eq!(s.history_hits(&c, "new", &filter).len(), 1);
    assert!(s.history_answers() > before);
}

#[test]
fn a_jump_into_the_history_waits_and_then_says_what_was_found() {
    let mut s = signed_in();
    let c = conv("a");
    let target = HistoryTarget::Message(MsgId::new("1"));
    assert!(
        s.request_history_at(&c, target.clone()).is_none(),
        "no window"
    );
    s.apply(ClientEvent::MessageReceived {
        conv: c.clone(),
        message: incoming("5", "alice", 500, "hi"),
    });
    assert!(s.request_history_at(&c, target.clone()).is_some());
    assert!(
        s.request_history_at(&c, target.clone()).is_none(),
        "in flight"
    );
    assert_eq!(s.history_located(&c, &target), None);
    s.apply(ClientEvent::HistoryLocated {
        conv: c.clone(),
        target: target.clone(),
        found: None,
    });
    assert_eq!(s.history_located(&c, &target), Some(None));
    assert!(
        s.request_history_at(&c, target).is_some(),
        "not left waiting"
    );
    let loaded = HistoryTarget::Message(MsgId::new("5"));
    assert!(s.request_history_at(&c, loaded).is_none());
}

#[test]
fn a_group_has_a_gap_where_a_verified_stretch_starts_after_an_older_message() {
    let mut s = signed_in();
    let c = ConvId::new("g:1");
    let at = |n: &str, ts| incoming(n, "alice", ts, "x");
    for (n, ts) in [("10", 10), ("11", 11), ("90", 90), ("91", 91)] {
        s.apply(ClientEvent::MessageReceived {
            conv: c.clone(),
            message: at(n, ts),
        });
    }
    assert!(s.history_gaps(&c).is_empty(), "nothing is known");
    // The newest page from the server began at 90.
    s.apply(ClientEvent::CloudPageLoaded {
        conv: c.clone(),
        before: None,
        ids: vec![MsgId::new("90"), MsgId::new("91")],
        has_more: true,
        at: Timestamp(1_000),
    });
    let gaps = s.history_gaps(&c);
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].1, MsgId::new("90"));
    assert!(matches!(
        s.request_gap(&c, &gaps[0].1),
        Some(Command::LoadHistory { before: Some(id), .. }) if id.as_str() == "90"
    ));
    assert!(s.request_gap(&c, &gaps[0].1).is_none(), "in flight");
    // The page before 90 reaches back to 11: whether 10 is next to it is still unknown.
    s.apply(ClientEvent::CloudPageLoaded {
        conv: c.clone(),
        before: Some(MsgId::new("90")),
        ids: vec![MsgId::new("11"), MsgId::new("40")],
        has_more: true,
        at: Timestamp(2_000),
    });
    let ids = |s: &State| -> Vec<MsgId> { s.history_gaps(&c).into_iter().map(|g| g.1).collect() };
    assert_eq!(ids(&s), [MsgId::new("11")]);
    // The page before 11 holds 10: one stretch.
    s.apply(ClientEvent::CloudPageLoaded {
        conv: c.clone(),
        before: Some(MsgId::new("11")),
        ids: vec![MsgId::new("5"), MsgId::new("10")],
        has_more: true,
        at: Timestamp(3_000),
    });
    assert!(s.history_gaps(&c).is_empty());
}

#[test]
fn a_hole_the_server_has_nothing_for_is_asked_once_and_keeps_older_paging() {
    let mut s = signed_in();
    let group = conv("b");
    s.open_conversation(&group);
    s.apply(ClientEvent::HistoryLoaded {
        conv: group.clone(),
        messages: vec![incoming("200", "bob", 20, "b")],
        has_older: true,
    });
    let msg = MsgId::new("200");
    assert!(s.request_gap(&group, &msg).is_some());
    s.apply(ClientEvent::HistoryEmptyBefore {
        conv: group.clone(),
        before: msg.clone(),
    });
    s.apply(ClientEvent::HistoryLoaded {
        conv: group.clone(),
        messages: Vec::new(),
        has_older: false,
    });
    assert!(s.gap_closed(&group, &msg));
    assert_eq!(s.request_gap(&group, &msg), None, "not asked again");
    assert!(
        s.messages(&group).unwrap().has_older(),
        "a hole says nothing about the top"
    );
    // An empty page at the top is not a hole.
    assert!(s.request_older(&group).is_some());
    s.apply(ClientEvent::HistoryEmptyBefore {
        conv: group.clone(),
        before: msg.clone(),
    });
    s.apply(ClientEvent::HistoryLoaded {
        conv: group.clone(),
        messages: Vec::new(),
        has_older: false,
    });
    assert!(!s.messages(&group).unwrap().has_older());
}
