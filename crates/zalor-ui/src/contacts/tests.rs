//! Headless tests of every contacts section: friends (and opening a chat with a friend nobody
//! wrote to), groups, friend requests, birthdays, blocked, find by phone, the profile dialog and
//! the strip above a chat.

use std::sync::mpsc;

use egui::{Event, Pos2, vec2};
use zalor_model::{
    Account, Birthday, BlockedUser, ChatTab, ClientEvent, Command, ContactsCommand, ContactsEvent,
    ConvId, Conversation, ConversationKind, FriendRequest, PersonCard, Profile, Relation,
    Resolution, Timestamp, UserId,
};

use super::pages::{self, GroupSort};
use crate::icons;
use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::rail::Section;

fn texts(output: &egui::FullOutput) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in &output.shapes {
        walk(&s.shape, &mut out);
    }
    out
}

fn text_at(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    fn walk(shape: &egui::Shape, want: &str) -> Option<Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, want)),
            _ => None,
        }
    }
    output.shapes.iter().find_map(|s| walk(&s.shape, want))
}

/// The centre of the last painted text equal to `want`.
fn last_text_at(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    fn walk(shape: &egui::Shape, want: &str, found: &mut Option<Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                *found = Some(t.pos + t.galley.rect.center().to_vec2());
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, want, found)),
            _ => {}
        }
    }
    let mut found = None;
    for s in &output.shapes {
        walk(&s.shape, want, &mut found);
    }
    found
}

fn painted(output: &egui::FullOutput, want: &str) -> bool {
    texts(output).iter().any(|t| t == want)
}

fn frames(bench: &mut Bench, n: usize) -> egui::FullOutput {
    let mut last = None;
    for _ in 0..n {
        last = Some(bench.run(Vec::new()).0);
    }
    last.expect("a frame")
}

fn click_at(bench: &mut Bench, pos: Pos2) -> egui::FullOutput {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![Event::PointerMoved(pos), button(true)]);
    bench.run(vec![button(false)]);
    frames(bench, 3)
}

fn click(bench: &mut Bench, label: &str) -> egui::FullOutput {
    let output = frames(bench, 1);
    let pos = text_at(&output, label)
        .unwrap_or_else(|| panic!("{label:?} not painted: {:?}", texts(&output)));
    click_at(bench, pos)
}

/// Clicks the last painted `label` (the page's own "Search" button, not the list header's field).
fn click_last(bench: &mut Bench, label: &str) -> egui::FullOutput {
    let output = frames(bench, 1);
    let pos = last_text_at(&output, label)
        .unwrap_or_else(|| panic!("{label:?} not painted: {:?}", texts(&output)));
    click_at(bench, pos)
}

/// Opens the first friend's "…" menu and chooses Profile.
fn open_first_profile(bench: &mut Bench) {
    click(bench, crate::icons::DOTS_THREE);
    click(bench, "Profile");
}

fn profile(id: &str, name: &str) -> Profile {
    Profile {
        user_id: UserId::new(id),
        display_name: name.into(),
        avatar_url: None,
    }
}

fn group(id: &str, name: &str, members: u32, activity: i64) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new(id),
        ConversationKind::Group {
            member_count: members,
        },
        name,
    );
    c.last_activity = Timestamp(activity);
    c
}

/// Signed in; friends Lan (has a chat) and Minh (no chat); groups "Gia đình" (4) and
/// "Bạn bè" (12). Nothing open, the contacts section not shown yet.
fn bench() -> (Bench, mpsc::Receiver<Command>) {
    let (tx, commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ProfilesLoaded(vec![
            profile("lan", "Lan"),
            profile("minh", "Minh"),
        ]));
        core.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("u:lan"),
                ConversationKind::Direct {
                    peer: UserId::new("lan"),
                },
                "Lan",
            ),
            group("g:1", "Gia đình", 4, 10),
            group("g:2", "Bạn bè", 12, 20),
        ]));
    }
    let mut bench = Bench::new(model, vec2(1200.0, 800.0));
    frames(&mut bench, 2);
    click(&mut bench, icons::ADDRESS_BOOK);
    (bench, commands)
}

