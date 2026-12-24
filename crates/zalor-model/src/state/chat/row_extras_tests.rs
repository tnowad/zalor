//! Server-side mutes, nicknames, the hidden-chat PIN, reports, the "seen" mark of friend
//! requests, group invitations, call lines and the persisted "@" marker, on the model.

use crate::compose::{Mention, MentionKind, RichText};
use crate::*;

fn conv(id: &str) -> ConvId {
    ConvId::new(id)
}

fn user(id: &str) -> UserId {
    UserId::new(id)
}

fn direct(id: &str, peer: &str, name: &str, activity: i64) -> Conversation {
    let mut c = Conversation::new(
        conv(id),
        ConversationKind::Direct { peer: user(peer) },
        name,
    );
    c.last_activity = Timestamp(activity);
    c
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: user("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    let mut g = Conversation::new(
        conv("g"),
        ConversationKind::Group { member_count: 3 },
        "Nhóm",
    );
    g.last_activity = Timestamp(300);
    s.apply(ClientEvent::ConversationsLoaded(vec![
        direct("a", "alice", "Alice", 100),
        direct("b", "bob", "Bob", 200),
        g,
    ]));
    s.apply(ClientEvent::ProfilesLoaded(vec![
        Profile {
            user_id: user("alice"),
            display_name: "Alice".into(),
            avatar_url: None,
        },
        Profile {
            user_id: user("bob"),
            display_name: "Bob".into(),
            avatar_url: None,
        },
    ]));
    s
}

fn ticket(c: Option<Command>) -> u64 {
    match c {
        Some(Command::List(
            ListCommand::SetNickname { ticket, .. }
            | ListCommand::SetHiddenPin { ticket, .. }
            | ListCommand::Report { ticket, .. },
        )) => ticket,
        other => panic!("not a row command: {other:?}"),
    }
}

fn settle(s: &mut State, ticket: u64, error: Option<&str>) {
    s.apply(ClientEvent::List(ListEvent::Settled {
        ticket,
        error: error.map(str::to_owned),
    }));
}

// ---- mutes ----------------------------------------------------------------------------------

#[test]
fn the_servers_mutes_reach_the_settings_in_order() {
    let mut s = state();
    assert!(s.take_mute_updates().is_empty());
    let entries = vec![MuteEntry {
        conv: conv("g"),
        until_ms: MUTE_FOREVER,
    }];
    s.apply(ClientEvent::List(ListEvent::MutesLoaded(entries.clone())));
    s.apply(ClientEvent::List(ListEvent::MuteChanged {
        conv: conv("a"),
        until_ms: Some(5_000),
    }));
    s.apply(ClientEvent::List(ListEvent::MuteChanged {
        conv: conv("g"),
        until_ms: None,
    }));
    assert_eq!(
        s.take_mute_updates(),
        vec![
            MuteUpdate::Replace(entries),
            MuteUpdate::One {
                conv: conv("a"),
                until_ms: Some(5_000)
            },
            MuteUpdate::One {
                conv: conv("g"),
                until_ms: None
            },
        ]
    );
    assert!(s.take_mute_updates().is_empty(), "taken once");
}

#[test]
fn a_mute_decision_becomes_a_set_mute_command() {
    let s = state();
    assert_eq!(
        s.mute_command(&conv("a"), Some(9_000), Timestamp(1_000)),
        Command::List(ListCommand::SetMute {
            conv: conv("a"),
            until_ms: Some(9_000),
            now_ms: 1_000
        })
    );
}

// ---- nicknames ------------------------------------------------------------------------------

#[test]
fn a_nickname_shows_everywhere_a_name_does_and_can_be_taken_back() {
    let mut s = state();
    let command = s.set_nickname(&user("alice"), "  Bạn thân ");
    let t = ticket(command.clone());
    assert_eq!(
        command,
        Some(Command::List(ListCommand::SetNickname {
            ticket: t,
            user: user("alice"),
            nickname: "Bạn thân".into()
        }))
    );
    assert_eq!(s.display_name(&user("alice")), "Bạn thân");
    assert_eq!(s.conversation(&conv("a")).unwrap().name, "Bạn thân");
    assert_eq!(s.nickname(&user("alice")), Some("Bạn thân"));
    assert_eq!(s.real_name(&user("alice")), Some("Alice"));
    // No change, no command.
    assert!(s.set_nickname(&user("alice"), "Bạn thân").is_none());
    // The server refuses: the old name is back.
    settle(&mut s, t, Some("no"));
    assert_eq!(s.display_name(&user("alice")), "Alice");
    assert_eq!(s.conversation(&conv("a")).unwrap().name, "Alice");
    assert_eq!(s.nickname(&user("alice")), None);
}

