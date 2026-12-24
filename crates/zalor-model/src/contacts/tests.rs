//! Contacts: requests, blocking, birthdays, lookups and opening a chat with a non-contact.

use crate::*;

fn signed_in() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    s
}

fn request(id: &str, name: &str) -> FriendRequest {
    FriendRequest {
        user: UserId::new(id),
        name: name.into(),
        avatar_url: None,
        message: "hi".into(),
        at: None,
        source: None,
    }
}

fn contacts(s: &mut State, e: ContactsEvent) {
    s.apply(ClientEvent::Contacts(e));
}

#[test]
fn birthdays_parse_the_profile_text_or_the_timestamp() {
    let b = Birthday::parse("05/03/1990", 0).unwrap();
    assert_eq!((b.day, b.month, b.year), (5, 3, Some(1990)));
    assert_eq!(b.text(), "05/03/1990");
    // A hidden year.
    let b = Birthday::parse("5/3/0", 0).unwrap();
    assert_eq!((b.day, b.month, b.year), (5, 3, None));
    assert_eq!(Birthday::parse("31/02/1990", 0), None);
    assert_eq!(Birthday::parse("", 0), None);
    assert_eq!(Birthday::parse("x", 0), None);
    // 1990-03-05 00:00 UTC.
    let b = Birthday::parse("", 636_595_200).unwrap();
    assert_eq!((b.day, b.month, b.year), (5, 3, Some(1990)));
}

#[test]
fn days_until_wraps_the_year_and_keeps_29_february() {
    let b = Birthday::parse("05/03/1990", 0).unwrap();
    assert_eq!(b.days_until(Date::new(2026, 3, 5)), 0);
    assert_eq!(b.days_until(Date::new(2026, 3, 4)), 1);
    assert_eq!(b.days_until(Date::new(2026, 3, 6)), 364);
    assert_eq!(b.days_until(Date::new(2026, 12, 31)), 64);
    assert_eq!(b.turning(Date::new(2026, 3, 4)), Some(36));
    assert_eq!(b.turning(Date::new(2026, 3, 6)), Some(37));
    let leap = Birthday::parse("29/02/2000", 0).unwrap();
    assert_eq!(leap.days_until(Date::new(2027, 2, 27)), 1);
    assert_eq!(leap.days_until(Date::new(2028, 2, 28)), 1);
    assert_eq!(Date::from_unix_secs(0), Date::new(1970, 1, 1));
}

#[test]
fn upcoming_birthdays_are_sorted_and_limited() {
    let mut s = signed_in();
    let b = |t: &str| Birthday::parse(t, 0).unwrap();
    contacts(
        &mut s,
        ContactsEvent::BirthdaysLoaded(vec![
            (UserId::new("far"), b("01/09/1980")),
            (UserId::new("soon"), b("10/03/1980")),
            (UserId::new("today"), b("05/03/1999")),
        ]),
    );
    let today = Date::new(2026, 3, 5);
    let list = s.contacts().upcoming_birthdays(today, 30);
    let names: Vec<&str> = list.iter().map(|e| e.user.as_str()).collect();
    assert_eq!(names, ["today", "soon"]);
    assert_eq!(s.contacts().birthdays_today(today).len(), 1);
    assert_eq!(
        s.contacts().birthday(&UserId::new("far")),
        Some(b("01/09/1980"))
    );
}

#[test]
fn a_request_arrives_is_accepted_and_clears_the_badge() {
    let mut s = signed_in();
    contacts(
        &mut s,
        ContactsEvent::RequestsLoaded {
            received: vec![request("1", "An")],
            sent: vec![request("2", "Bình")],
        },
    );
    assert_eq!(s.contacts().received_count(), 1);
    assert!(s.contacts().is_sent(&UserId::new("2")));
    // Realtime: a new one, shown as an info line, newest first.
    contacts(&mut s, ContactsEvent::RequestReceived(request("3", "Chi")));
    assert_eq!(s.contacts().received_count(), 2);
    assert_eq!(s.contacts().received()[0].user, UserId::new("3"));
    assert_eq!(
        s.info().and_then(|t| t.lines().next()),
        Some("Chi sent you a friend request")
    );
    // Accept: busy until the answer, then gone.
    let user = UserId::new("3");
    let cmd = s.accept_friend_request(&user);
    assert_eq!(
        cmd,
        Some(Command::Contacts(ContactsCommand::Accept {
            user: user.clone(),
            hide_activities: false,
        }))
    );
    assert!(s.contacts().is_busy(&user));
    assert_eq!(s.accept_friend_request(&user), None, "one action at a time");
    contacts(
        &mut s,
        ContactsEvent::RequestResolved {
            user: user.clone(),
            resolution: Resolution::Accepted,
            request: None,
        },
    );
    assert!(!s.contacts().is_busy(&user));
    assert_eq!(s.contacts().received_count(), 1);
}