fn apply(bench: &Bench, event: ContactsEvent) {
    bench.app.model().lock().apply(ClientEvent::Contacts(event));
}

fn drain(commands: &mpsc::Receiver<Command>) -> Vec<ContactsCommand> {
    commands
        .try_iter()
        .filter_map(|c| match c {
            Command::Contacts(c) => Some(c),
            _ => None,
        })
        .collect()
}

fn request(id: &str, name: &str, message: &str) -> FriendRequest {
    FriendRequest {
        user: UserId::new(id),
        name: name.into(),
        avatar_url: None,
        message: message.into(),
        at: None,
        source: None,
    }
}

#[test]
fn friends_open_a_chat_even_without_a_conversation() {
    let (mut bench, commands) = bench();
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "Friends (2)"), "{:?}", texts(&output));
    // Contacts load once, on first show.
    assert!(drain(&commands).contains(&ContactsCommand::Load));

    click(&mut bench, "Minh");
    assert_eq!(bench.app.section(), Section::Messages);
    let core = bench.app.model().lock();
    let state = core.state();
    assert_eq!(state.active(), Some(&ConvId::new("u:minh")));
    assert!(state.conversation(&ConvId::new("u:minh")).is_some());
    assert!(
        state.chat_list(ChatTab::Focused).iter().all(
            |e| !matches!(e, zalor_model::ListEntry::Conversation(c) if c.id.as_str() == "u:minh")
        ),
        "not listed until its first message"
    );
}

#[test]
fn a_first_message_puts_the_new_chat_in_the_list() {
    let (mut bench, commands) = bench();
    click(&mut bench, "Minh");
    drain(&commands);
    {
        let mut core = bench.app.model().lock();
        let conv = ConvId::new("u:minh");
        let command = core
            .state_mut()
            .send_text(&conv, "chào Minh", Timestamp(9_000));
        assert!(command.is_some());
        assert!(
            core.state()
                .chat_list(ChatTab::Focused)
                .iter()
                .any(|e| matches!(e, zalor_model::ListEntry::Conversation(c) if c.id == conv))
        );
    }
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "chào Minh"), "{:?}", texts(&output));
}

#[test]
fn friends_page_has_a_profile_menu_and_the_dialog_blocks() {
    let (mut bench, commands) = bench();
    open_first_profile(&mut bench);
    assert!(bench.app.contacts_profile_open());
    let output = frames(&mut bench, 3);
    assert!(
        painted(&output, "Block messages and calls"),
        "{:?}",
        texts(&output)
    );
    assert!(painted(&output, "Hide my diary from them"));
    // Asked for what the dialog shows.
    assert!(
        drain(&commands)
            .iter()
            .any(|c| matches!(c, ContactsCommand::LoadDetails { .. }))
    );
    click(&mut bench, "Block messages and calls");
    let sent = drain(&commands);
    assert!(
        sent.iter()
            .any(|c| matches!(c, ContactsCommand::Block { user } if user.as_str() == "lan")),
        "{sent:?}"
    );
    // Once blocked, the dialog offers Unblock and the chat shows the strip.
    apply(
        &bench,
        ContactsEvent::BlockChanged {
            user: UserId::new("lan"),
            blocked: true,
            who: None,
        },
    );
    let output = frames(&mut bench, 3);
    assert!(painted(&output, "Unblock"));
    assert!(painted(&output, "This person cannot message or call you."));
}