#[test]
fn a_nickname_survives_the_profiles_and_the_list_loading_again() {
    let mut s = state();
    s.apply(ClientEvent::List(ListEvent::NicknamesLoaded(vec![(
        user("alice"),
        "Chị Ánh".into(),
    )])));
    assert_eq!(s.display_name(&user("alice")), "Chị Ánh");
    // The friend list and the chat list arrive with the real name.
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: user("alice"),
        display_name: "Alice Nguyen".into(),
        avatar_url: None,
    }]));
    s.apply(ClientEvent::ConversationsLoaded(vec![direct(
        "a",
        "alice",
        "Alice Nguyen",
        150,
    )]));
    assert_eq!(s.display_name(&user("alice")), "Chị Ánh");
    assert_eq!(s.conversation(&conv("a")).unwrap().name, "Chị Ánh");
    assert_eq!(s.real_name(&user("alice")), Some("Alice Nguyen"));
    // Another device removed it: the real name returns.
    s.apply(ClientEvent::List(ListEvent::NicknamesLoaded(Vec::new())));
    assert_eq!(s.display_name(&user("alice")), "Alice Nguyen");
    assert_eq!(s.conversation(&conv("a")).unwrap().name, "Alice Nguyen");
}

#[test]
fn clearing_a_nickname_asks_for_the_removal() {
    let mut s = state();
    s.apply(ClientEvent::List(ListEvent::NicknamesLoaded(vec![(
        user("bob"),
        "Anh Bob".into(),
    )])));
    let command = s.set_nickname(&user("bob"), "");
    assert!(matches!(
        command,
        Some(Command::List(ListCommand::SetNickname { ref nickname, .. })) if nickname.is_empty()
    ));
    assert_eq!(s.display_name(&user("bob")), "Bob");
}

// ---- the hidden-chat PIN --------------------------------------------------------------------

#[test]
fn the_pin_is_checked_against_the_servers_hash() {
    let mut s = state();
    assert_eq!(s.hidden_pin(), &HiddenPin::Unknown);
    assert!(!s.is_hidden_pin("1234"));
    s.apply(ClientEvent::List(ListEvent::HiddenPin(None)));
    assert_eq!(s.hidden_pin(), &HiddenPin::NotSet);
    assert!(!s.is_hidden_pin("1234"));
    // md5("1234").
    assert_eq!(pin_hash("1234"), "81dc9bdb52d04dc20036dbd8313ed055");
    s.apply(ClientEvent::List(ListEvent::HiddenPin(Some(pin_hash(
        "1234",
    )))));
    assert!(s.is_hidden_pin("1234"));
    assert!(!s.is_hidden_pin("1235"));
    assert!(!s.is_hidden_pin("123"), "four digits only");
    assert!(!s.is_hidden_pin(""));
    // The server may write the hash in upper case.
    s.apply(ClientEvent::List(ListEvent::HiddenPin(Some(
        pin_hash("1234").to_uppercase(),
    ))));
    assert!(s.is_hidden_pin("1234"));
}

#[test]
fn a_pin_is_four_digits_and_goes_out_as_its_hash() {
    let mut s = state();
    for bad in ["", "123", "12345", "12a4", " 123"] {
        assert!(s.set_hidden_pin(bad).is_none(), "{bad:?}");
    }
    let command = s.set_hidden_pin("0042");
    assert!(matches!(
        &command,
        Some(Command::List(ListCommand::SetHiddenPin { hash, .. })) if *hash == pin_hash("0042")
    ));
    // A refusal reaches the error line.
    let t = ticket(command);
    settle(&mut s, t, Some("PIN refused"));
    assert_eq!(
        s.last_error().and_then(|t| t.lines().next()),
        Some("PIN refused")
    );
}

#[test]
fn hidden_chats_are_listed_newest_first() {
    let mut s = state();
    assert!(s.hidden_conversations().is_empty());
    s.apply(ClientEvent::List(ListEvent::HiddenSet(vec![
        conv("a"),
        conv("b"),
    ])));
    let names: Vec<&str> = s
        .hidden_conversations()
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["Bob", "Alice"]);
    // Unhiding takes one out of the viewer too.
    let command = s.hide_conversation(&conv("b"), false);
    assert!(command.is_some());
    assert_eq!(s.hidden_conversations().len(), 1);
}

