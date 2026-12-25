use crate::planner::civil::{Local, to_utc};
use crate::planner::{Every, Own, ics};
use crate::*;
use contacts::Date;

const VN: fn(i64) -> i32 = |_| 7 * 3600;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// Friday 25 December 2026, 10:00 in Vietnam.
fn now() -> i64 {
    to_utc(Local::new(Date::new(2026, 12, 25), 10, 0), &VN)
}

fn login(s: &mut State, id: &str) {
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new(id),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
}

fn state() -> State {
    let mut s = State::new();
    login(&mut s, "me");
    let conv = |id: &str| {
        Conversation::new(
            ConvId::new(id),
            ConversationKind::Direct {
                peer: UserId::new(id),
            },
            id,
        )
    };
    s.apply(ClientEvent::ConversationsLoaded(vec![conv("a"), conv("b")]));
    s.apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("a"),
        messages: vec![IncomingMessage {
            server_id: MsgId::new("7"),
            local_id: None,
            sender: UserId::new("a"),
            ts: Timestamp(now() - DAY),
            body: MessageBody::Text("họp mai 3h chiều".into()),
            reactions: Reactions::default(),
        }],
        has_older: false,
    });
    s
}

fn own(title: &str, at: i64) -> Own {
    Own {
        title: title.into(),
        at,
        offset: 7 * 3600,
        ..Own::default()
    }
}

fn reminder(conv: &str, id: &str, at: i64, repeat: group_tools::Repeat) -> ClientEvent {
    ClientEvent::GroupTools(ToolEvent::ReminderUpdated(group_tools::Reminder {
        id: id.into(),
        conv: ConvId::new(conv),
        creator: UserId::new("a"),
        title: "giỗ".into(),
        start: Timestamp(at),
        repeat,
        ..group_tools::Reminder::default()
    }))
}

fn take(s: &mut State, at: i64) -> Vec<String> {
    s.take_planner_reminders(Timestamp(at), &VN)
        .into_iter()
        .map(|d| d.title)
        .collect()
}

fn titles(s: &State, from: i64, to: i64) -> Vec<String> {
    s.agenda(from, to, now(), &VN)
        .into_iter()
        .map(|i| i.title)
        .collect()
}

#[test]
fn a_reminder_is_said_once_and_survives_a_restart() {
    let mut s = state();
    s.add_reminder(own("uống thuốc", now() + HOUR), Timestamp(now()))
        .unwrap();
    assert!(take(&mut s, now()).is_empty());
    // The cache of a restart.
    let cached = s.snapshot(10).unwrap();
    let mut after = State::new();
    login(&mut after, "me");
    after.restore(cached);
    // Three days later, after a long sleep: once.
    assert_eq!(take(&mut after, now() + 3 * DAY), ["uống thuốc"]);
    assert!(take(&mut after, now() + 4 * DAY).is_empty());
}

#[test]
fn a_repeat_missed_many_times_is_said_once() {
    let mut s = state();
    let daily = Own {
        every: Every::Daily,
        ..own("tập", now() + HOUR)
    };
    s.add_reminder(daily, Timestamp(now())).unwrap();
    assert_eq!(take(&mut s, now() + 10 * DAY), ["tập"]);
    assert!(take(&mut s, now() + 10 * DAY + HOUR / 2).is_empty());
    assert_eq!(take(&mut s, now() + 11 * DAY + 2 * HOUR), ["tập"]);
}

#[test]
fn a_chats_reminder_is_listed_said_once_and_not_twice_with_the_server() {
    let mut s = state();
    let at = now() + HOUR;
    s.apply(reminder("a", "r1", at, group_tools::Repeat::None));
    s.planner_stamp(Timestamp(now()));
    assert_eq!(titles(&s, now(), now() + DAY), ["giỗ"]);
    let conv = ConvId::new("a");
    // The server first: the own timer keeps quiet.
    assert!(s.server_reminder_due(&conv, "r1", Timestamp(at)));
    assert!(!s.server_reminder_due(&conv, "r1", Timestamp(at + 1000)));
    assert!(take(&mut s, at + 1000).is_empty());
    // The other way round.
    s.apply(reminder("a", "r2", at, group_tools::Repeat::None));
    s.planner_stamp(Timestamp(now()));
    assert_eq!(take(&mut s, at + 1000), ["giỗ"]);
    assert!(!s.server_reminder_due(&conv, "r2", Timestamp(at + 2000)));
    // Deleted in the chat: gone here.
    s.apply(ClientEvent::GroupTools(ToolEvent::ReminderRemoved {
        conv: conv.clone(),
        id: "r1".into(),
    }));
    s.apply(ClientEvent::GroupTools(ToolEvent::ReminderRemoved {
        conv,
        id: "r2".into(),
    }));
    assert!(titles(&s, now(), now() + DAY).is_empty());
}

