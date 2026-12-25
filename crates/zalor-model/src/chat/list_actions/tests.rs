//! The chat list's actions, labels, mention marker and search on the model.

use crate::list_actions::SearchScope;
use crate::search::{Query, search};
use crate::*;

fn me() -> UserId {
    UserId::new("me")
}

fn conv(id: &str) -> ConvId {
    ConvId::new(id)
}

fn direct(id: &str, peer: &str, name: &str, activity: i64) -> Conversation {
    let mut c = Conversation::new(
        conv(id),
        ConversationKind::Direct {
            peer: UserId::new(peer),
        },
        name,
    );
    c.last_activity = Timestamp(activity);
    c
}

fn group(id: &str, name: &str, activity: i64) -> Conversation {
    let mut c = Conversation::new(conv(id), ConversationKind::Group { member_count: 3 }, name);
    c.last_activity = Timestamp(activity);
    c
}

fn text(server: &str, sender: &str, ts: i64, text: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(ts),
        body: MessageBody::Text(text.into()),
        reactions: Reactions::default(),
    }
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![
        direct("a", "alice", "Nguyễn Thị Ánh", 100),
        direct("b", "bob", "Bob", 200),
        group("g", "Nhóm Gia Đình", 300),
    ]));
    s
}

fn ticket(c: Option<Command>) -> u64 {
    match c {
        Some(Command::List(
            ListCommand::Pin { ticket, .. }
            | ListCommand::MarkUnread { ticket, .. }
            | ListCommand::Archive { ticket, .. }
            | ListCommand::Hide { ticket, .. }
            | ListCommand::Delete { ticket, .. }
            | ListCommand::SaveLabels { ticket, .. },
        )) => ticket,
        other => panic!("not a list command: {other:?}"),
    }
}

fn settle(s: &mut State, ticket: u64, error: Option<&str>) {
    s.apply(ClientEvent::List(ListEvent::Settled {
        ticket,
        error: error.map(str::to_owned),
    }));
}

fn ids(s: &State, tab: ChatTab) -> Vec<String> {
    s.chat_list(tab)
        .into_iter()
        .filter_map(|e| match e {
            ListEntry::Conversation(c) => Some(c.id.as_str().to_owned()),
            ListEntry::Strangers { .. } | ListEntry::MediaBox { .. } => None,
        })
        .collect()
}

// ---- pin ------------------------------------------------------------------------------------

#[test]
fn pin_moves_to_the_top_and_rolls_back_on_error() {
    let mut s = state();
    assert_eq!(ids(&s, ChatTab::Focused), ["g", "b", "a"]);
    let t = ticket(s.pin_conversation(&conv("a"), true, Timestamp(1_000)));
    assert_eq!(ids(&s, ChatTab::Focused), ["a", "g", "b"]);
    assert!(s.conversation(&conv("a")).unwrap().is_pinned());
    settle(&mut s, t, Some("no network"));
    assert_eq!(ids(&s, ChatTab::Focused), ["g", "b", "a"]);
    assert_eq!(
        s.last_error().and_then(|t| t.lines().next()),
        Some("no network")
    );
}

#[test]
fn pin_is_kept_on_success_and_a_second_pin_goes_above() {
    let mut s = state();
    let t = ticket(s.pin_conversation(&conv("a"), true, Timestamp(1_000)));
    settle(&mut s, t, None);
    // The clock did not move: the new pin still sorts above the older one.
    s.pin_conversation(&conv("b"), true, Timestamp(1_000));
    assert_eq!(ids(&s, ChatTab::Focused), ["b", "a", "g"]);
    assert!(
        s.pin_conversation(&conv("b"), true, Timestamp(2_000))
            .is_none()
    );
    let t = ticket(s.pin_conversation(&conv("b"), false, Timestamp(2_000)));
    assert_eq!(ids(&s, ChatTab::Focused), ["a", "g", "b"]);
    settle(&mut s, t, Some("x"));
    assert_eq!(ids(&s, ChatTab::Focused), ["b", "a", "g"]);
}

