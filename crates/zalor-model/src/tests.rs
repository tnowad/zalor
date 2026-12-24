use crate::*;

fn me() -> UserId {
    UserId::new("me")
}

fn account() -> Account {
    Account {
        user_id: me(),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }
}

fn direct(id: &str, peer: &str, activity: i64) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new(id),
        ConversationKind::Direct {
            peer: UserId::new(peer),
        },
        peer,
    );
    c.last_activity = Timestamp(activity);
    c
}

fn incoming(server: &str, sender: &str, ts: i64, text: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(ts),
        body: MessageBody::Text(text.into()),
        reactions: Reactions::default(),
    }
}

/// Signed in, with conversations `a` (peer alice) and `b` (peer bob).
fn signed_in() -> State {
    let mut s = State::new();
    let follow = s.apply(ClientEvent::LoggedIn(account()));
    assert_eq!(follow, vec![Command::LoadConversations]);
    s.apply(ClientEvent::ConversationsLoaded(vec![
        direct("a", "alice", 100),
        direct("b", "bob", 200),
    ]));
    s
}

fn conv(id: &str) -> ConvId {
    ConvId::new(id)
}

fn texts(s: &State, c: &str) -> Vec<String> {
    s.messages(&conv(c))
        .map(|w| {
            w.iter()
                .map(|m| match &m.body {
                    MessageBody::Text(t) => t.clone(),
                    other => other.preview_text(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn order(s: &State) -> Vec<&str> {
    s.conversations().map(|c| c.id.as_str()).collect()
}

fn send(s: &mut State, c: &str, text: &str, now: i64) -> LocalId {
    match s.send_text(&conv(c), text, Timestamp(now)) {
        Some(Command::SendText { local_id, .. }) => local_id,
        other => panic!("expected SendText, got {other:?}"),
    }
}

#[test]
fn qr_login_flow() {
    let mut s = State::new();
    assert_eq!(s.start_qr_login(), Command::StartQrLogin);
    assert!(matches!(
        s.session(),
        Session::QrLogin(QrLogin {
            phase: QrPhase::Requesting,
            ..
        })
    ));

    let image = QrImage::Modules {
        size: 1,
        dark: vec![true],
    };
    s.apply(ClientEvent::QrReady {
        image: image.clone(),
        expires_at: None,
    });
    let Session::QrLogin(qr) = s.session() else {
        panic!()
    };
    assert_eq!(qr.generation, 1);
    assert_eq!(qr.image.as_ref(), Some(&image));

    s.apply(ClientEvent::QrScanned {
        display_name: "Lan".into(),
        avatar_url: None,
    });
    let Session::QrLogin(qr) = s.session() else {
        panic!()
    };
    assert!(matches!(&qr.phase, QrPhase::Scanned { display_name, .. } if display_name == "Lan"));

    s.apply(ClientEvent::QrExpired);
    let Session::QrLogin(qr) = s.session() else {
        panic!()
    };
    assert_eq!(qr.phase, QrPhase::Expired);

    s.start_qr_login();
    s.apply(ClientEvent::QrReady {
        image,
        expires_at: None,
    });
    let Session::QrLogin(qr) = s.session() else {
        panic!()
    };
    assert_eq!(qr.generation, 2, "a new image gets a new generation");

    let follow = s.apply(ClientEvent::LoggedIn(account()));
    assert_eq!(follow, vec![Command::LoadConversations]);
    assert_eq!(s.account().map(|a| &a.user_id), Some(&me()));
}

#[test]
fn qr_events_outside_login_are_ignored() {
    let mut s = signed_in();
    s.apply(ClientEvent::QrExpired);
    s.apply(ClientEvent::QrScanned {
        display_name: "x".into(),
        avatar_url: None,
    });
    assert!(matches!(s.session(), Session::SignedIn(_)));
    s.apply(ClientEvent::LoginFailed {
        reason: "boom".into(),
    });
    assert_eq!(s.last_error(), Some("boom"));
}

#[test]
fn chat_list_orders_pinned_then_newest() {
    let mut s = signed_in();
    assert_eq!(order(&s), ["b", "a"]);
    let mut pinned = direct("c", "carol", 1);
    pinned.pin_ts = Some(1);
    let mut top = direct("d", "dan", 0);
    top.pin_ts = Some(2);
    s.apply(ClientEvent::ConversationsLoaded(vec![pinned, top]));
    assert_eq!(order(&s), ["d", "c", "b", "a"]);
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "hi"),
    });
    assert_eq!(order(&s), ["d", "c", "a", "b"]);
    let a = s.conversation(&conv("a")).unwrap();
    assert_eq!(a.last_message.as_ref().unwrap().text, "hi");
}

fn entry_ids(list: &[ListEntry<'_>]) -> Vec<String> {
    list.iter()
        .map(|e| match e {
            ListEntry::Conversation(c) => c.id.as_str().to_owned(),
            ListEntry::Strangers { count, newest, .. } => {
                format!("strangers({count}, {})", newest.id.as_str())
            }
        })
        .collect()
}

/// Tabs split the list; unpinned strangers fold into one line where the newest would be.
#[test]
fn chat_list_tabs_and_strangers() {
    let mut s = signed_in();
    let mut other = direct("o", "olga", 500);
    other.tab = ChatTab::Other;
    let mut s1 = direct("s1", "sam", 150);
    s1.stranger = true;
    s1.unread = 2;
    let mut s2 = direct("s2", "sue", 50);
    s2.stranger = true;
    s2.unread = 1;
    let mut pinned_stranger = direct("s3", "sid", 10);
    pinned_stranger.stranger = true;
    pinned_stranger.pin_ts = Some(1);
    let mut marked = direct("m", "mia", 20);
    marked.marked_unread = true;
    s.apply(ClientEvent::ConversationsLoaded(vec![
        other,
        s1,
        s2,
        pinned_stranger,
        marked,
    ]));
    let focused = s.chat_list(ChatTab::Focused);
    assert_eq!(
        entry_ids(&focused),
        ["s3", "b", "strangers(2, s1)", "a", "m"]
    );
    assert!(matches!(focused[2], ListEntry::Strangers { unread: 3, .. }));
    assert_eq!(entry_ids(&s.chat_list(ChatTab::Other)), ["o"]);
    let strangers: Vec<&str> = s
        .strangers(ChatTab::Focused)
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(strangers, ["s1", "s2"]);
    assert_eq!(s.unread_in(ChatTab::Focused), 3);
    assert_eq!(s.unread_in(ChatTab::Other), 0);
    // Opening a conversation clears its hand-set mark.
    s.open_conversation(&conv("m"));
    assert!(!s.conversation(&conv("m")).unwrap().has_unread());
}

#[test]
fn optimistic_send_then_ack() {
    let mut s = signed_in();
    let local = send(&mut s, "a", "Tiếng Việt", 1_000);

    let w = s.messages(&conv("a")).unwrap();
    let m = w.last().unwrap();
    assert_eq!(m.status, DeliveryStatus::Pending);
    assert!(m.outgoing && m.server_id.is_none());
    let uid = m.uid;
    assert_eq!(order(&s), ["a", "b"], "sending moves the chat to the top");

    s.apply(ClientEvent::SendAcked {
        conv: conv("a"),
        local_id: local,
        server_id: MsgId::new("srv1"),
        ts: Timestamp(1_005),
    });
    let w = s.messages(&conv("a")).unwrap();
    assert_eq!(w.len(), 1);
    let m = w.last().unwrap();
    assert_eq!(m.status, DeliveryStatus::Sent);
    assert_eq!(m.server_id, Some(MsgId::new("srv1")));
    assert_eq!(m.ts, Timestamp(1_005));
    assert_eq!(m.uid, uid, "the row id survives reconciliation");
    assert!(w.by_server_id(&MsgId::new("srv1")).is_some());

    // A late echo of the same message is a duplicate.
    let mut echo = incoming("srv1", "me", 1_005, "Tiếng Việt");
    echo.local_id = Some(local);
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: echo,
    });
    assert_eq!(s.messages(&conv("a")).unwrap().len(), 1);
}

#[test]
fn echo_with_local_id_before_ack_reconciles() {
    let mut s = signed_in();
    let local = send(&mut s, "a", "xin chào", 1_000);
    let mut echo = incoming("srv1", "me", 1_002, "xin chào");
    echo.local_id = Some(local);
    let follow = s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: echo,
    });
    assert!(follow.is_empty());
    let w = s.messages(&conv("a")).unwrap();
    assert_eq!(w.len(), 1);
    assert_eq!(w.last().unwrap().status, DeliveryStatus::Sent);

    // The ack that follows is idempotent.
    s.apply(ClientEvent::SendAcked {
        conv: conv("a"),
        local_id: local,
        server_id: MsgId::new("srv1"),
        ts: Timestamp(1_002),
    });
    let w = s.messages(&conv("a")).unwrap();
    assert_eq!(w.len(), 1);
    assert_eq!(
        s.conversation(&conv("a")).unwrap().unread,
        0,
        "own echo is not unread"
    );
}

