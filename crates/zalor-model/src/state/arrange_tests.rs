use super::*;
use crate::domain::{Account, ConversationKind, IncomingMessage, MessageBody, Preview};
use crate::event::ClientEvent;
use crate::ids::UserId;
use crate::organizer::arrange::{Folder, Slot};
use crate::{ChatTab, ListEntry};

fn signed_in() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(
        [("u:a", 30, false), ("g:b", 20, true), ("u:c", 10, false)]
            .map(|(id, ts, group)| {
                let kind = if group {
                    ConversationKind::Group { member_count: 3 }
                } else {
                    ConversationKind::Direct {
                        peer: UserId::new(id),
                    }
                };
                let mut c = Conversation::new(ConvId::new(id), kind, id);
                c.last_activity = Timestamp(ts);
                c.unread = 1;
                c.last_message = Some(Preview {
                    sender: UserId::new(if id == "u:c" { "me" } else { "x" }),
                    text: "hi".into(),
                    ts: Timestamp(ts),
                });
                c
            })
            .to_vec(),
    ));
    s
}

fn listed(s: &State) -> Vec<String> {
    s.chat_list(ChatTab::Focused)
        .into_iter()
        .filter_map(|e| match e {
            ListEntry::Conversation(c) => Some(c.id.as_str().to_owned()),
            _ => None,
        })
        .collect()
}

fn receive(s: &mut State, conv: &str, ts: i64) {
    s.apply(ClientEvent::MessageReceived {
        conv: ConvId::new(conv),
        message: IncomingMessage {
            server_id: MsgId::new(format!("{conv}-{ts}")),
            local_id: None,
            sender: UserId::new("x"),
            ts: Timestamp(ts),
            body: MessageBody::Text("new".into()),
            reactions: crate::reactions::Reactions::default(),
        },
    });
}

#[test]
fn an_archived_chat_leaves_list_and_counts_and_a_message_brings_it_back() {
    let mut s = signed_in();
    let a = ConvId::new("u:a");
    assert!(s.set_archived(&a, true));
    assert_eq!(listed(&s), ["g:b", "u:c"]);
    assert_eq!(s.total_unread(), 2);
    receive(&mut s, "u:a", 40);
    assert!(!s.is_archived(&a));
    assert_eq!(listed(&s), ["u:a", "g:b", "u:c"]);
}

#[test]
fn an_archive_that_stays_is_not_woken_and_the_choice_reaches_those_archived_now() {
    let mut s = signed_in();
    let (a, b) = (ConvId::new("u:a"), ConvId::new("g:b"));
    s.set_archived(&a, true);
    receive(&mut s, "u:a", 40);
    // It came back before the choice changed: it stays back.
    s.set_archived(&b, true);
    s.set_archive_stays(true);
    assert!(!s.is_archived(&a));
    receive(&mut s, "g:b", 50);
    assert!(s.is_archived(&b));
}

#[test]
fn a_snoozed_chat_comes_back_to_the_top_once() {
    let mut s = signed_in();
    let c = ConvId::new("u:c");
    assert!(s.snooze_chat(&c, Timestamp(100)));
    assert_eq!(listed(&s), ["u:a", "g:b"]);
    assert_eq!(s.next_snooze(), Some(Timestamp(100)));
    assert!(s.take_due_snoozes(Timestamp(99)).is_empty());
    let due = s.take_due_snoozes(Timestamp(100));
    assert_eq!(due.len(), 1);
    assert_eq!(listed(&s), ["u:c", "u:a", "g:b"]);
    assert!(s.woken(&c).is_some());
    assert!(s.take_due_snoozes(Timestamp(200)).is_empty());
    let _ = s.open_conversation(&c);
    assert!(s.woken(&c).is_none());
    // Opening does not take its place away.
    assert_eq!(listed(&s)[0], "u:c");
}

#[test]
fn hidden_chats_are_in_no_folder_count_or_snooze() {
    let mut s = signed_in();
    let a = ConvId::new("u:a");
    s.snooze_message(&a, &MsgId::new("m"), Timestamp(10));
    let rules = FolderRules {
        kind: ChatKind::People,
        ..FolderRules::default()
    };
    assert_eq!(s.matching(&rules).count(), 2);
    let _ = s.hide_conversation(&a, true);
    assert_eq!(s.matching(&rules).count(), 1);
    assert!(s.snoozes().is_empty());
    assert!(!s.snooze_chat(&a, Timestamp(20)));
    assert!(s.take_due_snoozes(Timestamp(50)).is_empty());
    assert!(s.woken(&a).is_none());
}

#[test]
fn folder_rules_combine_and_chosen_chats_are_added() {
    let mut s = signed_in();
    let mut rules = FolderRules {
        kind: ChatKind::Groups,
        ..FolderRules::default()
    };
    rules.chats.insert(ConvId::new("u:c"));
    let ids: Vec<_> = s.matching(&rules).map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["g:b", "u:c"]);
    let now = Timestamp(1);
    let _ = s.create_label("work", "#D91B1B", now);
    let id = s.labels()[0].id;
    let _ = s.assign_label(&ConvId::new("u:a"), Some(id));
    let rules = FolderRules {
        labels: [id].into(),
        ..FolderRules::default()
    };
    assert_eq!(s.matching(&rules).count(), 1);
    assert_eq!(s.matching(&FolderRules::default()).count(), 0);
}