#[test]
fn pins_from_another_device_apply() {
    let mut s = state();
    s.apply(ClientEvent::List(ListEvent::PinsChanged {
        convs: vec![conv("a")],
        pinned: true,
        at: Timestamp(500),
    }));
    assert_eq!(ids(&s, ChatTab::Focused)[0], "a");
    s.apply(ClientEvent::List(ListEvent::PinsChanged {
        convs: vec![conv("a"), conv("zzz")],
        pinned: false,
        at: Timestamp(600),
    }));
    assert_eq!(ids(&s, ChatTab::Focused), ["g", "b", "a"]);
}

// ---- mark unread ----------------------------------------------------------------------------

#[test]
fn mark_unread_and_read() {
    let mut s = state();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("b"),
        message: text("m1", "bob", 210, "hi"),
    });
    let Some(Command::List(ListCommand::MarkUnread { last, .. })) = s.mark_unread(&conv("a"), true)
    else {
        panic!("expected a mark");
    };
    assert_eq!(last, None, "nothing loaded for a, so no last message");
    assert!(s.conversation(&conv("a")).unwrap().marked_unread);
    assert!(s.mark_unread(&conv("a"), true).is_none());

    // The last loaded message is named.
    let Some(Command::List(ListCommand::MarkUnread { last, .. })) =
        s.mark_unread(&conv("b"), false)
    else {
        panic!("b has an unread message");
    };
    let last = last.unwrap();
    assert_eq!(last.global_msg_id, "m1");
    assert_eq!(last.sender, UserId::new("bob"));
    assert_eq!(s.conversation(&conv("b")).unwrap().unread, 0);
}

#[test]
fn mark_unread_rolls_back() {
    let mut s = state();
    let t = ticket(s.mark_unread(&conv("a"), true));
    settle(&mut s, t, Some("e"));
    assert!(!s.conversation(&conv("a")).unwrap().marked_unread);
}

#[test]
fn unread_marks_from_elsewhere_replace_the_set() {
    let mut s = state();
    s.mark_unread(&conv("a"), true);
    s.apply(ClientEvent::List(ListEvent::UnreadMarksSet(vec![conv(
        "b",
    )])));
    assert!(!s.conversation(&conv("a")).unwrap().marked_unread);
    assert!(s.conversation(&conv("b")).unwrap().marked_unread);
}

// ---- archive, hide, delete ------------------------------------------------------------------

#[test]
fn archive_moves_between_tabs() {
    let mut s = state();
    let t = ticket(s.archive_conversation(&conv("b"), true));
    assert_eq!(ids(&s, ChatTab::Other), ["b"]);
    assert_eq!(ids(&s, ChatTab::Focused), ["g", "a"]);
    settle(&mut s, t, Some("e"));
    assert!(ids(&s, ChatTab::Other).is_empty());
    assert!(s.archive_conversation(&conv("b"), false).is_none());

    s.apply(ClientEvent::List(ListEvent::ArchivedSet(vec![conv("a")])));
    assert_eq!(ids(&s, ChatTab::Other), ["a"]);
    s.apply(ClientEvent::List(ListEvent::ArchivedSet(vec![])));
    assert!(ids(&s, ChatTab::Other).is_empty());
}

#[test]
fn without_the_split_focused_is_the_whole_list() {
    let mut s = state();
    s.archive_conversation(&conv("b"), true);
    s.apply(ClientEvent::Privacy(crate::PrivacyEvent::Loaded(vec![(
        crate::PrivacyKey::ArchivedChatStatus,
        0,
    )])));
    assert_eq!(ids(&s, ChatTab::Focused), ["g", "b", "a"]);
    assert!(ids(&s, ChatTab::Other).is_empty());
}

#[test]
fn hide_removes_from_the_list_and_search() {
    let mut s = state();
    s.open_conversation(&conv("b"));
    let t = ticket(s.hide_conversation(&conv("b"), true));
    assert_eq!(ids(&s, ChatTab::Focused), ["g", "a"]);
    assert_eq!(s.active(), None);
    assert!(search(&s, "bob").is_empty());
    settle(&mut s, t, Some("e"));
    assert_eq!(ids(&s, ChatTab::Focused), ["g", "b", "a"]);

    s.apply(ClientEvent::List(ListEvent::HiddenChanged {
        hide: vec![conv("a")],
        unhide: vec![],
    }));
    assert!(s.is_hidden(&conv("a")));
    s.apply(ClientEvent::List(ListEvent::HiddenSet(vec![])));
    assert!(!s.is_hidden(&conv("a")));
}