#[test]
fn echo_without_local_id_is_merged_on_ack() {
    let mut s = signed_in();
    let local = send(&mut s, "a", "hello", 1_000);
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("srv1", "me", 1_001, "hello"),
    });
    assert_eq!(s.messages(&conv("a")).unwrap().len(), 2);
    s.apply(ClientEvent::SendAcked {
        conv: conv("a"),
        local_id: local,
        server_id: MsgId::new("srv1"),
        ts: Timestamp(1_001),
    });
    let w = s.messages(&conv("a")).unwrap();
    assert_eq!(w.len(), 1);
    let m = w.last().unwrap();
    assert_eq!(m.local_id, Some(local));
    assert_eq!(m.status, DeliveryStatus::Sent);
}

#[test]
fn failed_send_and_retry() {
    let mut s = signed_in();
    let local = send(&mut s, "a", "oops", 1_000);
    s.apply(ClientEvent::SendFailed {
        conv: conv("a"),
        local_id: local,
        reason: "network".into(),
    });
    let m = s.messages(&conv("a")).unwrap().last().unwrap().clone();
    assert_eq!(
        m.status,
        DeliveryStatus::Failed {
            reason: "network".into()
        }
    );

    let cmd = s.retry_send(&conv("a"), local);
    assert_eq!(
        cmd,
        Some(Command::SendText {
            conv: conv("a"),
            local_id: local,
            text: "oops".into()
        })
    );
    let m = s.messages(&conv("a")).unwrap().last().unwrap();
    assert_eq!(m.status, DeliveryStatus::Pending);
    assert_eq!(
        s.retry_send(&conv("a"), local),
        None,
        "only failed messages retry"
    );

    s.apply(ClientEvent::SendAcked {
        conv: conv("a"),
        local_id: local,
        server_id: MsgId::new("srv9"),
        ts: Timestamp(2_000),
    });
    // A stale failure after the ack does not override Sent.
    s.apply(ClientEvent::SendFailed {
        conv: conv("a"),
        local_id: local,
        reason: "late".into(),
    });
    let m = s.messages(&conv("a")).unwrap().last().unwrap();
    assert_eq!(m.status, DeliveryStatus::Sent);
}