#[test]
fn their_message_is_last() {
    let s = signed_in();
    let of = |id| s.their_message_is_last(s.conversation(&ConvId::new(id)).unwrap());
    assert!(of("u:a"));
    assert!(!of("u:c"));
}

#[test]
fn the_tabs_keep_the_users_order_and_it_goes_at_sign_out() {
    let mut s = signed_in();
    let id = s
        .arrange(|a| {
            a.put_folder(Folder {
                name: "  Work  ".into(),
                ..Folder::default()
            })
        })
        .flatten()
        .unwrap();
    s.arrange(|a| a.move_slot(Slot::Folder(id), false));
    assert_eq!(
        s.arrangement().slots(),
        [Slot::Focused, Slot::Other, Slot::Folder(id), Slot::MediaBox]
    );
    assert_eq!(s.arrangement().folder(id).unwrap().name, "Work");
    let restored = {
        let snapshot = s.snapshot(10).unwrap();
        let mut t = signed_in();
        t.restore(snapshot);
        t.arrangement().clone()
    };
    assert_eq!(&restored, s.arrangement());
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(s.arrangement().is_empty());
}

#[test]
fn a_chat_with_something_queued_is_waiting_to_be_sent() {
    let mut s = signed_in();
    let b = ConvId::new("g:b");
    assert!(!s.waiting_to_send(&b));
    s.apply(ClientEvent::Outbox(vec![crate::OutboxEntry {
        conv: b.clone(),
        queued_at: Timestamp(21),
        state: crate::OutboxState::Held,
        rows: vec![crate::OutboxRow {
            local_id: crate::LocalId(1),
            body: MessageBody::Text("later".into()),
        }],
        editable: None,
    }]));
    assert!(s.waiting_to_send(&b));
    // Also once something arrived after the queued row.
    receive(&mut s, "g:b", 99);
    assert!(s.waiting_to_send(&b));
    assert!(!s.waiting_to_send(&ConvId::new("u:a")));
}

#[test]
fn a_snooze_of_a_chat_not_loaded_yet_is_kept_for_it() {
    let mut s = signed_in();
    let late = ConvId::new("u:late");
    s.arrange(|a| a.snoozed.insert(late.clone(), Timestamp(10)));
    assert_eq!(s.next_snooze(), None);
    s.snooze_chat(&ConvId::new("u:c"), Timestamp(20));
    assert_eq!(s.take_due_snoozes(Timestamp(50)).len(), 1);
    assert!(s.is_snoozed(&late));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        late.clone(),
        ConversationKind::Direct {
            peer: UserId::new("late"),
        },
        "Late",
    )]));
    assert_eq!(s.next_snooze(), Some(Timestamp(10)));
    assert_eq!(s.take_due_snoozes(Timestamp(50)).len(), 1);
    assert!(!s.is_snoozed(&late));
}

#[test]
fn undo_takes_back_its_own_change_only() {
    let mut s = signed_in();
    let (snoozed, archived, chosen) = (ConvId::new("u:a"), ConvId::new("g:b"), ConvId::new("u:c"));
    let folder = s
        .arrange(|x| {
            x.put_folder(Folder {
                name: "F".into(),
                ..Folder::default()
            })
        })
        .flatten()
        .unwrap();
    s.snooze_chat(&snoozed, Timestamp(100));
    let before = s.arrangement().clone();
    s.set_archived(&snoozed, true);
    s.set_archived(&archived, true);
    s.arrange(|x| x.folders[0].rules.chats.insert(chosen.clone()));
    let after = s.arrangement().clone();
    // Later: a message is snoozed, a folder renamed and another chat put in it, and one of
    // the archived chats taken back and snoozed.
    s.snooze_message(&chosen, &MsgId::new("m"), Timestamp(500));
    s.arrange(|x| {
        x.folders[0].name = "G".into();
        x.folders[0].rules.chats.insert(snoozed.clone());
    });
    s.snooze_chat(&archived, Timestamp(900));
    s.arrange(|x| x.revert(&before, &after));
    assert!(!s.is_archived(&snoozed));
    assert_eq!(s.arrangement().snoozed.get(&snoozed), Some(&Timestamp(100)));
    assert_eq!(
        s.arrangement().snoozed.get(&archived),
        Some(&Timestamp(900))
    );
    assert_eq!(s.arrangement().messages.len(), 1);
    let f = s.arrangement().folder(folder).unwrap();
    assert_eq!(f.name, "G");
    assert_eq!(f.rules.chats, [snoozed].into());
}