#[test]
fn delete_removes_and_restores_with_its_messages() {
    let mut s = state();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("b"),
        message: text("m1", "bob", 210, "hi"),
    });
    s.open_conversation(&conv("b"));
    let cmd = s.delete_conversation(&conv("b"));
    let Some(Command::List(ListCommand::Delete { last, .. })) = &cmd else {
        panic!("expected a delete");
    };
    assert_eq!(last.as_ref().unwrap().global_msg_id, "m1");
    assert!(s.conversation(&conv("b")).is_none());
    assert!(s.messages(&conv("b")).is_none());
    assert_eq!(s.active(), None);
    settle(&mut s, ticket(cmd), Some("e"));
    assert!(s.conversation(&conv("b")).is_some());
    assert_eq!(s.messages(&conv("b")).unwrap().len(), 1);
    assert_eq!(s.active(), Some(&conv("b")));
    assert_eq!(ids(&s, ChatTab::Focused), ["g", "b", "a"]);
}

// ---- labels ---------------------------------------------------------------------------------

fn with_labels() -> State {
    let mut s = state();
    s.apply(ClientEvent::List(ListEvent::LabelsLoaded {
        labels: vec![
            Label {
                id: 1,
                text: "Work".into(),
                color: "#E55039".into(),
                offset: 0,
                ..Label::default()
            },
            Label {
                id: 2,
                text_key: "STR_LABEL_TODO".into(),
                color: "#0068FF".into(),
                offset: 1,
                ..Label::default()
            },
        ],
        version: 7,
    }));
    s
}

#[test]
fn labels_load_sorted_and_name_builtins() {
    let s = with_labels();
    assert_eq!(s.labels().len(), 2);
    assert_eq!(s.labels()[0].display_name(), "Work");
    assert_eq!(s.labels()[1].display_name(), "Reply later");
}

#[test]
fn assigning_a_label_moves_the_conversation() {
    let mut s = with_labels();
    let cmd = s.assign_label(&conv("a"), Some(1));
    let Some(Command::List(ListCommand::SaveLabels {
        labels, version, ..
    })) = &cmd
    else {
        panic!("expected a save");
    };
    assert_eq!(*version, 7);
    assert_eq!(labels[0].conversations, [conv("a")]);
    assert_eq!(s.label_of(&conv("a")).unwrap().id, 1);

    s.assign_label(&conv("a"), Some(2));
    assert_eq!(s.label_of(&conv("a")).unwrap().id, 2);
    assert!(s.labels()[0].conversations.is_empty());

    assert!(s.assign_label(&conv("a"), Some(2)).is_none(), "no change");
    assert!(
        s.assign_label(&conv("a"), Some(99)).is_none(),
        "no such label"
    );
    s.assign_label(&conv("a"), None);
    assert!(s.label_of(&conv("a")).is_none());
}

#[test]
fn label_saves_roll_back_or_take_the_new_version() {
    let mut s = with_labels();
    let t = ticket(s.assign_label(&conv("a"), Some(1)));
    settle(&mut s, t, Some("e"));
    assert!(s.label_of(&conv("a")).is_none());

    let t = ticket(s.assign_label(&conv("a"), Some(1)));
    s.apply(ClientEvent::List(ListEvent::LabelsSaved {
        ticket: t,
        version: 8,
    }));
    assert!(s.label_of(&conv("a")).is_some());
    let Some(Command::List(ListCommand::SaveLabels { version, .. })) =
        s.assign_label(&conv("b"), Some(1))
    else {
        panic!();
    };
    assert_eq!(version, 8);
}

#[test]
fn a_reload_does_not_clobber_a_save_in_flight() {
    let mut s = with_labels();
    s.assign_label(&conv("a"), Some(1));
    s.apply(ClientEvent::List(ListEvent::LabelsLoaded {
        labels: vec![],
        version: 7,
    }));
    assert_eq!(s.labels().len(), 2);
}