#[test]
fn send_rejects_blank_text_unknown_conv_and_signed_out() {
    let mut s = signed_in();
    assert_eq!(s.send_text(&conv("a"), "  \n", Timestamp(1)), None);
    assert_eq!(s.send_text(&conv("zz"), "hi", Timestamp(1)), None);
    let mut out = State::new();
    assert_eq!(out.send_text(&conv("a"), "hi", Timestamp(1)), None);
}

#[test]
fn local_ids_are_strictly_increasing() {
    let mut s = signed_in();
    let a = send(&mut s, "a", "1", 5_000);
    let b = send(&mut s, "a", "2", 5_000);
    let c = send(&mut s, "a", "3", 4_000);
    assert!(a < b && b < c);
    assert_eq!(a, LocalId(5_000));
}

#[test]
fn unread_counts_and_read_receipts() {
    let mut s = signed_in();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "one"),
    });
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m2", "alice", 301, "two"),
    });
    assert_eq!(s.conversation(&conv("a")).unwrap().unread, 2);
    assert_eq!(s.total_unread(), 2);

    // First open asks for history and the pinned messages; the unread badge clears.
    let cmds = s.open_conversation(&conv("a"));
    assert_eq!(
        cmds,
        vec![
            Command::LoadHistory {
                conv: conv("a"),
                before: None,
                limit: HISTORY_PAGE
            },
            Command::LoadPins { conv: conv("a") }
        ]
    );
    assert_eq!(s.conversation(&conv("a")).unwrap().unread, 0);

    // A message into the open conversation is read at once.
    let follow = s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m3", "alice", 302, "three"),
    });
    assert_eq!(
        follow,
        vec![Command::MarkRead {
            conv: conv("a"),
            up_to: MsgId::new("m3")
        }]
    );
    assert_eq!(s.conversation(&conv("a")).unwrap().unread, 0);

    // Re-opening after new unread sends a receipt instead of reloading.
    s.close_conversation();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m4", "alice", 303, "four"),
    });
    let cmds = s.open_conversation(&conv("a"));
    assert_eq!(
        cmds,
        vec![Command::MarkRead {
            conv: conv("a"),
            up_to: MsgId::new("m4")
        }]
    );
}

#[test]
fn duplicate_realtime_message_is_ignored() {
    let mut s = signed_in();
    for _ in 0..2 {
        s.apply(ClientEvent::MessageReceived {
            conv: conv("b"),
            message: incoming("m1", "bob", 300, "hi"),
        });
    }
    assert_eq!(texts(&s, "b"), ["hi"]);
    assert_eq!(s.conversation(&conv("b")).unwrap().unread, 1);
}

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
    });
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
    assert_eq!(s.last_error(), Some("kicked by another session"));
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

#[test]
fn recalls_replace_the_body_and_the_preview() {
    let mut s = signed_in();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "secret"),
    });
    s.apply(ClientEvent::ReactionChanged {
        conv: conv("a"),
        msg: MsgId::new("m1"),
        user: UserId::new("bob"),
        emoji: Some("❤".into()),
    });
    s.apply(ClientEvent::MessageRecalled {
        conv: conv("a"),
        msg: MsgId::new("m1"),
    });
    let m = s.messages(&conv("a")).unwrap().last().unwrap();
    assert_eq!(m.body, MessageBody::Recalled);
    assert!(m.reactions.is_empty());
    let preview = s.conversation(&conv("a")).unwrap().last_message.clone();
    assert_eq!(preview.map(|p| p.text).as_deref(), Some(RECALLED_TEXT));
    // An unknown target changes nothing.
    s.apply(ClientEvent::MessageRecalled {
        conv: conv("a"),
        msg: MsgId::new("nope"),
    });
}

#[test]
fn downloads_are_tracked_until_answered() {
    let mut s = State::new();
    assert_eq!(s.open_file("https://f.test/a", "a.pdf"), None, "signed out");
    let mut s2 = signed_in();
    std::mem::swap(&mut s, &mut s2);
    let url = "https://f.test/a";
    assert_eq!(
        s.save_file(url, "a.pdf"),
        Some(Command::SaveFile {
            url: url.into(),
            name: "a.pdf".into()
        })
    );
    assert!(s.is_downloading(url));
    assert_eq!(s.open_file(url, "a.pdf"), None, "already downloading");
    s.apply(ClientEvent::FileDownloaded {
        url: url.into(),
        path: "/d/a.pdf".into(),
        opened: false,
    });
    assert!(!s.is_downloading(url));
    assert_eq!(s.info(), Some("Saved to /d/a.pdf"));
    s.dismiss_info();
    assert!(matches!(
        s.open_file(url, "a.pdf"),
        Some(Command::OpenFile { .. })
    ));
    s.apply(ClientEvent::FileFailed {
        url: url.into(),
        reason: "HTTP 404".into(),
    });
    assert_eq!(s.info(), None);
    assert_eq!(s.last_error(), Some("Download failed: HTTP 404"));
}