// ---- report ---------------------------------------------------------------------------------

#[test]
fn a_report_goes_out_once_and_reports_its_outcome() {
    let mut s = state();
    // "Other" needs words.
    assert!(
        s.report_conversation(&conv("a"), ReportReason::Other, "  ")
            .is_none()
    );
    let command = s.report_conversation(&conv("a"), ReportReason::Scam, "");
    let t = ticket(command.clone());
    assert_eq!(
        command,
        Some(Command::List(ListCommand::Report {
            ticket: t,
            conv: conv("a"),
            reason: 3,
            text: String::new()
        }))
    );
    assert_eq!(s.report_status(), Some(&ReportState::Sending(t)));
    // One at a time; the dialog cannot be cleared while it is going out.
    assert!(
        s.report_conversation(&conv("b"), ReportReason::Annoying, "")
            .is_none()
    );
    s.clear_report();
    assert_eq!(s.report_status(), Some(&ReportState::Sending(t)));
    s.apply(ClientEvent::List(ListEvent::Reported { ticket: t }));
    assert_eq!(s.report_status(), Some(&ReportState::Sent));
    s.clear_report();
    assert_eq!(s.report_status(), None);
    // A refusal shows in the dialog.
    let t = ticket(s.report_conversation(&conv("g"), ReportReason::Other, "spam"));
    settle(&mut s, t, Some("cannot report"));
    assert_eq!(
        s.report_status(),
        Some(&ReportState::Failed("cannot report".into()))
    );
    assert!(
        s.report_conversation(&conv("nope"), ReportReason::Scam, "")
            .is_none()
    );
}

#[test]
fn report_reasons_round_trip() {
    for r in ReportReason::ALL {
        assert_eq!(ReportReason::from_code(r.code()), Some(r));
    }
    assert_eq!(ReportReason::from_code(99), None);
}

// ---- contacts -------------------------------------------------------------------------------

fn request(id: &str) -> FriendRequest {
    FriendRequest {
        user: user(id),
        name: id.into(),
        avatar_url: None,
        message: String::new(),
        at: None,
        source: None,
    }
}

#[test]
fn only_unseen_requests_count_for_the_badge_until_the_page_is_shown() {
    let mut s = state();
    s.apply(ClientEvent::Contacts(ContactsEvent::RequestsLoaded {
        received: vec![request("x"), request("y")],
        sent: Vec::new(),
    }));
    s.apply(ClientEvent::Contacts(ContactsEvent::UnseenRequests(vec![
        user("y"),
    ])));
    assert_eq!(s.contacts().received_count(), 2);
    assert_eq!(s.contacts().unseen_count(), 1);
    assert!(s.contacts().is_unseen(&user("y")));
    // A new one arrives in realtime.
    s.apply(ClientEvent::Contacts(ContactsEvent::RequestReceived(
        request("z"),
    )));
    assert_eq!(s.contacts().unseen_count(), 2);
    // Showing the page marks them, tells the server once, and clears the badge.
    let command = s.mark_requests_seen();
    assert_eq!(
        command,
        Some(Command::Contacts(ContactsCommand::MarkRequestsSeen {
            users: vec![user("y"), user("z")]
        }))
    );
    assert_eq!(s.contacts().unseen_count(), 0);
    assert!(s.mark_requests_seen().is_none());
    assert_eq!(s.contacts().received_count(), 3, "they stay listed");
}

fn invitation(group: &str) -> GroupInvitation {
    GroupInvitation {
        group: group.into(),
        name: format!("Nhóm {group}"),
        avatar_url: None,
        inviter: "An".into(),
        members: 9,
        expires: None,
    }
}