#[test]
fn label_management() {
    let mut s = with_labels();
    let Some(Command::List(ListCommand::SaveLabels { labels, .. })) =
        s.create_label("  Family ", "", Timestamp(5))
    else {
        panic!();
    };
    assert_eq!(labels.len(), 3);
    assert_eq!(labels[2].id, 3);
    assert_eq!(labels[2].text, "Family");
    assert!(!labels[2].color.is_empty());
    assert!(s.create_label("  ", "", Timestamp(5)).is_none());

    s.edit_label(3, Some("Relatives"), Some("#27AE60")).unwrap();
    assert_eq!(s.labels()[2].text, "Relatives");
    assert_eq!(s.labels()[2].color, "#27AE60");
    assert!(s.edit_label(3, Some("Relatives"), None).is_none());

    s.assign_label(&conv("g"), Some(3));
    s.delete_label(3).unwrap();
    assert!(s.label_of(&conv("g")).is_none());
    assert_eq!(s.labels().len(), 2);
    assert!(s.delete_label(3).is_none());
}

// ---- mention marker -------------------------------------------------------------------------

fn mention_message(server: &str, mentions: Vec<Mention>) -> IncomingMessage {
    let mut m = text(server, "lan", 400, "@x hi");
    m.body = MessageBody::RichText(RichText {
        text: "@x hi".into(),
        mentions,
        ..RichText::default()
    });
    m
}

fn mention(uid: &str, kind: MentionKind) -> Mention {
    Mention {
        uid: uid.into(),
        pos: 0,
        len: 2,
        kind,
    }
}

#[test]
fn a_mention_of_me_marks_the_group_until_it_is_read() {
    let mut s = state();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("g"),
        message: mention_message("m1", vec![mention("someone", MentionKind::User)]),
    });
    assert!(!s.has_mention(&conv("g")), "someone else was mentioned");
    s.apply(ClientEvent::MessageReceived {
        conv: conv("g"),
        message: mention_message("m2", vec![mention("me", MentionKind::User)]),
    });
    assert!(s.has_mention(&conv("g")));
    s.open_conversation(&conv("g"));
    assert!(!s.has_mention(&conv("g")));
}

#[test]
fn at_all_marks_too_and_a_read_elsewhere_clears() {
    let mut s = state();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("g"),
        message: mention_message("m1", vec![mention(Mention::ALL_UID, MentionKind::All)]),
    });
    assert!(s.has_mention(&conv("g")));
    s.apply(ClientEvent::UnreadCleared { conv: conv("g") });
    assert!(!s.has_mention(&conv("g")));
}

#[test]
fn no_marker_when_reading_or_for_my_own_or_old_messages() {
    let mut s = state();
    s.open_conversation(&conv("g"));
    s.apply(ClientEvent::MessageReceived {
        conv: conv("g"),
        message: mention_message("m1", vec![mention("me", MentionKind::User)]),
    });
    assert!(!s.has_mention(&conv("g")), "the conversation is open");
    s.close_conversation();

    let mut own = mention_message("m2", vec![mention("me", MentionKind::User)]);
    own.sender = me();
    s.apply(ClientEvent::MessageReceived {
        conv: conv("g"),
        message: own,
    });
    assert!(!s.has_mention(&conv("g")));

    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("g"),
        messages: vec![mention_message(
            "m3",
            vec![mention("me", MentionKind::User)],
        )],
        has_older: false,
    });
    assert!(!s.has_mention(&conv("g")), "history is not news");
}

// ---- sending / failed -----------------------------------------------------------------------

#[test]
fn the_row_knows_when_the_last_message_is_sending_or_failed() {
    let mut s = state();
    assert_eq!(s.send_state(&conv("a")), None);
    let Some(Command::SendText { local_id, .. }) =
        s.send_text(&conv("a"), "hello", Timestamp(1_000))
    else {
        panic!("expected a send");
    };
    assert_eq!(s.send_state(&conv("a")), Some(SendState::Sending));
    s.apply(ClientEvent::SendFailed {
        conv: conv("a"),
        local_id,
        reason: "offline".into(),
    });
    assert_eq!(s.send_state(&conv("a")), Some(SendState::Failed));
    s.apply(ClientEvent::SendAcked {
        conv: conv("a"),
        local_id,
        server_id: MsgId::new("srv"),
        ts: Timestamp(1_001),
    });
    assert_eq!(s.send_state(&conv("a")), None);
    // Someone else's message after mine: nothing to show.
    s.apply(ClientEvent::MessageReceived {
        conv: conv("a"),
        message: text("m9", "alice", 2_000, "ok"),
    });
    assert_eq!(s.send_state(&conv("a")), None);
}