#[test]
fn done_and_postpone_can_be_undone() {
    let mut s = state();
    let t = Timestamp(now());
    let id = s.add_reminder(own("a", now() + HOUR), t).unwrap();
    let what = AgendaRef::Own(id);
    let (undo, _) = s.agenda_done(&what, now() + HOUR, t).unwrap();
    assert!(s.own_reminder(id).unwrap().done);
    assert!(take(&mut s, now() + 2 * HOUR).is_empty());
    s.agenda_undo(undo, t);
    assert!(!s.own_reminder(id).unwrap().done);
    let (undo, _) = s
        .agenda_postpone(&what, now() + HOUR, now() + DAY, 7 * 3600, t)
        .unwrap();
    assert!(take(&mut s, now() + 2 * HOUR).is_empty());
    s.agenda_undo(undo, t);
    assert_eq!(take(&mut s, now() + 2 * HOUR), ["a"]);

    // One time of a repeat put off: the repeat goes on.
    s.apply(reminder("a", "r", now() + HOUR, group_tools::Repeat::Daily));
    s.planner_stamp(t);
    let what = AgendaRef::Chat {
        conv: ConvId::new("a"),
        id: "r".into(),
    };
    let (undo, _) = s
        .agenda_postpone(&what, now() + HOUR, now() + 2 * HOUR, 7 * 3600, t)
        .unwrap();
    let times = |s: &State| {
        s.agenda(now(), now() + 2 * DAY, now(), &VN)
            .iter()
            .filter(|i| i.title == "giỗ")
            .map(|i| i.at - now())
            .collect::<Vec<_>>()
    };
    assert_eq!(times(&s), [2 * HOUR, DAY + HOUR]);
    s.agenda_undo(undo, t);
    assert_eq!(times(&s), [HOUR, DAY + HOUR]);
}

#[test]
fn snoozes_and_hidden_chats() {
    let mut s = state();
    let t = Timestamp(now());
    let conv = ConvId::new("a");
    assert!(s.snooze_message(&conv, &MsgId::new("7"), Timestamp(now() + HOUR)));
    let uid = s.messages(&conv).unwrap().iter().next().unwrap().uid;
    s.add_message_reminder(&conv, uid, now() + HOUR, 0, t)
        .unwrap();
    s.apply(reminder("a", "r", now() + HOUR, group_tools::Repeat::None));
    assert_eq!(titles(&s, now(), now() + DAY).len(), 3);
    let what = AgendaRef::Snooze {
        conv: conv.clone(),
        msg: Some(MsgId::new("7")),
    };
    let (undo, _) = s.agenda_done(&what, now() + HOUR, t).unwrap();
    assert_eq!(titles(&s, now(), now() + DAY).len(), 2);
    s.agenda_undo(undo, t);
    assert_eq!(titles(&s, now(), now() + DAY).len(), 3);
    // Hidden: nothing of the chat is listed.
    let _ = s.hide_conversation(&conv, true);
    assert!(s.is_hidden(&conv));
    assert!(titles(&s, now(), now() + DAY).is_empty());
}

#[test]
fn a_recalled_messages_words_leave_its_reminder() {
    let mut s = state();
    let conv = ConvId::new("a");
    let uid = s.messages(&conv).unwrap().iter().next().unwrap().uid;
    let id = s
        .add_message_reminder(&conv, uid, now() + HOUR, 0, Timestamp(now()))
        .unwrap();
    s.apply(ClientEvent::MessageRecalled {
        conv,
        msg: MsgId::new("7"),
    });
    s.planner_stamp(Timestamp(now()));
    assert_eq!(s.own_reminder(id).unwrap().title, "");
}

#[test]
fn sign_out_takes_every_reminder() {
    let mut s = state();
    let t = Timestamp(now());
    s.add_reminder(own("a", now() + HOUR), t).unwrap();
    s.apply(reminder("a", "r", now() + HOUR, group_tools::Repeat::None));
    s.planner_stamp(t);
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(s.organizer().planner.is_empty());
    assert!(take(&mut s, now() + DAY).is_empty());
    assert!(s.agenda(now(), now() + DAY, now(), &VN).is_empty());
    assert!(s.add_reminder(own("b", now() + HOUR), t).is_none());
    login(&mut s, "other");
    assert!(s.organizer().planner.is_empty());
}

#[test]
fn a_calendar_file_is_not_taken_in_twice() {
    let mut s = state();
    let file = ics::export(
        &[ics::Event {
            uid: "x-1".into(),
            title: "a".into(),
            at: now() + HOUR,
            all_day: false,
            every: Every::Once,
        }],
        now(),
        &VN,
    );
    let events = ics::import(&file, now(), &VN).unwrap();
    assert_eq!(s.import_reminders(events.clone()), 1);
    assert_eq!(s.import_reminders(events), 0);
}

#[test]
fn a_disappearing_messages_words_are_not_copied() {
    let mut s = state();
    s.apply(ClientEvent::Vanish(vanish::VanishEvent::MessageTtls(vec![
        (MsgId::new("7"), DAY),
    ])));
    let conv = ConvId::new("a");
    let uid = s.messages(&conv).unwrap().iter().next().unwrap().uid;
    let t = Timestamp(now());
    assert!(
        s.add_message_reminder(&conv, uid, now() + HOUR, 0, t)
            .is_none()
    );
    // Snoozed, it is listed without its words.
    s.snooze_message(&conv, &MsgId::new("7"), Timestamp(now() + HOUR));
    assert_eq!(titles(&s, now(), now() + DAY), [""]);
}
