//! Recalls, downloads, attention, receipts and sync.

use super::*;
use crate::*;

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
        action: None,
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
    assert_eq!(
        s.info().and_then(|t| t.lines().next()),
        Some("Saved to /d/a.pdf")
    );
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
    assert_eq!(
        s.last_error().and_then(|t| t.lines().next()),
        Some("Download failed: HTTP 404")
    );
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

#[test]
fn a_sign_in_reason_from_the_server_cannot_write_a_line() {
    let mut s = signed_in();
    s.apply(ClientEvent::SessionUnavailable {
        reason: Some("no\n\u{1e}event.left\u{1d}members\u{1d}x".to_owned()),
    });
    let shown = s.last_error().expect("the reason is shown");
    assert_eq!(crate::system_line::decode(shown), None, "{shown:?}");
}