// ---- search ---------------------------------------------------------------------------------

#[test]
fn queries_fold_accents_and_case() {
    let q = Query::new("  NGUYEN thi ").unwrap();
    assert!(q.score("Nguyễn Thị Ánh").is_some());
    assert!(Query::new("   ").is_none());
    let q = Query::new("anh").unwrap();
    assert!(q.score("Nguyễn Thị Ánh").is_some());
    assert!(q.score("Bình").is_none());
}

#[test]
fn ranking_prefers_exact_then_prefix_then_word_then_inside() {
    let q = Query::new("an").unwrap();
    let exact = q.score("An").unwrap();
    let prefix = q.score("Anh Tuấn").unwrap();
    let word = q.score("Trần Văn An Khang").unwrap();
    let inside = q.score("Hoàng").unwrap();
    assert!(
        exact > prefix && prefix > word && word > inside,
        "{exact} {prefix} {word} {inside}"
    );
    assert_eq!(q.score("Bob"), None);
}

#[test]
fn highlight_ranges_cover_the_accented_original() {
    let q = Query::new("viet").unwrap();
    let text = "Tiếng Việt rất hay";
    let ranges = q.ranges(text);
    assert_eq!(ranges.len(), 1);
    assert_eq!(&text[ranges[0].clone()], "Việt");

    // Decomposed (NFD) input: the combining marks stay inside the range.
    let nfd = "Vie\u{0302}\u{0323}t xin";
    let ranges = Query::new("viet").unwrap().ranges(nfd);
    assert_eq!(&nfd[ranges[0].clone()], "Vie\u{0302}\u{0323}t");

    // Two words, one range each; touching matches merge.
    let ranges = Query::new("a n").unwrap().ranges("an");
    assert_eq!(ranges, vec![0..2]);
}

#[test]
fn search_groups_contacts_groups_and_messages() {
    let mut s = state();
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("carol"),
        display_name: "Cẩm Anh".into(),
        avatar_url: None,
    }]));
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("g"),
        messages: vec![
            text("m1", "alice", 10, "Họp gia đình tối nay"),
            text("m2", "bob", 20, "gia đình mình đi chơi"),
            text("m3", "bob", 30, "không liên quan"),
        ],
        has_older: false,
    });
    let r = search(&s, "gia dinh");
    assert!(r.contacts.is_empty());
    assert_eq!(r.groups.len(), 1);
    assert_eq!(r.groups[0].name, "Nhóm Gia Đình");
    assert_eq!(r.groups[0].conv, Some(conv("g")));
    assert_eq!(r.messages.len(), 2);
    // "gia đình mình ..." starts with the query, the other has it inside: the prefix first.
    assert_eq!(r.messages[0].msg, MsgId::new("m2"));
    assert_eq!(r.messages[0].conv, conv("g"));
    assert_eq!(r.messages[0].conv_name, "Nhóm Gia Đình");
    let h = &r.messages[0];
    assert_eq!(&h.snippet[h.ranges[0].clone()], "gia đình");

    // A person: by profile, linked to the conversation when there is one.
    let r = search(&s, "anh");
    let names: Vec<&str> = r.contacts.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Cẩm Anh", "Nguyễn Thị Ánh"]);
    assert!(r.contacts.iter().any(|c| c.conv == Some(conv("a"))));
    assert!(
        r.contacts
            .iter()
            .any(|c| c.name == "Cẩm Anh" && c.conv.is_none())
    );
    assert!(r.groups.iter().all(|g| g.user.is_none()));

    // A contact with no chat opens a local one with `open_direct`, as the contacts pages do.
    let carol = r.contacts.iter().find(|c| c.conv.is_none()).unwrap();
    assert_eq!(carol.user, Some(UserId::new("carol")));
    let (opened, _) = s
        .open_direct(carol.user.as_ref().unwrap(), Some(&carol.name), None)
        .expect("a local chat");
    assert_eq!(s.active(), Some(&opened));
    assert_eq!(s.conversation(&opened).unwrap().name, "Cẩm Anh");
}