#[test]
fn videos_for_the_player_are_tracked_from_download_to_forgotten() {
    use crate::VideoLoad;
    let url = "https://v.test/a";
    assert_eq!(State::new().request_video(url), None, "signed out");
    let mut s = signed_in();
    assert_eq!(s.request_video(""), None);
    assert_eq!(s.video(url), None);
    assert_eq!(
        s.request_video(url),
        Some(Command::FetchVideo { url: url.into() })
    );
    assert_eq!(
        s.video(url),
        Some(&VideoLoad::Downloading {
            done: 0,
            total: None
        })
    );
    assert_eq!(s.request_video(url), None, "already downloading");
    s.apply(ClientEvent::VideoProgress {
        url: url.into(),
        done: 5,
        total: Some(20),
    });
    assert_eq!(
        s.video(url),
        Some(&VideoLoad::Downloading {
            done: 5,
            total: Some(20)
        })
    );
    s.apply(ClientEvent::VideoReady {
        url: url.into(),
        path: "/tmp/v.mp4".into(),
    });
    assert_eq!(s.video(url), Some(&VideoLoad::Ready("/tmp/v.mp4".into())));
    // Late progress for a finished download changes nothing.
    s.apply(ClientEvent::VideoProgress {
        url: url.into(),
        done: 20,
        total: Some(20),
    });
    assert_eq!(s.video(url), Some(&VideoLoad::Ready("/tmp/v.mp4".into())));
    assert_eq!(s.request_video(url), None, "ready already");
    assert_eq!(s.forget_video(url).as_deref(), Some("/tmp/v.mp4"));
    assert_eq!(s.video(url), None);
    // A failure can be retried; answers nobody asked for are dropped.
    assert!(s.request_video(url).is_some());
    s.apply(ClientEvent::VideoFailed {
        url: url.into(),
        reason: "too large".into(),
    });
    assert_eq!(s.video(url), Some(&VideoLoad::Failed("too large".into())));
    assert_eq!(s.forget_video(url), None);
    s.apply(ClientEvent::VideoReady {
        url: "https://v.test/other".into(),
        path: "/x".into(),
    });
    assert_eq!(s.video("https://v.test/other"), None);
    assert!(
        s.request_video(url).is_some(),
        "failed ones are asked again"
    );
}

#[test]
fn notices_are_not_cursors() {
    let mut s = signed_in();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m1", "alice", 300, "hi"),
    });
    let mut notice = incoming("ev:1", "alice", 400, "");
    notice.body = MessageBody::Notice("An joined".into());
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: notice,
    });
    let w = s.messages(&conv("a")).unwrap();
    assert_eq!(w.newest_server_id(), Some(&MsgId::new("m1")));
    assert_eq!(w.oldest_server_id(), Some(&MsgId::new("m1")));
}

#[test]
fn open_conversation_is_read_only_while_attended() {
    let mut s = signed_in();
    assert!(s.is_attended());
    s.open_conversation(&conv("a"));
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![incoming("m1", "alice", 300, "one")],
        has_older: false,
    });

    // The window goes to the tray (or loses focus) with `a` still open.
    assert_eq!(s.set_attended(false), []);
    assert!(!s.is_attended());
    let follow = s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m2", "alice", 301, "two"),
    });
    assert_eq!(follow, [], "no read receipt while nobody looks");
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m3", "alice", 302, "three"),
    });
    assert_eq!(s.conversation(&conv("a")).unwrap().unread, 2);
    assert_eq!(s.total_unread(), 2);
    assert_eq!(s.active(), Some(&conv("a")), "the open chat survives");

    // A conversation list refresh while away keeps the server's count for the open chat.
    let mut refreshed = direct("a", "alice", 302);
    refreshed.unread = 2;
    s.apply(ClientEvent::ConversationsLoaded(vec![refreshed]));
    assert_eq!(s.conversation(&conv("a")).unwrap().unread, 2);

    // Coming back reads it and sends one receipt up to the newest message.
    let rev = s.conversation(&conv("a")).unwrap().rev;
    assert_eq!(
        s.set_attended(true),
        [Command::MarkRead {
            conv: conv("a"),
            up_to: MsgId::new("m3")
        }]
    );
    assert_eq!(s.conversation(&conv("a")).unwrap().unread, 0);
    assert!(s.conversation(&conv("a")).unwrap().rev > rev);
    // Attending again changes nothing.
    assert_eq!(s.set_attended(true), []);

    // Attended again: messages in the open chat are read at once.
    let follow = s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("m4", "alice", 303, "four"),
    });
    assert_eq!(
        follow,
        [Command::MarkRead {
            conv: conv("a"),
            up_to: MsgId::new("m4")
        }]
    );
    assert_eq!(s.total_unread(), 0);
}

#[test]
fn coming_back_without_unread_or_open_chat_sends_nothing() {
    let mut s = signed_in();
    s.set_attended(false);
    // Unread elsewhere, nothing open.
    s.apply(ClientEvent::MessageReceived {
        conv: conv("b"),
        message: incoming("m1", "bob", 300, "hi"),
    });
    assert_eq!(s.set_attended(true), []);
    assert_eq!(s.conversation(&conv("b")).unwrap().unread, 1);
}