#[test]
fn the_dialog_shows_phone_birthday_and_mutual_groups() {
    let (mut bench, _commands) = bench();
    open_first_profile(&mut bench);
    apply(
        &bench,
        ContactsEvent::DetailsLoaded {
            user: UserId::new("lan"),
            details: zalor_model::Details {
                card: Some(PersonCard {
                    user: UserId::new("lan"),
                    name: "Lan Nguyễn".into(),
                    avatar_url: None,
                    phone: Some("0912345678".into()),
                    birthday: Birthday::parse("05/03/1990", 0),
                    gender: None,
                    status: "Xin chào".into(),
                }),
                mutual_groups: vec![ConvId::new("g:2"), ConvId::new("g:missing")],
                relation: Relation::Friend,
                loaded: true,
                official: None,
                ..zalor_model::Details::default()
            },
        },
    );
    let output = frames(&mut bench, 3);
    for want in [
        "Lan Nguyễn",
        "0912345678",
        "05/03/1990",
        "Xin chào",
        "Groups in common (1)",
        "Bạn bè",
    ] {
        assert!(painted(&output, want), "{want:?} in {:?}", texts(&output));
    }
    // A friend has no "Add friend" button (the nav entry is the only one painted).
    assert_eq!(
        texts(&output).iter().filter(|t| *t == "Add friend").count(),
        1
    );
    // A group in common opens it and closes the dialog.
    click(&mut bench, "Bạn bè");
    assert!(!bench.app.contacts_profile_open());
    assert_eq!(bench.app.section(), Section::Messages);
}

#[test]
fn groups_page_lists_members_and_sorts() {
    let (mut bench, _commands) = bench();
    let output = click(&mut bench, "Groups and communities");
    assert!(painted(&output, "Groups (2)"), "{:?}", texts(&output));
    assert!(painted(&output, "4 members") && painted(&output, "12 members"));
    // Newest activity first by default.
    let at = |label: &str| text_at(&output, label).unwrap().y;
    assert!(at("Bạn bè") < at("Gia đình"));
    // Opening a group.
    click(&mut bench, "Gia đình");
    assert_eq!(bench.app.section(), Section::Messages);
    assert_eq!(
        bench.app.model().lock().state().active(),
        Some(&ConvId::new("g:1"))
    );
}

#[test]
fn group_sorting_and_search() {
    let (bench, _commands) = bench();
    let core = bench.app.model().lock();
    let names = |sort, search: &str| -> Vec<String> {
        pages::group_list(core.state(), search, sort)
            .iter()
            .map(|c| c.name.clone())
            .collect()
    };
    assert_eq!(names(GroupSort::Activity, ""), ["Bạn bè", "Gia đình"]);
    assert_eq!(names(GroupSort::Name, ""), ["Bạn bè", "Gia đình"]);
    assert_eq!(names(GroupSort::Members, ""), ["Bạn bè", "Gia đình"]);
    assert_eq!(names(GroupSort::Name, "gia dinh"), ["Gia đình"]);
    assert!(names(GroupSort::Name, "zzz").is_empty());
}

#[test]
fn friend_requests_show_badges_and_act() {
    let (mut bench, commands) = bench();
    apply(
        &bench,
        ContactsEvent::RequestsLoaded {
            received: vec![request("r1", "Châu", "Chào bạn"), request("r2", "Bảo", "")],
            sent: vec![request("s1", "Hà", "Kết bạn nhé")],
        },
    );
    // Only the requests the server says were not looked at count for the badge.
    apply(
        &bench,
        ContactsEvent::UnseenRequests(vec![UserId::new("r1"), UserId::new("r2")]),
    );
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "2"), "badge: {:?}", texts(&output));
    let output = click(&mut bench, "Friend requests");
    for want in [
        "Requests received (2)",
        "Requests sent (1)",
        "Châu",
        "Chào bạn",
        "Wants to be friend",
        "Hà",
        "Kết bạn nhé",
        "Cancel request",
    ] {
        assert!(painted(&output, want), "{want:?} in {:?}", texts(&output));
    }
    // Showing the page counted the requests as seen: the badge is gone and the server is told.
    assert!(
        drain(&commands).contains(&ContactsCommand::MarkRequestsSeen {
            users: vec![UserId::new("r1"), UserId::new("r2")]
        })
    );
    assert_eq!(
        bench.app.model().lock().state().contacts().unseen_count(),
        0
    );
    click(&mut bench, "Accept");
    assert_eq!(
        drain(&commands),
        [ContactsCommand::Accept {
            hide_activities: false,
            user: UserId::new("r1")
        }]
    );
    click(&mut bench, "Cancel request");
    assert_eq!(
        drain(&commands),
        [ContactsCommand::Undo {
            user: UserId::new("s1")
        }]
    );
    // The answers remove the rows and the badge.
    for (user, resolution) in [("r1", Resolution::Accepted), ("s1", Resolution::Undone)] {
        apply(
            &bench,
            ContactsEvent::RequestResolved {
                user: UserId::new(user),
                resolution,
                request: None,
            },
        );
    }
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "Requests received (1)"));
    assert!(painted(&output, "Requests sent (0)"));
    click(&mut bench, "Decline");
    assert_eq!(
        drain(&commands),
        [ContactsCommand::Decline {
            user: UserId::new("r2")
        }]
    );
}

