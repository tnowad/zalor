//! Signing in, the chat list, sending and unread counts.

use super::*;
use crate::*;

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
    assert_eq!(s.last_error().and_then(|t| t.lines().next()), Some("boom"));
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
            ListEntry::MediaBox { count, newest, .. } => {
                format!("media({count}, {})", newest.id.as_str())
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
