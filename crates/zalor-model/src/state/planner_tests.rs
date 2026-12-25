use crate::planner::civil::{Local, to_utc};
use crate::planner::{Alarm, Every, MAX_OWN, Own, ics};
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
            except: Vec::new(),
        }],
        now(),
        &VN,
    );
    let events = ics::import(&file, now(), &VN).unwrap().events;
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

#[test]
fn done_or_later_on_a_later_time_keeps_the_earlier_ones() {
    let mut s = state();
    let t = Timestamp(now());
    let first = now() + HOUR;
    let daily = Own {
        every: Every::Daily,
        ..own("tập", first)
    };
    let id = s.add_reminder(daily, t).unwrap();
    let listed = |s: &State| {
        s.agenda(now(), now() + 6 * DAY, now(), &VN)
            .iter()
            .map(|i| (i.at - first) / DAY)
            .collect::<Vec<_>>()
    };
    s.agenda_done(&AgendaRef::Own(id), first + 2 * DAY, t)
        .unwrap();
    assert_eq!(listed(&s), [0, 1, 3, 4, 5]);
    s.agenda_postpone(
        &AgendaRef::Own(id),
        first + 4 * DAY,
        first + 4 * DAY + HOUR,
        7 * 3600,
        t,
    )
    .unwrap();
    assert_eq!(take(&mut s, first), ["tập"]);
    assert_eq!(take(&mut s, first + DAY), ["tập"]);
    assert!(take(&mut s, first + 2 * DAY).is_empty());

    // A chat's reminder alike, and the service does not bring a done one back.
    s.apply(reminder("a", "r", first, group_tools::Repeat::Daily));
    s.planner_stamp(t);
    let chat = AgendaRef::Chat {
        conv: ConvId::new("a"),
        id: "r".into(),
    };
    s.agenda_done(&chat, first + 2 * DAY, t).unwrap();
    assert!(take(&mut s, first).contains(&"giỗ".to_owned()));
    let conv = ConvId::new("a");
    assert!(!s.server_reminder_due(&conv, "r", Timestamp(first + 2 * DAY)));
    assert!(s.server_reminder_due(&conv, "r", Timestamp(first + DAY)));
}

#[test]
fn a_recalled_or_deleted_messages_words_leave_although_its_chat_is_not_loaded() {
    type Gone = fn(&mut State, &ConvId, &MsgId);
    let ways: [Gone; 2] = [
        |s, c, m| s.message_recalled(c, m),
        |s, c, m| s.message_deleted(c, m),
    ];
    for gone in ways {
        let mut s = state();
        let t = Timestamp(now());
        let conv = ConvId::new("a");
        let uid = s.messages(&conv).unwrap().iter().next().unwrap().uid;
        s.add_message_reminder(&conv, uid, now() + HOUR, 7 * 3600, t)
            .unwrap();
        // After a restart the chat's messages are not loaded.
        let mut cached = s.snapshot(0).unwrap();
        cached.messages.clear();
        let mut after = State::new();
        login(&mut after, "me");
        after.restore(cached);
        gone(&mut after, &conv, &MsgId::new("7"));
        let words = titles(&after, now(), now() + DAY).join("");
        assert!(!words.contains("họp"), "{words}");
        let file = ics::export(&after.calendar_events(now(), &VN), now(), &VN);
        assert!(!file.contains("họp"));
        assert!(!take(&mut after, now() + 2 * HOUR).join("").contains("họp"));
    }
}

#[test]
fn a_left_groups_reminders_stop_and_own_ones_stay() {
    let mut s = state();
    let t = Timestamp(now());
    s.apply(reminder(
        "b",
        "r",
        now() + HOUR,
        group_tools::Repeat::Weekly,
    ));
    let mine = Own {
        conv: Some(ConvId::new("b")),
        ..own("của tôi", now() + HOUR)
    };
    s.add_reminder(mine, t).unwrap();
    s.planner_stamp(t);
    s.apply(ClientEvent::GroupAdmin(group_admin::AdminEvent::Left {
        conv: ConvId::new("b"),
    }));
    assert_eq!(take(&mut s, now() + 2 * HOUR), ["của tôi"]);
    assert!(take(&mut s, now() + 30 * DAY).is_empty());
}