#[test]
fn receipts_upgrade_own_messages_only() {
    let mut s = signed_in();
    let local = send(&mut s, "a", "hi", 1_000);
    s.apply(ClientEvent::SendAcked {
        conv: conv("a"),
        local_id: local,
        server_id: MsgId::new("s1"),
        ts: Timestamp(1_001),
    });
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: incoming("s2", "alice", 1_002, "yo"),
    });
    let status = |s: &State, id: &str| {
        s.messages(&conv("a"))
            .and_then(|w| w.by_server_id(&MsgId::new(id)))
            .map(|m| m.status.clone())
    };
    s.apply(ClientEvent::Receipt {
        conv: conv("a"),
        msg: MsgId::new("s1"),
        seen: false,
    });
    assert_eq!(status(&s, "s1"), Some(DeliveryStatus::Delivered));
    s.apply(ClientEvent::Receipt {
        conv: conv("a"),
        msg: MsgId::new("s1"),
        seen: true,
    });
    assert_eq!(status(&s, "s1"), Some(DeliveryStatus::Seen));
    // A late delivery receipt or a duplicate echo does not move it back.
    s.apply(ClientEvent::Receipt {
        conv: conv("a"),
        msg: MsgId::new("s1"),
        seen: false,
    });
    let mut echo = incoming("s1", "me", 1_001, "hi");
    echo.local_id = Some(local);
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: echo,
    });
    assert_eq!(status(&s, "s1"), Some(DeliveryStatus::Seen));
    // Incoming messages keep their status.
    s.apply(ClientEvent::Receipt {
        conv: conv("a"),
        msg: MsgId::new("s2"),
        seen: true,
    });
    assert_eq!(status(&s, "s2"), Some(DeliveryStatus::Sent));
}

#[test]
fn unread_cleared_elsewhere() {
    let mut s = signed_in();
    s.set_attended(false);
    s.apply(ClientEvent::MessageReceived {
        conv: conv("b"),
        message: incoming("x1", "bob", 300, "ping"),
    });
    assert_eq!(s.conversation(&conv("b")).unwrap().unread, 1);
    s.apply(ClientEvent::UnreadCleared { conv: conv("b") });
    assert_eq!(s.conversation(&conv("b")).unwrap().unread, 0);
    assert_eq!(s.total_unread(), 0);
}

#[test]
fn history_unavailable_is_a_notice() {
    let mut s = signed_in();
    let cmds = s.open_conversation(&conv("a"));
    assert!(matches!(
        cmds.as_slice(),
        [Command::LoadHistory { .. }, Command::LoadPins { .. }]
    ));
    s.apply(ClientEvent::HistoryUnavailable {
        conv: conv("a"),
        reason: "needs Sync V2".into(),
    });
    let w = s.messages(&conv("a")).unwrap();
    assert_eq!(w.notice(), Some("needs Sync V2"));
    assert!(!w.has_older() && !w.is_loading_older());
    assert_eq!(s.request_older(&conv("a")), None);
}

#[test]
fn terminated_is_kept_until_the_next_connection() {
    let mut s = signed_in();
    s.apply(ClientEvent::Connection(ConnectionState::Online));
    s.apply(ClientEvent::Terminated {
        reason: "another Zalo Web/PC session took over".into(),
    });
    assert_eq!(s.connection(), ConnectionState::Offline);
    assert_eq!(
        s.terminated(),
        Some("another Zalo Web/PC session took over")
    );
    assert_eq!(s.last_error(), s.terminated());
    assert!(s.account().is_some(), "still signed in");
    s.dismiss_error();
    assert!(
        s.terminated().is_some(),
        "dismissing the banner keeps the state"
    );
    s.apply(ClientEvent::Connection(ConnectionState::Connecting));
    assert_eq!(s.terminated(), None);
    let reconnecting = ConnectionState::Reconnecting {
        attempt: 2,
        retry_at: Timestamp::from_millis(5_000),
    };
    s.apply(ClientEvent::Connection(reconnecting));
    assert_eq!(s.connection(), reconnecting);
}

/// An empty first page that claims older history (the server's `hasMore` with nothing in the
/// page) gives no cursor: no "older" request that would reload the newest page.
#[test]
fn empty_page_does_not_page_from_nothing() {
    let mut s = signed_in();
    s.open_conversation(&conv("a"));
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: Vec::new(),
        has_older: true,
    });
    let w = s.messages(&conv("a")).unwrap();
    assert!(!w.has_older() && !w.is_loading_older());
    assert_eq!(s.request_older(&conv("a")), None);
}

/// Only pending local messages: there is no server id to page back from.
#[test]
fn older_needs_a_server_cursor() {
    let mut s = signed_in();
    s.open_conversation(&conv("a"));
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![incoming("m1", "alice", 10, "x")],
        has_older: true,
    });
    s.send_text(&conv("b"), "chưa gửi", Timestamp(20));
    assert!(matches!(
        s.request_older(&conv("a")),
        Some(Command::LoadHistory {
            before: Some(_),
            ..
        })
    ));
    assert_eq!(s.request_older(&conv("b")), None);
}

#[test]
fn sync_status_lifecycle() {
    let mut signed_out = State::new();
    assert_eq!(signed_out.start_sync(), None);

    let mut s = signed_in();
    assert_eq!(s.cancel_sync(), None);
    assert_eq!(s.start_sync(), Some(Command::SyncFromPhone));
    assert!(s.sync_status().unwrap().is_active());
    assert_eq!(s.start_sync(), None, "one run at a time");
    s.dismiss_sync();
    assert!(
        s.sync_status().is_some(),
        "a running sync cannot be dismissed"
    );
    s.apply(ClientEvent::SyncProgress(SyncStatus {
        phase: SyncPhase::NeedsPhone,
        text: "confirm on the phone".into(),
    }));
    assert_eq!(s.cancel_sync(), Some(Command::CancelSync));
    s.apply(ClientEvent::SyncProgress(SyncStatus {
        phase: SyncPhase::Done,
        text: "done".into(),
    }));
    assert_eq!(s.cancel_sync(), None);
    assert_eq!(
        s.start_sync(),
        Some(Command::SyncFromPhone),
        "again after it ended"
    );
    s.apply(ClientEvent::SyncProgress(SyncStatus {
        phase: SyncPhase::Failed,
        text: "rejected".into(),
    }));
    s.dismiss_sync();
    assert_eq!(s.sync_status(), None);
    s.start_sync();
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert_eq!(s.sync_status(), None);
}