#[test]
fn decline_undo_and_failure() {
    let mut s = signed_in();
    contacts(
        &mut s,
        ContactsEvent::RequestsLoaded {
            received: vec![request("1", "An")],
            sent: vec![request("2", "Bình")],
        },
    );
    let (a, b) = (UserId::new("1"), UserId::new("2"));
    assert!(s.decline_friend_request(&a).is_some());
    assert!(s.undo_friend_request(&b).is_some());
    contacts(
        &mut s,
        ContactsEvent::ActionFailed {
            user: a.clone(),
            reason: "no".into(),
        },
    );
    assert_eq!(s.last_error().and_then(|t| t.lines().next()), Some("no"));
    assert!(!s.contacts().is_busy(&a));
    assert_eq!(
        s.contacts().received_count(),
        1,
        "a failure keeps the request"
    );
    contacts(
        &mut s,
        ContactsEvent::RequestResolved {
            user: b.clone(),
            resolution: Resolution::Undone,
            request: None,
        },
    );
    assert!(s.contacts().sent().is_empty());
    // Sent from a lookup: listed first.
    contacts(
        &mut s,
        ContactsEvent::RequestResolved {
            user: UserId::new("9"),
            resolution: Resolution::Sent,
            request: Some(request("9", "Dũng")),
        },
    );
    assert_eq!(s.contacts().sent()[0].user, UserId::new("9"));
}

#[test]
fn block_and_diary_block_are_separate_sets() {
    let mut s = signed_in();
    let u = UserId::new("5");
    assert_eq!(
        s.block_user(&u),
        Some(Command::Contacts(ContactsCommand::Block {
            user: u.clone()
        }))
    );
    contacts(
        &mut s,
        ContactsEvent::BlockChanged {
            user: u.clone(),
            blocked: true,
            who: Some(BlockedUser {
                user: u.clone(),
                name: "Eo".into(),
                avatar_url: None,
            }),
        },
    );
    assert!(s.contacts().is_blocked(&u));
    assert!(!s.contacts().is_feed_blocked(&u));
    assert_eq!(s.contacts().blocked()[0].name, "Eo");
    assert!(s.set_feed_blocked(&u, true).is_some());
    contacts(
        &mut s,
        ContactsEvent::FeedBlockChanged {
            user: u.clone(),
            blocked: true,
        },
    );
    assert!(s.contacts().is_feed_blocked(&u));
    assert!(s.unblock_user(&u).is_some());
    contacts(
        &mut s,
        ContactsEvent::BlockChanged {
            user: u.clone(),
            blocked: false,
            who: None,
        },
    );
    assert!(!s.contacts().is_blocked(&u));
    assert!(s.block_user(&UserId::new("me")).is_none(), "not oneself");
}