#[test]
fn group_invitations_are_answered_one_at_a_time() {
    let mut s = state();
    assert!(!s.contacts().invites_loaded());
    assert_eq!(
        s.request_invites(),
        Some(Command::Contacts(ContactsCommand::LoadInvites))
    );
    s.apply(ClientEvent::Contacts(ContactsEvent::InvitesLoaded(vec![
        invitation("1"),
        invitation("2"),
    ])));
    assert_eq!(s.contacts().invites_count(), 2);
    assert_eq!(
        s.accept_invite("1"),
        Some(Command::Contacts(ContactsCommand::AcceptInvite {
            group: "1".into()
        }))
    );
    assert!(s.contacts().is_invite_busy("1"));
    assert!(s.accept_invite("1").is_none(), "already running");
    assert!(s.decline_invite("1", true).is_none());
    s.apply(ClientEvent::Contacts(ContactsEvent::InviteResolved {
        group: "1".into(),
        accepted: true,
    }));
    assert_eq!(s.contacts().invites().len(), 1);
    assert!(!s.contacts().is_invite_busy("1"));
    assert_eq!(
        s.decline_invite("2", false),
        Some(Command::Contacts(ContactsCommand::DeclineInvite {
            group: "2".into(),
            block: false
        }))
    );
    s.apply(ClientEvent::Contacts(ContactsEvent::InviteFailed {
        group: "2".into(),
        reason: "nope".into(),
    }));
    assert!(!s.contacts().is_invite_busy("2"));
    assert_eq!(s.contacts().invites().len(), 1, "a failure keeps it");
    assert_eq!(s.last_error().and_then(|t| t.lines().next()), Some("nope"));
}

#[test]
fn unfriending_is_one_action_and_a_removal_ends_it() {
    let mut s = state();
    let command = s.unfriend(&user("alice"));
    assert_eq!(
        command,
        Some(Command::Contacts(ContactsCommand::Unfriend {
            user: user("alice")
        }))
    );
    assert!(s.contacts().is_busy(&user("alice")));
    assert!(s.unfriend(&user("alice")).is_none());
    assert!(s.unfriend(&user("me")).is_none(), "not yourself");
    s.apply(ClientEvent::Contacts(ContactsEvent::FriendshipChanged {
        user: user("alice"),
        friends: false,
    }));
    assert!(!s.contacts().is_busy(&user("alice")));
}

// ---- call lines -----------------------------------------------------------------------------

#[test]
fn a_call_is_kept_in_a_marker_the_window_translates() {
    let record = CallRecord {
        outgoing: true,
        video: true,
        outcome: CallOutcome::Completed,
        duration_s: 65,
    };
    assert_eq!(record.marker(), "[Call] out video 65 completed");
    assert_eq!(
        CallRecord::from_marker(&record.marker()),
        Some(record.clone())
    );
    assert_eq!(
        MessageBody::Call(record).preview_text(),
        "[Call] out video 65 completed"
    );
    assert_eq!(CallRecord::from_marker("hello"), None);
    assert_eq!(CallRecord::from_marker("[Call] up video 1 busy"), None);
    assert_eq!(CallRecord::from_marker("[Call] in voice x busy"), None);
}

// ---- the "@" marker across restarts ---------------------------------------------------------

#[test]
fn the_mention_marker_survives_a_restart_until_the_chat_is_read() {
    let mut s = state();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("g"),
        message: IncomingMessage {
            server_id: MsgId::new("m1"),
            local_id: None,
            sender: user("lan"),
            ts: Timestamp(400),
            body: MessageBody::RichText(RichText {
                text: "@Tôi hi".into(),
                mentions: vec![Mention {
                    uid: "me".into(),
                    pos: 0,
                    len: 4,
                    kind: MentionKind::User,
                }],
                ..RichText::default()
            }),
            reactions: Reactions::default(),
        },
    });
    assert!(s.has_mention(&conv("g")));
    let snapshot = s.snapshot(10).expect("signed in");
    assert_eq!(snapshot.mentions, vec![conv("g")]);
    let json = serde_json::to_string(&snapshot).unwrap();
    let back: Snapshot = serde_json::from_str(&json).unwrap();

    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(back)));
    assert!(fresh.has_mention(&conv("g")));
    // The server list after the restart says it was read elsewhere: the marker goes.
    let mut read = Conversation::new(
        conv("g"),
        ConversationKind::Group { member_count: 3 },
        "Nhóm",
    );
    read.unread = 0;
    read.last_activity = Timestamp(400);
    fresh.apply(ClientEvent::ConversationsLoaded(vec![read]));
    assert!(!fresh.has_mention(&conv("g")));
}

#[test]
fn a_cache_written_before_the_marker_was_kept_still_loads() {
    let s = state();
    let snapshot = s.snapshot(10).expect("signed in");
    let mut value = serde_json::to_value(&snapshot).unwrap();
    value.as_object_mut().unwrap().remove("mentions");
    let old: Snapshot = serde_json::from_value(value).unwrap();
    assert!(old.mentions.is_empty());
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(old)));
    assert_eq!(fresh.conversations().count(), 3);
}