#[test]
fn every_reminder_gets_its_own_uid_and_another_devices_are_added() {
    let file = |title: &str| {
        let mut s = state();
        s.add_reminder(own(title, now() + HOUR), Timestamp(now()))
            .unwrap();
        ics::export(&s.calendar_events(now(), &VN), now(), &VN)
    };
    let (phone, desk) = (file("a"), file("a"));
    let uid = |f: &str| {
        f.lines()
            .find(|l| l.starts_with("UID:"))
            .unwrap()
            .to_owned()
    };
    assert_ne!(uid(&phone), uid(&desk));
    let mut s = state();
    for (f, added) in [(&phone, 1), (&desk, 1), (&phone, 0)] {
        let events = ics::import(f, now(), &VN).unwrap().events;
        assert_eq!(s.import_reminders(events), added);
    }
}

#[test]
fn a_hostile_files_listing_is_bounded() {
    let mut s = state();
    let t = Timestamp(now());
    for n in 0..MAX_OWN {
        let daily = Own {
            every: Every::Daily,
            ..own(&format!("x{n}"), now() + HOUR)
        };
        s.add_reminder(daily, t).unwrap();
    }
    let listed = s.agenda(now(), now() + 31 * DAY, now(), &VN);
    assert_eq!(listed.len(), super::MAX_LINES);
}

#[test]
fn a_polls_end_is_said_once() {
    let mut s = state();
    let t = Timestamp(now());
    s.apply(ClientEvent::GroupTools(ToolEvent::PollUpdated(
        group_tools::Poll {
            conv: ConvId::new("a"),
            question: "Ăn gì?".into(),
            deadline: Some(Timestamp(now() + HOUR)),
            ..group_tools::Poll::default()
        },
    )));
    s.planner_stamp(t);
    assert!(take(&mut s, now()).is_empty());
    let due = s.take_planner_reminders(Timestamp(now() + 2 * HOUR), &VN);
    assert!(due.len() == 1 && due[0].poll && due[0].title == "Ăn gì?");
    assert!(take(&mut s, now() + DAY).is_empty());
}

fn at(alarms: &[Alarm]) -> Vec<i64> {
    alarms.iter().map(|a| a.at).collect()
}

#[test]
fn alarms_are_the_times_still_to_come_of_what_is_not_done() {
    let mut s = state();
    let t = Timestamp(now());
    let id = s.add_reminder(own("a", now() + HOUR), t).unwrap();
    let daily = Own {
        every: Every::Daily,
        ..own("b", now() + 2 * HOUR)
    };
    let b = s.add_reminder(daily, t).unwrap();
    s.agenda_done(&AgendaRef::Own(id), now() + HOUR, t).unwrap();
    s.agenda_done(&AgendaRef::Own(b), now() + 2 * HOUR, t)
        .unwrap();
    let times = s.upcoming_alarms(t, &VN, 3, &|_, _| false);
    let first = now() + 2 * HOUR;
    assert_eq!(at(&times), [first + DAY, first + 2 * DAY, first + 3 * DAY]);
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(s.upcoming_alarms(t, &VN, 3, &|_, _| false).is_empty());
}

#[test]
fn a_due_alarm_stays_until_it_is_said_and_every_snooze_has_one() {
    let mut s = state();
    let t = Timestamp(now());
    s.add_reminder(own("a", now() + HOUR), t).unwrap();
    for (conv, at) in [("a", now() + HOUR), ("b", now() + 5 * HOUR)] {
        s.snooze_chat(&ConvId::new(conv), Timestamp(at));
    }
    let later = Timestamp(now() + 2 * HOUR);
    let all = |s: &State| at(&s.upcoming_alarms(later, &VN, 9, &|_, _| false));
    assert_eq!(all(&s), [now() + HOUR, now() + 5 * HOUR]);
    take(&mut s, now() + 2 * HOUR);
    s.take_due_snoozes(later);
    assert_eq!(all(&s), [now() + 5 * HOUR]);
}

#[test]
fn muted_and_hidden_chats_set_no_alarm_for_what_they_would_not_show() {
    let mut s = state();
    let t = Timestamp(now());
    s.apply(reminder("a", "r", now() + HOUR, group_tools::Repeat::None));
    s.planner_stamp(t);
    let alarms = |s: &State, muted: bool| at(&s.upcoming_alarms(t, &VN, 9, &move |_, _| muted));
    assert_eq!(alarms(&s, false), [now() + HOUR]);
    assert!(alarms(&s, true).is_empty());
    let _ = s.hide_conversation(&ConvId::new("a"), true);
    assert!(alarms(&s, false).is_empty());
}