#[test]
fn a_lookup_shows_its_answer_and_drops_a_stale_one() {
    let mut s = signed_in();
    assert!(s.find_by_phone("12").is_none());
    assert!(matches!(s.contacts().lookup(), Lookup::Failed { .. }));
    let cmd = s.find_by_phone(" 0912345678 ").unwrap();
    assert_eq!(
        cmd,
        Command::Contacts(ContactsCommand::FindByPhone {
            phone: "0912345678".into()
        })
    );
    assert!(matches!(s.contacts().lookup(), Lookup::Searching { .. }));
    let card = PersonCard {
        user: UserId::new("7"),
        name: "Hà".into(),
        avatar_url: None,
        phone: Some("0912345678".into()),
        birthday: None,
        gender: None,
        status: String::new(),
    };
    // An answer for another number is ignored.
    contacts(
        &mut s,
        ContactsEvent::LookupDone {
            phone: "0999999999".into(),
            card: Some(card.clone()),
            relation: Relation::Friend,
        },
    );
    assert!(matches!(s.contacts().lookup(), Lookup::Searching { .. }));
    contacts(
        &mut s,
        ContactsEvent::LookupDone {
            phone: "0912345678".into(),
            card: Some(card.clone()),
            relation: Relation::Stranger,
        },
    );
    assert_eq!(s.contacts().lookup(), &Lookup::Found(card));
    assert_eq!(s.contacts().lookup_relation(), Relation::Stranger);
    // Sending the request flips the relation.
    assert!(s.send_friend_request(&UserId::new("7"), " Hi ").is_some());
    contacts(
        &mut s,
        ContactsEvent::RequestResolved {
            user: UserId::new("7"),
            resolution: Resolution::Sent,
            request: Some(request("7", "Hà")),
        },
    );
    assert_eq!(s.contacts().lookup_relation(), Relation::RequestSent);
    // Not found.
    s.find_by_phone("0900000000");
    contacts(
        &mut s,
        ContactsEvent::LookupDone {
            phone: "0900000000".into(),
            card: None,
            relation: Relation::Stranger,
        },
    );
    assert!(matches!(s.contacts().lookup(), Lookup::NotFound { .. }));
}

#[test]
fn a_chat_with_a_non_contact_is_local_until_the_first_message() {
    let mut s = signed_in();
    let peer = UserId::new("42");
    assert!(s.direct_conversation(&peer).is_none());
    let (conv, commands) = s.open_direct(&peer, Some("Khách"), None).unwrap();
    assert_eq!(conv, direct_conv_id(&peer));
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::LoadHistory { .. })),
        "no history to fetch for a chat that does not exist yet"
    );
    assert_eq!(s.active(), Some(&conv));
    assert_eq!(s.conversation(&conv).unwrap().name, "Khách");
    assert!(
        s.chat_list(ChatTab::Focused).is_empty(),
        "hidden until a message"
    );
    assert_eq!(s.conversations().len(), 0);
    // Opening it again reuses it.
    let (again, _) = s.open_direct(&peer, None, None).unwrap();
    assert_eq!(again, conv);
    // The user can send.
    let cmd = s.send_text(&conv, "xin chào", Timestamp(5_000)).unwrap();
    assert!(matches!(cmd, Command::SendText { .. }));
    let list = s.chat_list(ChatTab::Focused);
    assert_eq!(list.len(), 1);
    assert!(matches!(list[0], ListEntry::Conversation(c) if c.id == conv));
    assert_eq!(s.direct_conversation(&peer), Some(&conv));
    // A server list that names it does not duplicate it.
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv.clone(),
        ConversationKind::Direct { peer: peer.clone() },
        "Khách",
    )]));
    assert_eq!(s.chat_list(ChatTab::Focused).len(), 1);
    // Oneself has no chat.
    assert!(s.open_direct(&UserId::new("me"), None, None).is_none());
}

#[test]
fn a_known_profile_names_the_new_chat_and_signing_out_forgets_it() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("8"),
        display_name: "Lan".into(),
        avatar_url: Some("https://a/l.jpg".into()),
    }]));
    let (conv, _) = s
        .open_direct(&UserId::new("8"), Some("ignored"), None)
        .unwrap();
    let c = s.conversation(&conv).unwrap();
    assert_eq!(
        (c.name.as_str(), c.avatar_url.as_deref()),
        ("Lan", Some("https://a/l.jpg"))
    );
    contacts(&mut s, ContactsEvent::RequestReceived(request("1", "An")));
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert_eq!(s.contacts().received_count(), 0);
    assert!(s.conversation(&conv).is_none());
}