#[test]
fn discovered_conversations_only_add_missing_ones() {
    let mut s = signed_in();
    let mut renamed = direct("a", "alice", 999);
    renamed.name = "Other".into();
    renamed.unread = 7;
    s.apply(ClientEvent::ConversationsDiscovered(vec![
        renamed,
        direct("z", "zed", 5),
    ]));
    let a = s.conversation(&conv("a")).unwrap();
    assert_ne!(a.name, "Other");
    assert_eq!(a.unread, 0);
    assert!(s.conversation(&conv("z")).is_some());
}

#[test]
fn synced_history_replaces_the_unavailable_notice_and_moves_previews() {
    let mut s = signed_in();
    s.open_conversation(&conv("a"));
    s.apply(ClientEvent::HistoryUnavailable {
        conv: conv("a"),
        reason: "sync from the phone".into(),
    });
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![incoming("m1", "alice", 5_000, "from the phone")],
        has_older: false,
    });
    let w = s.messages(&conv("a")).unwrap();
    assert_eq!(w.notice(), None);
    assert_eq!(texts(&s, "a"), ["from the phone"]);
    let c = s.conversation(&conv("a")).unwrap();
    assert_eq!(c.last_message.as_ref().unwrap().text, "from the phone");
    assert_eq!(c.unread, 0, "history does not count as unread");
}

// ---- calls ---------------------------------------------------------------------------------

#[test]
fn video_call_camera_state() {
    let mut s = signed_in();
    assert_eq!(
        s.start_video_call(&conv("a")),
        Some(Command::StartCall {
            conv: conv("a"),
            peer: UserId::new("alice"),
            video: true
        })
    );
    let call = s.call().unwrap();
    assert!(call.video && call.camera_on && call.peer_camera_on);
    s.apply(ClientEvent::CallStarted {
        call_id: 3,
        conv: conv("a"),
        peer: UserId::new("alice"),
        video: true,
    });
    assert_eq!(
        s.set_call_camera(false),
        Some(Command::SetCallCamera { on: false })
    );
    assert!(!s.call().unwrap().camera_on);
    s.apply(ClientEvent::CallPeerCamera {
        call_id: 3,
        on: false,
    });
    assert!(!s.call().unwrap().peer_camera_on);
    // Another call's camera is not ours.
    s.apply(ClientEvent::CallPeerCamera {
        call_id: 4,
        on: true,
    });
    assert!(!s.call().unwrap().peer_camera_on);
    assert_eq!(s.hang_up(), Some(Command::HangUpCall));
    assert_eq!(s.set_call_camera(true), None, "ending");

    // A voice call has no camera to switch.
    let mut s = signed_in();
    s.start_call(&conv("a"));
    assert!(!s.call().unwrap().camera_on);
    assert_eq!(s.set_call_camera(true), None);

    // An incoming video call can be answered without the camera.
    let mut s = signed_in();
    s.apply(ClientEvent::CallIncoming {
        call_id: 9,
        conv: conv("a"),
        peer: UserId::new("alice"),
        peer_name: String::new(),
        video: true,
    });
    assert!(s.call().unwrap().camera_on);
    assert_eq!(
        s.set_call_camera(false),
        Some(Command::SetCallCamera { on: false })
    );
    assert_eq!(s.answer_call(), Some(Command::AnswerCall));
    let call = s.call().unwrap();
    assert!(call.video && !call.camera_on);
}