#[test]
fn search_filters_narrow_messages_by_sender_and_date_before_the_cap() {
    use crate::search::search_filtered;
    use crate::search_filter::Filter;
    let mut s = state();
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("g"),
        messages: vec![
            text("m1", "alice", 10, "họp gia đình"),
            text("m2", "bob", 20, "gia đình mình"),
            text("m3", "bob", 30, "gia đình nữa"),
        ],
        has_older: false,
    });
    let ids = |f: &Filter| -> Vec<String> {
        let mut v: Vec<String> = search_filtered(&s, "gia dinh", f)
            .messages
            .iter()
            .map(|m| m.msg.as_str().to_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(ids(&Filter::default()), ["m1", "m2", "m3"]);
    let by_bob = Filter {
        sender: Some(UserId::new("bob")),
        ..Filter::default()
    };
    assert_eq!(ids(&by_bob), ["m2", "m3"]);
    let window = Filter {
        sender: Some(UserId::new("bob")),
        to: Some(Timestamp(25)),
        ..Filter::default()
    };
    assert_eq!(ids(&window), ["m2"]);
    // The in-chat search takes the same filter.
    let uids = s.search_filtered(&conv("g"), "gia dinh", &window);
    assert_eq!(uids.len(), 1);
    // A type filter hides messages that are not files.
    let pdf = Filter {
        file_type: Some(crate::search_filter::FileType::Pdf),
        ..Filter::default()
    };
    assert!(ids(&pdf).is_empty());
}

#[test]
fn stored_hits_join_the_results_without_duplicates() {
    let mut s = state();
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("a"),
        messages: vec![text("m1", "alice", 10, "báo cáo tháng")],
        has_older: false,
    });
    s.apply(ClientEvent::List(ListEvent::StoredHits {
        query: "bao cao".into(),
        hits: vec![
            StoredHit {
                expires: 0,
                conv: conv("a"),
                message: text("m1", "alice", 10, "báo cáo tháng"),
            },
            StoredHit {
                expires: 0,
                conv: conv("b"),
                message: text("old", "bob", 5, "Báo cáo cũ"),
            },
        ],
        scope: SearchScope::default(),
    }));
    let r = search(&s, "bao cao");
    let ids: Vec<&str> = r.messages.iter().map(|m| m.msg.as_str()).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&"m1") && ids.contains(&"old"));
    // Hits for another query are not mixed in.
    assert_eq!(search(&s, "bao").messages.len(), 1);
    assert!(
        s.search_stored("  ", &crate::search_filter::Filter::default())
            .is_none()
    );
    assert!(matches!(
        s.search_stored("bao cao", &crate::search_filter::Filter::default()),
        Some(Command::List(ListCommand::SearchStored { .. }))
    ));
}

#[test]
fn mentioned_since_looks_back_over_loaded_messages() {
    let mut s = state();
    // A message of the history, not live: no row marker, but the filter finds it.
    s.apply(ClientEvent::HistoryLoaded {
        conv: conv("g"),
        messages: vec![mention_message(
            "m1",
            vec![mention("me", MentionKind::User)],
        )],
        has_older: false,
    });
    assert!(!s.has_mention(&conv("g")));
    let ts = s.messages(&conv("g")).unwrap().last().unwrap().ts;
    assert!(s.mentioned_since(&conv("g"), ts));
    assert!(!s.mentioned_since(&conv("g"), Timestamp(ts.millis() + 1)));
}

#[test]
fn search_counts_hits_per_conversation_and_narrows_to_one() {
    use crate::search::search_filtered;
    use crate::search_filter::Filter;

    let mut s = state();
    for (c, ids) in [("a", ["m1", "m2"].as_slice()), ("g", &["m3"])] {
        s.apply(ClientEvent::HistoryLoaded {
            conv: conv(c),
            messages: ids
                .iter()
                .map(|id| text(id, "alice", 10, "báo cáo"))
                .collect(),
            has_older: false,
        });
    }
    let all = search_filtered(&s, "bao cao", &Filter::default());
    let counts: Vec<usize> = all.per_conv.iter().map(|c| c.count).collect();
    assert_eq!(counts, [2, 1]);
    let one = Filter {
        conv: Some(conv("g")),
        ..Filter::default()
    };
    let narrowed = search_filtered(&s, "bao cao", &one);
    assert_eq!(narrowed.messages.len(), 1);
    assert_eq!(narrowed.per_conv.len(), 1);
}