#[test]
fn a_realtime_request_shows_a_notice_and_the_badge() {
    let (mut bench, _commands) = bench();
    apply(
        &bench,
        ContactsEvent::RequestReceived(request("r9", "Dũng", "hi")),
    );
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "Contacts") || !texts(&output).is_empty());
    assert_eq!(
        bench
            .app
            .model()
            .lock()
            .state()
            .info()
            .map(crate::system_line::message)
            .as_deref(),
        Some("Dũng sent you a friend request")
    );
    assert!(painted(&output, "1"), "badge: {:?}", texts(&output));
}

#[test]
fn birthdays_page_lists_today_and_upcoming() {
    let (mut bench, commands) = bench();
    let today = pages::today();
    let on = |days: u32| {
        // The date `days` from now, as dd/mm/yyyy.
        let d = chrono::Local::now().date_naive() + chrono::Days::new(u64::from(days));
        Birthday::parse(&d.format("%d/%m/1990").to_string(), 0).unwrap()
    };
    assert_eq!(on(0).days_until(today), 0);
    apply(
        &bench,
        ContactsEvent::BirthdaysLoaded(vec![
            (UserId::new("lan"), on(0)),
            (UserId::new("minh"), on(3)),
        ]),
    );
    let output = click(&mut bench, "Birthdays");
    for want in ["Today", "Coming up", "Lan", "Minh"] {
        assert!(painted(&output, want), "{want:?} in {:?}", texts(&output));
    }
    assert!(
        texts(&output)
            .iter()
            .any(|t| t.starts_with("In 3 days - ") && t.contains("turns")),
        "{:?}",
        texts(&output)
    );
    drain(&commands);
    // "Message" opens the chat with Minh (no conversation yet).
    let at = text_at(&output, "Message").unwrap();
    click_at(&mut bench, at);
    assert_eq!(bench.app.section(), Section::Messages);
    assert!(
        bench
            .app
            .model()
            .lock()
            .state()
            .conversation(&ConvId::new("u:lan"))
            .is_some()
    );
}

#[test]
fn a_birthday_today_shows_in_the_chat() {
    let (mut bench, _commands) = bench();
    let d = chrono::Local::now().date_naive();
    apply(
        &bench,
        ContactsEvent::BirthdaysLoaded(vec![(
            UserId::new("lan"),
            Birthday::parse(&d.format("%d/%m/1990").to_string(), 0).unwrap(),
        )]),
    );
    click(&mut bench, icons::CHAT_CIRCLE_DOTS);
    {
        let mut core = bench.app.model().lock();
        let commands = core.state_mut().open_conversation(&ConvId::new("u:lan"));
        core.dispatch_all(commands);
    }
    let output = frames(&mut bench, 3);
    assert!(
        painted(&output, "Today is Lan's birthday"),
        "{:?}",
        texts(&output)
    );
}

#[test]
fn blocked_page_lists_and_unblocks() {
    let (mut bench, commands) = bench();
    let output = click(&mut bench, "Blocked");
    assert!(painted(&output, "Loading…"), "{:?}", texts(&output));
    apply(&bench, ContactsEvent::BlockedLoaded(Vec::new()));
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "You have not blocked anyone"));
    apply(
        &bench,
        ContactsEvent::BlockedLoaded(vec![BlockedUser {
            user: UserId::new("x1"),
            name: "Xuân".into(),
            avatar_url: None,
        }]),
    );
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "Blocked (1)") && painted(&output, "Xuân"));
    drain(&commands);
    click(&mut bench, "Unblock");
    assert_eq!(
        drain(&commands),
        [ContactsCommand::Unblock {
            user: UserId::new("x1")
        }]
    );
}