#[test]
fn outgoing_call_connects_and_leaves_a_line() {
    let mut s = signed_in();
    assert_eq!(
        s.start_call(&conv("a")),
        Some(Command::StartCall {
            conv: conv("a"),
            peer: UserId::new("alice"),
            video: false
        })
    );
    // One call at a time.
    assert_eq!(s.start_call(&conv("b")), None);
    let call = s.call().unwrap();
    assert_eq!(
        (call.phase, call.call_id, call.outgoing),
        (CallPhase::Dialing, None, true)
    );
    assert_eq!(call.peer_name, "alice");

    s.apply(ClientEvent::CallStarted {
        call_id: 7,
        conv: conv("a"),
        peer: UserId::new("alice"),
        video: false,
    });
    assert_eq!(s.call().unwrap().call_id, Some(7));
    // Another call's events are ignored.
    s.apply(ClientEvent::CallPhase {
        call_id: 8,
        phase: CallPhase::Ringing,
        at: Timestamp(1_000),
    });
    assert_eq!(s.call().unwrap().phase, CallPhase::Dialing);
    s.apply(ClientEvent::CallPhase {
        call_id: 7,
        phase: CallPhase::Ringing,
        at: Timestamp(1_000),
    });
    assert_eq!(s.call().unwrap().phase, CallPhase::Ringing);
    s.apply(ClientEvent::CallPhase {
        call_id: 7,
        phase: CallPhase::Connected,
        at: Timestamp(2_000),
    });
    let call = s.call().unwrap();
    assert_eq!(call.phase, CallPhase::Connected);
    assert_eq!(call.elapsed_secs(Timestamp(67_500)), 65);

    assert_eq!(
        s.set_call_muted(true),
        Some(Command::SetCallMuted { muted: true })
    );
    assert!(s.call().unwrap().muted);
    s.apply(ClientEvent::CallPeerMuted {
        call_id: 7,
        muted: true,
    });
    assert!(s.call().unwrap().peer_muted);

    assert_eq!(s.hang_up(), Some(Command::HangUpCall));
    assert_eq!(s.call().unwrap().phase, CallPhase::Ending);
    // Ending sticks until the client confirms.
    s.apply(ClientEvent::CallPhase {
        call_id: 7,
        phase: CallPhase::Connected,
        at: Timestamp(3_000),
    });
    assert_eq!(s.call().unwrap().phase, CallPhase::Ending);
    assert_eq!(s.hang_up(), None);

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
    assert!(s.call().is_none());
    assert_eq!(texts(&s, "a"), ["[Call] out voice 65 completed"]);
    let c = s.conversation(&conv("a")).unwrap();
    assert_eq!(
        c.last_message.as_ref().unwrap().text,
        "[Call] out voice 65 completed"
    );
    assert_eq!(c.unread, 0);
    assert_eq!(order(&s), ["a", "b"]);
    let line = s.messages(&conv("a")).unwrap().last().unwrap();
    assert!(line.outgoing && line.server_id.is_none());
}

#[test]
fn incoming_call_answer_decline_and_missed() {
    let mut s = signed_in();
    let ring = |s: &mut State, id: u32| {
        s.apply(ClientEvent::CallIncoming {
            call_id: id,
            conv: conv("b"),
            peer: UserId::new("bob"),
            peer_name: "Bob (call)".into(),
            video: false,
        });
    };
    ring(&mut s, 1);
    let call = s.call().unwrap().clone();
    assert_eq!((call.phase, call.outgoing), (CallPhase::Incoming, false));
    // The conversation's name wins over the name in the call.
    assert_eq!(call.peer_name, "bob");
    // A second incoming call while one rings is ignored.
    ring(&mut s, 2);
    assert_eq!(s.call().unwrap().call_id, Some(1));
    assert_eq!(
        s.set_call_muted(false),
        Some(Command::SetCallMuted { muted: false })
    );
    assert_eq!(s.answer_call(), Some(Command::AnswerCall));
    assert_eq!(s.call().unwrap().phase, CallPhase::Connecting);
    assert_eq!(s.answer_call(), None);
    assert_eq!(s.decline_call(), None);

    // The end of another call does not end this one, but still leaves its line.
    s.apply(ClientEvent::CallEnded {
        call_id: Some(99),
        conv: conv("a"),
        peer: UserId::new("alice"),
        outgoing: false,
        video: false,
        outcome: CallOutcome::Missed,
        duration_s: 0,
        ts: Timestamp(500),
    });
    assert!(s.call().is_some());
    assert_eq!(texts(&s, "a"), ["[Call] in voice 0 missed"]);
    // Missed calls count as unread.
    assert_eq!(s.conversation(&conv("a")).unwrap().unread, 1);

    s.apply(ClientEvent::CallEnded {
        call_id: Some(1),
        conv: conv("b"),
        peer: UserId::new("bob"),
        outgoing: false,
        video: false,
        outcome: CallOutcome::Completed,
        duration_s: 3_725,
        ts: Timestamp(5_000),
    });
    assert!(s.call().is_none());
    assert_eq!(texts(&s, "b"), ["[Call] in voice 3725 completed"]);

    // Ring again and decline.
    ring(&mut s, 3);
    assert_eq!(s.decline_call(), Some(Command::DeclineCall));
    assert_eq!(s.call().unwrap().phase, CallPhase::Ending);
    s.apply(ClientEvent::CallEnded {
        call_id: Some(3),
        conv: conv("b"),
        peer: UserId::new("bob"),
        outgoing: false,
        video: false,
        outcome: CallOutcome::Declined,
        duration_s: 0,
        ts: Timestamp(6_000),
    });
    assert_eq!(texts(&s, "b").last().unwrap(), "[Call] in voice 0 declined");

    // Hanging up a ringing incoming call declines it.
    ring(&mut s, 4);
    assert_eq!(s.hang_up(), Some(Command::DeclineCall));
}