/// Central Europe in 2027: summer time from 28 March 01:00 to 31 October 01:00 (UTC).
fn berlin(ms: i64) -> i32 {
    let summer = (ms_of(2027, 3, 28, 1, 0)..ms_of(2027, 10, 31, 1, 0)).contains(&ms);
    if summer { 7200 } else { 3600 }
}

fn ms_of(year: i32, month: u8, day: u8, hour: u8, minute: u8) -> i64 {
    Local::new(Date::new(year, month, day), hour, minute).ms
}

#[test]
fn a_repeats_alarm_is_a_time_of_day_and_a_one_offs_a_moment_over_summer_time() {
    let mut s = state();
    // 27 March 09:00 in Berlin, the day before the clocks go forward.
    let first = ms_of(2027, 3, 27, 8, 0);
    let t = Timestamp(first - DAY);
    let daily = Own {
        every: Every::Daily,
        offset: 3600,
        ..own("a", first)
    };
    s.add_reminder(daily, t).unwrap();
    s.add_reminder(own("b", first + 12 * HOUR), t).unwrap();
    let alarms = s.upcoming_alarms(t, &berlin, 3, &|_, _| false);
    let nine = |day| Some(ms_of(2027, 3, day, 9, 0));
    assert_eq!(
        alarms,
        [
            Alarm {
                at: first,
                local: nine(27)
            },
            Alarm::moment(first + 12 * HOUR),
            Alarm {
                at: ms_of(2027, 3, 28, 7, 0),
                local: nine(28)
            },
        ]
    );
    // Flown to Vietnam: nine o'clock there, the moment as it was.
    let moved: Vec<i64> = alarms.iter().map(|a| a.resolve(&VN)).collect();
    assert_eq!(
        moved,
        [
            ms_of(2027, 3, 27, 2, 0),
            first + 12 * HOUR,
            ms_of(2027, 3, 28, 2, 0)
        ]
    );
    // And back again.
    assert!(alarms.iter().all(|a| a.resolve(&berlin) == a.at));
}

#[test]
fn a_time_the_clocks_skip_is_still_meant_as_it_was_set() {
    // 02:30 does not happen in Berlin on 28 March.
    let first = ms_of(2027, 3, 27, 1, 30);
    let daily = Own {
        every: Every::Daily,
        offset: 3600,
        ..own("a", first)
    };
    let skipped = daily.next_after(first, &berlin).unwrap();
    let alarm = daily.alarm(skipped, &berlin);
    assert_eq!(alarm.local, Some(ms_of(2027, 3, 28, 2, 30)));
    assert_eq!(alarm.resolve(&VN), ms_of(2027, 3, 27, 19, 30));
    // In autumn 02:30 comes twice; one alarm, at one of them.
    let autumn = daily
        .next_after(ms_of(2027, 10, 30, 12, 0), &berlin)
        .unwrap();
    let alarm = daily.alarm(autumn, &berlin);
    assert_eq!(alarm.local, Some(ms_of(2027, 10, 31, 2, 30)));
    assert_eq!(alarm.resolve(&berlin), autumn);
}

#[test]
fn what_is_cached_of_a_group_the_account_has_left_goes_with_the_next_fresh_list() {
    let mut s = state();
    let t = Timestamp(now());
    for conv in ["g:kept", "g:gone", "u:an"] {
        s.apply(reminder(conv, "r", now() + HOUR, group_tools::Repeat::None));
    }
    s.planner_stamp(t);
    let listed = |fresh| ClientEvent::GroupsListed {
        groups: vec![ConvId::new("g:kept")],
        fresh,
    };
    // The list kept on the device proves nothing: it is read again.
    assert_eq!(s.apply(listed(false)), [Command::CheckGroups]);
    assert_eq!(s.upcoming_alarms(t, &VN, 9, &|_, _| false).len(), 1);
    assert_eq!(s.planner().seen.len(), 3);
    s.apply(listed(true));
    let left: Vec<&str> = s.planner().seen.iter().map(|x| x.conv.as_str()).collect();
    assert_eq!(left, ["g:kept", "u:an"]);
    // Read once in a run: a later load asks no more.
    assert!(s.apply(listed(false)).is_empty());
    // A cache that is read after the list was.
    let mut old = state();
    old.apply(reminder(
        "g:gone",
        "r",
        now() + HOUR,
        group_tools::Repeat::None,
    ));
    s.restore_organizer(old.organizer().clone());
    assert!(s.planner().seen.iter().all(|x| x.conv.as_str() != "g:gone"));
    // Nothing of a group cached: nothing to ask.
    let mut none = state();
    assert!(none.apply(listed(false)).is_empty());
}