#[test]
fn details_are_asked_once() {
    let mut s = signed_in();
    let u = UserId::new("3");
    assert!(s.request_details(&u).is_some());
    assert!(s.request_details(&u).is_none());
    contacts(
        &mut s,
        ContactsEvent::DetailsLoaded {
            user: u.clone(),
            details: Details {
                card: None,
                mutual_groups: vec![ConvId::new("g:1")],
                relation: Relation::Friend,
                loaded: true,
                official: None,
                ..Details::default()
            },
        },
    );
    assert_eq!(s.contacts().details(&u).unwrap().mutual_groups.len(), 1);
}

#[test]
fn a_refused_request_keeps_the_code_and_222_makes_friends() {
    let mut s = signed_in();
    let user = UserId::new("7");
    assert!(s.send_friend_request(&user, "Hi").is_some());
    s.apply(ClientEvent::Contacts(ContactsEvent::RequestFailed {
        user: user.clone(),
        code: 221,
    }));
    assert_eq!(s.contacts().request_error(&user), Some(221));
    assert!(!s.contacts().is_busy(&user));
    // A new try clears the line.
    assert!(s.send_friend_request(&user, "Hi").is_some());
    assert_eq!(s.contacts().request_error(&user), None);
    s.apply(ClientEvent::Contacts(ContactsEvent::RequestFailed {
        user: user.clone(),
        code: crate::contacts::NOW_FRIENDS,
    }));
    assert_eq!(s.contacts().request_error(&user), Some(222));
}

#[test]
fn text_with_letters_is_a_username_and_the_request_says_so() {
    let mut s = signed_in();
    let found = s.find_by_phone("minh.chau");
    assert!(matches!(
        found,
        Some(Command::Contacts(ContactsCommand::FindByUsername { .. }))
    ));
    s.apply(ClientEvent::Contacts(ContactsEvent::LookupDone {
        phone: "minh.chau".into(),
        card: Some(PersonCard {
            user: UserId::new("9"),
            name: "Châu".into(),
            avatar_url: None,
            phone: None,
            birthday: None,
            gender: None,
            status: String::new(),
        }),
        relation: Relation::Stranger,
    }));
    assert!(matches!(
        s.send_friend_request(&UserId::new("9"), "Hi"),
        Some(Command::Contacts(ContactsCommand::SendRequest {
            source: RequestSource::Username,
            ..
        }))
    ));
}

#[test]
fn a_dismissed_suggestion_goes() {
    let mut s = signed_in();
    let user = UserId::new("5");
    s.apply(ClientEvent::Contacts(ContactsEvent::SuggestionsLoaded(
        vec![Suggestion {
            user: user.clone(),
            name: "An".into(),
            avatar_url: None,
            src: 3,
            kind: 1,
        }],
    )));
    assert!(matches!(
        s.dismiss_suggestion(&user),
        Some(Command::Contacts(ContactsCommand::DismissSuggestion {
            src: 3,
            kind: 1,
            ..
        }))
    ));
    s.apply(ClientEvent::Contacts(ContactsEvent::SuggestionDismissed {
        user,
    }));
    assert!(s.contacts().suggestions().is_empty());
}

#[test]
fn a_friend_without_a_chat_can_be_labelled() {
    let mut s = signed_in();
    s.apply(ClientEvent::List(
        crate::list_actions::ListEvent::LabelsLoaded {
            labels: vec![crate::Label {
                id: 1,
                text: "Work".into(),
                text_key: String::new(),
                color: "#ff0000".into(),
                offset: 0,
                conversations: Vec::new(),
                emoji: String::new(),
                create_time: 0,
            }],
            version: 1,
        },
    ));
    let conv = direct_conv_id(&UserId::new("7"));
    assert!(s.assign_label(&conv, Some(1)).is_some());
    assert_eq!(s.label_of(&conv).map(|l| l.id), Some(1));
}

#[test]
fn a_passed_birthday_counts_back_across_the_new_year() {
    let b = Birthday::parse("30/12/1990", 0).unwrap();
    assert_eq!(b.days_since(Date::new(2027, 1, 2)), 3);
    assert_eq!(b.days_since(Date::new(2026, 12, 31)), 1);
    assert_eq!(
        b.days_since(Date::new(2026, 12, 30)),
        365,
        "today is upcoming, not past"
    );
}