#[test]
fn calls_need_a_signed_in_chat() {
    let mut s = State::new();
    assert_eq!(s.start_call(&conv("a")), None);
    s.apply(ClientEvent::CallIncoming {
        call_id: 1,
        conv: conv("a"),
        peer: UserId::new("alice"),
        peer_name: String::new(),
        video: false,
    });
    assert!(s.call().is_none());

    let mut s = signed_in();
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv("g"),
        ConversationKind::Group { member_count: 3 },
        "Nhóm",
    )]));
    // A group's call button calls the whole group (a group call, `crate::call`).
    assert!(matches!(
        s.start_call(&conv("g")),
        Some(Command::Call(crate::call::CallCommand::StartGroupCall {
            video: false,
            ..
        }))
    ));
    assert!(s.call().is_some_and(|c| c.group.is_some()));
    assert!(s.hang_up().is_some());
    s.apply(ClientEvent::CallEnded {
        call_id: None,
        conv: conv("g"),
        peer: UserId::new(""),
        outgoing: true,
        video: false,
        outcome: CallOutcome::Failed("x".into()),
        duration_s: 0,
        ts: Timestamp(1),
    });
    assert!(s.call().is_none());
    assert_eq!(s.start_call(&conv("zz")), None);

    // A refused dial (no call id) clears the optimistic call.
    assert!(s.start_call(&conv("a")).is_some());
    s.apply(ClientEvent::CallEnded {
        call_id: None,
        conv: conv("a"),
        peer: UserId::new("alice"),
        outgoing: true,
        video: false,
        outcome: CallOutcome::Failed("offline".into()),
        duration_s: 0,
        ts: Timestamp(300),
    });
    assert!(s.call().is_none());
    assert_eq!(texts(&s, "a"), ["[Call] out voice 0 failed:offline"]);

    // A call from someone without a chat creates one; logging out drops the call.
    s.apply(ClientEvent::CallIncoming {
        call_id: 5,
        conv: conv("u:new"),
        peer: UserId::new("new"),
        peer_name: "Người lạ".into(),
        video: false,
    });
    assert_eq!(s.call().unwrap().peer_name, "Người lạ");
    s.apply(ClientEvent::CallEnded {
        call_id: Some(5),
        conv: conv("u:new"),
        peer: UserId::new("new"),
        outgoing: false,
        video: false,
        outcome: CallOutcome::Missed,
        duration_s: 0,
        ts: Timestamp(400),
    });
    assert!(s.conversation(&conv("u:new")).is_some());
    s.apply(ClientEvent::CallIncoming {
        call_id: 6,
        conv: conv("a"),
        peer: UserId::new("alice"),
        peer_name: String::new(),
        video: false,
    });
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(s.call().is_none());
}

#[test]
fn call_durations() {
    assert_eq!(format_duration(0), "0:00");
    assert_eq!(format_duration(59), "0:59");
    assert_eq!(format_duration(600), "10:00");
    assert_eq!(format_duration(3_600), "1:00:00");
}

#[test]
fn media_is_fetched_once_and_taken_by_the_ui() {
    let mut s = State::new();
    assert_eq!(s.request_media("https://a/x.jpg"), None, "signed out");
    let mut s = signed_in();
    let url = "https://a/x.jpg";
    assert_eq!(
        s.request_media(url),
        Some(Command::FetchMedia { url: url.into() })
    );
    assert_eq!(s.request_media(url), None, "already pending");
    assert_eq!(s.media(url), Some(&Media::Pending));
    assert_eq!(s.take_media(url), None);
    s.apply(ClientEvent::MediaLoaded {
        url: url.into(),
        bytes: vec![1, 2, 3],
    });
    assert_eq!(s.take_media(url).as_deref(), Some(&[1, 2, 3][..]));
    assert_eq!(s.media(url), None);
    // Asked again after the bytes were taken (the UI evicted the picture).
    assert!(s.request_media(url).is_some());
    s.apply(ClientEvent::MediaFailed {
        url: url.into(),
        reason: "404".into(),
    });
    assert_eq!(s.media(url), Some(&Media::Failed));
    assert_eq!(s.request_media(url), None, "failed URLs are not retried");
    // Unasked-for bytes are dropped.
    s.apply(ClientEvent::MediaLoaded {
        url: "https://other".into(),
        bytes: vec![0],
    });
    assert_eq!(s.media("https://other"), None);
}

#[test]
fn profiles_and_direct_conversations() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![
        Profile {
            user_id: UserId::new("alice"),
            display_name: "Alice".into(),
            avatar_url: None,
        },
        Profile {
            user_id: me(),
            display_name: "Tôi".into(),
            avatar_url: None,
        },
    ]));
    let names: Vec<&str> = s.profiles().map(|p| p.display_name.as_str()).collect();
    assert_eq!(names, ["Alice"]);
    assert_eq!(
        s.direct_conversation(&UserId::new("alice")),
        Some(&conv("a"))
    );
    assert_eq!(s.direct_conversation(&UserId::new("carol")), None);
}

/// Sent name cards and bank accounts show as cards (the log's card widgets), not as
/// `[Contact]` placeholder text.
#[test]
fn sent_cards_are_card_bodies() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("bob"),
        display_name: "Bob".into(),
        avatar_url: Some("https://a.test/bob.jpg".into()),
    }]));
    let cmd = s.send_contact_card(&conv("a"), &UserId::new("bob"), Timestamp(300));
    assert!(matches!(
        cmd,
        Some(Command::Attach(AttachCommand::SendContactCard { .. }))
    ));
    let card = BankCard {
        bin: "970436".into(),
        bank_name: "Vietcombank".into(),
        account_number: "0123".into(),
        holder: "NGUYEN AN".into(),
    };
    assert!(
        s.send_bank_card(&conv("a"), card.clone(), Timestamp(301))
            .is_some()
    );
    let bodies: Vec<MessageBody> = s
        .messages(&conv("a"))
        .unwrap()
        .iter()
        .map(|m| m.body.clone())
        .collect();
    assert_eq!(
        bodies,
        [
            MessageBody::Contact(ContactCard {
                user_id: Some(UserId::new("bob")),
                name: "Bob".into(),
                avatar_url: Some("https://a.test/bob.jpg".into()),
                detail: String::new(),
            }),
            MessageBody::BankAccount(card),
        ]
    );
    assert_eq!(
        texts(&s, "a"),
        ["[Contact] Bob", "[Bank account] Vietcombank"]
    );
}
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