#[test]
fn a_delete_taken_back_keeps_the_archive_and_the_snoozes() {
    let mut s = signed_in();
    let a = ConvId::new("u:a");
    s.set_archived(&a, true);
    s.snooze_message(&a, &MsgId::new("m"), Timestamp(500));
    let before = s.arrangement().clone();
    let Some(crate::Command::List(crate::ListCommand::Delete { ticket, .. })) =
        s.delete_conversation(&a)
    else {
        panic!("no delete");
    };
    assert!(s.arrangement().is_empty());
    s.undo_delete(ticket);
    assert_eq!(s.arrangement(), &before);
}

#[test]
fn a_mark_read_taken_back_counts_what_arrived_since_and_keeps_the_mention() {
    let mut s = signed_in();
    let b = ConvId::new("g:b");
    s.list.mentions.insert(b.clone());
    let Some(crate::Command::List(crate::ListCommand::MarkUnread { ticket, .. })) =
        s.mark_unread(&b, false)
    else {
        panic!("nothing to mark");
    };
    receive(&mut s, "g:b", 99);
    s.undo_delete(ticket);
    assert_eq!(s.conversation(&b).unwrap().unread, 2);
    assert!(s.has_mention(&b));
}

#[test]
fn what_is_here_wins_over_a_backup() {
    let mut s = signed_in();
    let (a, b) = (ConvId::new("u:a"), ConvId::new("g:b"));
    s.set_archived(&a, true);
    s.snooze_chat(&b, Timestamp(100));
    let old = s.snapshot(10).unwrap();
    s.set_archived(&a, false);
    s.unsnooze(&b);
    s.snooze_chat(&a, Timestamp(900));
    s.set_archived(&b, true);
    s.set_archive_stays(true);
    let mut newer = old.clone();
    newer.arrangement = s.arrangement().clone();
    s.set_archive_stays(false);
    s.restore(old);
    assert!(!s.arrangement().archive_stays);
    assert!(!s.arrangement().archived.contains_key(&a));
    assert!(!s.arrangement().snoozed.contains_key(&b));
    assert_eq!(s.arrangement().snoozed.get(&a), Some(&Timestamp(900)));
}

/// The tabs' counts are taken in one pass: they must be what each folder lists.
#[test]
fn folder_counts_agree_with_what_the_folders_list() {
    let mut s = signed_in();
    let _ = s.create_label("work", "#D91B1B", Timestamp(1));
    let label = s.labels()[0].id;
    let _ = s.assign_label(&ConvId::new("u:a"), Some(label));
    for rules in [
        FolderRules {
            kind: ChatKind::People,
            ..FolderRules::default()
        },
        FolderRules {
            labels: [label].into(),
            chats: [ConvId::new("g:b")].into(),
            ..FolderRules::default()
        },
        FolderRules::default(),
    ] {
        s.arrange(|a| {
            a.put_folder(Folder {
                name: "f".into(),
                rules,
                ..Folder::default()
            })
        });
    }
    s.set_archived(&ConvId::new("u:c"), true);
    let listed: Vec<(u32, usize)> = s
        .arrangement()
        .folders
        .iter()
        .map(|f| {
            (
                f.id,
                s.matching(&f.rules).filter(|c| c.has_unread()).count(),
            )
        })
        .collect();
    assert_eq!(s.folder_unread(), listed);
    assert_eq!(listed, [(1, 1), (2, 2), (3, 0)]);
}

/// Places and stickers are messages like any other to the archive and a snooze; the end of a
/// live location is not one, and brings nothing back or into a count.
#[test]
fn a_live_end_leaves_an_archived_or_snoozed_chat_where_it_is() {
    use crate::content::{Live, Location};

    let place = |id: &str, ts: i64, update_of: Option<&str>| IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new("x"),
        ts: Timestamp(ts),
        body: MessageBody::Location(Location {
            lat: "21".into(),
            lng: "105.8".into(),
            live: Some(Live {
                ended_at: None,
                update_of: update_of.map(MsgId::new),
            }),
            ..Location::default()
        }),
        reactions: crate::reactions::Reactions::default(),
    };
    let mut s = signed_in();
    let (a, b) = (ConvId::new("u:a"), ConvId::new("g:b"));
    for (conv, id, ts) in [(&a, "start-a", 40), (&b, "start-b", 41)] {
        s.apply(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: place(id, ts, None),
        });
    }
    assert!(s.set_archived(&a, true));
    assert!(s.snooze_chat(&b, Timestamp(1_000)));
    let counted = s.total_unread();
    for (conv, id, target) in [(&a, "end-a", "start-a"), (&b, "end-b", "start-b")] {
        s.apply(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: place(id, 50, Some(target)),
        });
    }
    assert!(s.is_archived(&a) && s.is_snoozed(&b));
    assert_eq!(s.total_unread(), counted);
    assert_eq!(listed(&s), ["u:c"]);
    // A new place does bring the archived chat back, and it counts again.
    s.apply(ClientEvent::MessageReceived {
        conv: a.clone(),
        message: place("next", 60, None),
    });
    assert!(!s.is_archived(&a));
    assert!(s.total_unread() > counted);
}