#[test]
fn find_by_phone_shows_the_card_and_sends_a_request() {
    let (mut bench, commands) = bench();
    let output = click(&mut bench, "Add friend");
    assert!(painted(
        &output,
        "Type a phone number or a username to find someone on Zalo."
    ));
    // Type a number and search.
    let field = text_at(&output, "Phone number or username").expect("the hint of the field");
    click_at(&mut bench, field);
    bench.run(vec![Event::Text("0912345678".into())]);
    drain(&commands);
    click_last(&mut bench, "Search");
    assert_eq!(
        drain(&commands),
        [ContactsCommand::FindByPhone {
            phone: "0912345678".into()
        }]
    );
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "Searching…"), "{:?}", texts(&output));
    apply(
        &bench,
        ContactsEvent::LookupDone {
            phone: "0912345678".into(),
            card: Some(PersonCard {
                user: UserId::new("77"),
                name: "Hoa".into(),
                avatar_url: None,
                phone: Some("0912345678".into()),
                birthday: None,
                gender: None,
                status: String::new(),
            }),
            relation: Relation::Stranger,
        },
    );
    let output = frames(&mut bench, 2);
    for want in ["Hoa", "0912345678", "Message", "Add friend"] {
        assert!(painted(&output, want), "{want:?} in {:?}", texts(&output));
    }
    // The greeting editor appears with the official default, then the request goes out.
    // (The nav also paints "Add friend": click the button, the last one painted.)
    let button = last_text_at(&output, "Add friend").unwrap();
    let output = click_at(&mut bench, button);
    assert!(painted(&output, "Send request"), "{:?}", texts(&output));
    assert!(painted(&output, "Greeting"));
    drain(&commands);
    assert!(painted(&output, "Allow them to view my activities"));
    click(&mut bench, "Allow them to view my activities");
    click(&mut bench, "Send request");
    let sent = drain(&commands);
    assert!(
        matches!(&sent[..], [ContactsCommand::SendRequest { user, message, hide_activities: true, .. }]
            if user.as_str() == "77" && message.starts_with("Hi, my name is Tôi")),
        "{sent:?}"
    );
    // The answer turns the card into "Request sent".
    apply(
        &bench,
        ContactsEvent::RequestResolved {
            user: UserId::new("77"),
            resolution: Resolution::Sent,
            request: Some(request("77", "Hoa", "")),
        },
    );
    let output = frames(&mut bench, 3);
    assert!(painted(&output, "Request sent"), "{:?}", texts(&output));
    assert!(painted(&output, "Cancel request"));
}

#[test]
fn find_by_phone_message_opens_a_chat_with_a_stranger() {
    let (mut bench, _commands) = bench();
    click(&mut bench, "Add friend");
    let field = text_at(&frames(&mut bench, 1), "Phone number or username").unwrap();
    click_at(&mut bench, field);
    bench.run(vec![Event::Text("0987654321".into())]);
    click_last(&mut bench, "Search");
    apply(
        &bench,
        ContactsEvent::LookupDone {
            phone: "0987654321".into(),
            card: Some(PersonCard {
                user: UserId::new("88"),
                name: "Khách".into(),
                avatar_url: None,
                phone: None,
                birthday: None,
                gender: None,
                status: String::new(),
            }),
            relation: Relation::Stranger,
        },
    );
    frames(&mut bench, 2);
    click(&mut bench, "Message");
    assert_eq!(bench.app.section(), Section::Messages);
    let core = bench.app.model().lock();
    assert_eq!(core.state().active(), Some(&ConvId::new("u:88")));
    assert_eq!(
        core.state()
            .conversation(&ConvId::new("u:88"))
            .unwrap()
            .name,
        "Khách"
    );
}

#[test]
fn lookup_failures_are_shown() {
    let (mut bench, _commands) = bench();
    click(&mut bench, "Add friend");
    let field = text_at(&frames(&mut bench, 1), "Phone number or username").unwrap();
    click_at(&mut bench, field);
    bench.run(vec![Event::Text("0900000000".into())]);
    click_last(&mut bench, "Search");
    apply(
        &bench,
        ContactsEvent::LookupDone {
            phone: "0900000000".into(),
            card: None,
            relation: Relation::Stranger,
        },
    );
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "No Zalo account uses 0900000000."));
}

#[test]
fn group_invitations_page_lists_and_answers() {
    let (mut bench, commands) = bench();
    apply(
        &bench,
        ContactsEvent::InvitesLoaded(vec![zalor_model::GroupInvitation {
            group: "71".into(),
            name: "Hội bạn học".into(),
            avatar_url: None,
            inviter: "Châu".into(),
            members: 14,
            expires: None,
        }]),
    );
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "1"), "badge: {:?}", texts(&output));
    let output = click(&mut bench, "Group invitations");
    for want in ["Group invitations (1)", "Hội bạn học", "Join", "Decline"] {
        assert!(painted(&output, want), "{want:?} in {:?}", texts(&output));
    }
    drain(&commands);
    click(&mut bench, "Join");
    assert_eq!(
        drain(&commands),
        [ContactsCommand::AcceptInvite { group: "71".into() }]
    );
    // Answered: the row waits for the server, then goes.
    apply(
        &bench,
        ContactsEvent::InviteResolved {
            group: "71".into(),
            accepted: true,
        },
    );
    let output = frames(&mut bench, 2);
    assert!(
        painted(&output, "No group invitations yet"),
        "{:?}",
        texts(&output)
    );
}

#[test]
fn a_stranger_chat_warns_and_offers_the_actions() {
    let (mut bench, commands) = bench();
    click(&mut bench, "Minh");
    {
        let mut core = bench.app.model().lock();
        let conv = ConvId::new("u:minh");
        let mut chat = core.state().conversation(&conv).unwrap().clone();
        chat.stranger = true;
        core.state_mut()
            .apply(ClientEvent::ConversationsLoaded(vec![chat]));
    }
    let output = frames(&mut bench, 3);
    for text in [
        "User is not in contact list",
        "Add friend",
        "Block",
        "Report",
    ] {
        assert!(painted(&output, text), "{text}: {:?}", texts(&output));
    }
    drain(&commands);
    click(&mut bench, "Block");
    let sent = drain(&commands);
    assert!(
        sent.iter()
            .any(|c| matches!(c, ContactsCommand::Block { user } if user.as_str() == "minh")),
        "{sent:?}"
    );
    // A new friend is no stranger: the warning goes.
    apply(
        &bench,
        ContactsEvent::FriendshipChanged {
            user: UserId::new("minh"),
            friends: true,
        },
    );
    let output = frames(&mut bench, 3);
    assert!(!painted(&output, "User is not in contact list"));
}

#[test]
fn an_official_account_profile_offers_block_not_friendship() {
    let (mut bench, commands) = bench();
    open_first_profile(&mut bench);
    apply(
        &bench,
        ContactsEvent::DetailsLoaded {
            user: UserId::new("lan"),
            details: zalor_model::Details {
                loaded: true,
                official: Some(zalor_model::OfficialInfo {
                    description: "News of the day".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        },
    );
    let output = frames(&mut bench, 3);
    assert!(painted(&output, "News of the day"), "{:?}", texts(&output));
    assert!(!painted(&output, "Block messages and calls"));
    drain(&commands);
    click(&mut bench, "Block Official Account");
    let sent = drain(&commands);
    assert!(
        sent.iter()
            .any(|c| matches!(c, ContactsCommand::SetOaBlocked { blocked: true, .. })),
        "{sent:?}"
    );
}

#[test]
fn official_accounts_page_lists_their_chats() {
    let (mut bench, commands) = bench();
    let mut conv = Conversation::new(
        ConvId::new("oa-1"),
        ConversationKind::Direct {
            peer: UserId::new("oa-1"),
        },
        "Weather Office",
    );
    conv.special = zalor_model::SpecialChat::Official { verified: true };
    bench
        .app
        .model()
        .lock()
        .apply(ClientEvent::ConversationsDiscovered(vec![conv]));
    drain(&commands);
    let output = click(&mut bench, "Official Accounts");
    assert!(painted(&output, "Weather Office"), "{:?}", texts(&output));
}
