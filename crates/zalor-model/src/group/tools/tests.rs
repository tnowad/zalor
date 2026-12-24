use super::*;

fn me() -> UserId {
    UserId::new("me")
}

fn option(id: i64, count: u32, who: &[&str], picked: bool) -> PollOption {
    PollOption {
        id,
        content: format!("o{id}"),
        votes: count,
        voted: picked,
        voters: who.iter().map(|v| UserId::new(*v)).collect(),
    }
}

fn poll(multi: bool) -> Poll {
    Poll {
        id: 1,
        conv: ConvId::new("g:1"),
        question: "Q".into(),
        multi,
        options: vec![
            option(1, 2, &["a", "b"], false),
            option(2, 1, &["a"], false),
            option(3, 0, &[], false),
        ],
        voter_count: 2,
        ..Poll::default()
    }
}

#[test]
fn results_are_shares_of_all_votes() {
    let r = poll(true).results();
    assert_eq!(r.voters, 2);
    assert_eq!(r.votes, 3);
    assert!((r.rows[0].fraction - 2.0 / 3.0).abs() < 1e-6);
    assert!((r.rows[1].fraction - 1.0 / 3.0).abs() < 1e-6);
    assert!(r.rows[0].leading && !r.rows[1].leading && !r.rows[2].leading);
    assert!(r.visible);
}

#[test]
fn hidden_results_show_after_voting_or_closing() {
    let mut p = poll(false);
    p.hide_results = true;
    assert!(!p.results().visible);
    p.set_selection(&me(), &[3]);
    assert!(p.results().visible);
    p.set_selection(&me(), &[]);
    p.closed = true;
    assert!(p.results().visible);
}

#[test]
fn anonymous_polls_count_from_the_server() {
    let mut p = poll(true);
    p.anonymous = true;
    for o in &mut p.options {
        o.voters.clear();
    }
    p.voter_count = 4;
    assert_eq!(p.results().voters, 4);
    assert!((p.results().rows[0].fraction - 2.0 / 3.0).abs() < 1e-6);
}

#[test]
fn single_choice_toggle_moves_and_removes_the_vote() {
    let mut p = poll(false);
    assert_eq!(p.toggled(2), [2]);
    p.set_selection(&me(), &[2]);
    assert_eq!(p.options[1].votes, 2);
    assert!(p.joined);
    assert_eq!(p.voter_count, 3);
    assert_eq!(p.toggled(1), [1]);
    p.set_selection(&me(), &p.toggled(1));
    assert_eq!((p.options[0].votes, p.options[1].votes), (3, 1));
    assert_eq!(p.toggled(1), Vec::<i64>::new());
    p.set_selection(&me(), &[]);
    assert!(!p.joined);
    assert_eq!(p.voter_count, 2);
    assert_eq!(p.options[0].voters.len(), 2);
}

#[test]
fn multi_choice_toggle_adds() {
    let mut p = poll(true);
    p.set_selection(&me(), &p.toggled(1));
    p.set_selection(&me(), &p.toggled(3));
    assert_eq!(p.selection(), [1, 3]);
    assert_eq!(p.distinct_voters(), 3);
    p.set_selection(&me(), &p.toggled(1));
    assert_eq!(p.selection(), [3]);
}

#[test]
fn closed_or_expired_polls_take_no_votes() {
    let mut tools = GroupTools::default();
    let conv = ConvId::new("g:1");
    let mut p = poll(true);
    p.deadline = Some(Timestamp(100));
    tools.apply(ToolEvent::PollUpdated(p));
    assert!(tools.vote(&me(), &conv, 1, 1, Timestamp(99)).is_some());
    assert!(tools.vote(&me(), &conv, 1, 1, Timestamp(100)).is_none());
    let board = tools.board(&conv).unwrap();
    assert_eq!(board.poll(1).unwrap().selection(), [1]);
}

#[test]
fn vote_response_replaces_options() {
    let mut tools = GroupTools::default();
    let conv = ConvId::new("g:1");
    tools.apply(ToolEvent::PollUpdated(poll(true)));
    tools.apply(ToolEvent::PollOptions {
        conv: conv.clone(),
        poll: 1,
        options: vec![option(1, 3, &["a", "b", "me"], true)],
    });
    let p = tools.board(&conv).unwrap().poll(1).unwrap();
    assert!(p.joined);
    assert_eq!(p.voter_count, 3);
}

#[test]
fn poll_draft_rules() {
    let now = Timestamp(1000);
    let mut d = PollDraft {
        question: "  Đi đâu? ".into(),
        options: vec![" A ".into(), String::new(), "B".into()],
        hide_results: true,
        ..PollDraft::default()
    };
    let c = d.cleaned(now).unwrap();
    assert_eq!(c.question, "Đi đâu?");
    assert_eq!(c.options, ["A", "B"]);
    assert!(!c.allow_add);
    d.options.push("A".into());
    assert_eq!(d.cleaned(now), Err(DraftError::DuplicateOption("A".into())));
    d.options = vec!["A".into()];
    assert_eq!(d.cleaned(now), Err(DraftError::TooFewOptions));
    d.options = vec!["A".into(), "B".into()];
    d.deadline = Some(now);
    assert_eq!(d.cleaned(now), Err(DraftError::PastTime));
    d.question = " ".into();
    assert_eq!(d.cleaned(now), Err(DraftError::EmptyQuestion));
}

const H: i64 = 3_600_000;

/// ms of a UTC civil date-time.
fn utc(y: i64, m: i64, d: i64, h: i64) -> Timestamp {
    Timestamp(days_from_civil(y, m, d) * DAY_MS + h * H)
}

#[test]
fn civil_roundtrip() {
    for z in [-1, 0, 59, 10_956, 19_782, 20_000, 2_932_896] {
        let (y, m, d) = civil_from_days(z);
        assert_eq!(days_from_civil(y, m, d), z);
    }
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(2026, 2), 28);
}

#[test]
fn one_off_reminders() {
    let start = utc(2026, 12, 6, 2);
    assert_eq!(
        next_occurrence(start, Repeat::None, utc(2026, 12, 1, 0), 0),
        Some(start)
    );
    assert_eq!(
        next_occurrence(start, Repeat::None, utc(2026, 12, 7, 0), 0),
        None
    );
    assert_eq!(
        next_occurrence(start, Repeat::Custom, utc(2026, 12, 7, 0), 0),
        None
    );
}

#[test]
fn daily_and_weekly_reminders() {
    let start = utc(2026, 12, 6, 2);
    assert_eq!(
        next_occurrence(start, Repeat::Daily, utc(2026, 12, 9, 1), 0),
        Some(utc(2026, 12, 9, 2))
    );
    assert_eq!(
        next_occurrence(start, Repeat::Daily, utc(2026, 12, 9, 2), 0),
        Some(utc(2026, 12, 9, 2))
    );
    assert_eq!(
        next_occurrence(start, Repeat::Daily, utc(2026, 12, 9, 3), 0),
        Some(utc(2026, 12, 10, 2))
    );
    assert_eq!(
        next_occurrence(start, Repeat::Weekly, utc(2026, 12, 7, 0), 0),
        Some(utc(2026, 12, 13, 2))
    );
}

#[test]
fn monthly_reminders_follow_the_local_calendar() {
    // 31 Jan 2026, 08:00 in UTC+7 (01:00 UTC).
    let off = 7 * 3600;
    let start = utc(2026, 1, 31, 1);
    // February has no 31st: its last day.
    assert_eq!(
        next_occurrence(start, Repeat::Monthly, utc(2026, 2, 1, 0), off),
        Some(utc(2026, 2, 28, 1))
    );
    assert_eq!(
        next_occurrence(start, Repeat::Monthly, utc(2026, 3, 1, 0), off),
        Some(utc(2026, 3, 31, 1))
    );
    assert_eq!(
        next_occurrence(start, Repeat::Monthly, utc(2028, 2, 2, 0), off),
        Some(utc(2028, 2, 29, 1))
    );
    // The local date matters: 1 Mar 06:00 local is still 28 Feb in UTC.
    let start = utc(2026, 2, 28, 23); // 1 Mar 2026, 06:00 at UTC+7
    assert_eq!(
        next_occurrence(start, Repeat::Monthly, utc(2026, 3, 2, 0), off),
        Some(utc(2026, 3, 31, 23)) // 1 Apr, 06:00 local
    );
}

#[test]
fn reminder_answers_and_due_cards() {
    let conv = ConvId::new("g:1");
    let mut tools = GroupTools::default();
    tools.apply(ToolEvent::ReminderUpdated(Reminder {
        id: "r".into(),
        conv: conv.clone(),
        accepted: 2,
        ..Reminder::default()
    }));
    assert!(tools.respond(&conv, "r", true).is_some());
    assert!(tools.respond(&conv, "r", true).is_none());
    assert!(tools.respond(&conv, "r", false).is_some());
    let r = tools.board(&conv).unwrap().reminder("r").unwrap();
    assert_eq!((r.accepted, r.declined), (2, 1));
    let due = ToolEvent::ReminderDue {
        conv: conv.clone(),
        id: "r".into(),
        title: "t".into(),
        emoji: String::new(),
        at: Timestamp(5),
    };
    tools.apply(due.clone());
    tools.apply(due);
    assert_eq!(tools.due().len(), 1);
    tools.dismiss_due(0);
    assert!(tools.due().is_empty());
    assert!(tools.remove_reminder(&conv, "r").is_some());
    assert!(tools.board(&conv).unwrap().reminders.is_empty());
}

#[test]
fn load_once_unless_forced() {
    let conv = ConvId::new("g:1");
    let mut tools = GroupTools::default();
    assert!(tools.load(&conv, false).is_some());
    assert!(tools.load(&conv, false).is_none());
    tools.apply(ToolEvent::Loaded {
        conv: conv.clone(),
        polls: Some(vec![]),
        reminders: None,
        notes: Some(vec![]),
    });
    assert!(tools.load(&conv, false).is_none());
    assert!(tools.load(&conv, true).is_some());
}

#[cfg(test)]
mod repeat_tests {
    use super::*;

    // 2026-12-07 09:00 UTC was a Monday.
    const MONDAY_9: i64 = 1_796_634_000_000;

    #[test]
    fn rules_round_trip() {
        for r in [
            Repeat::Daily,
            Repeat::Weekly,
            Repeat::WeeklyOn(0b10001),
            Repeat::Monthly,
            Repeat::Yearly,
        ] {
            assert_eq!(Repeat::from_rule(r.to_wire(), &r.rule(), 1), r);
        }
        assert_eq!(Repeat::None.rule(), "");
        // Weekly on the start's own day is plain weekly.
        assert_eq!(
            Repeat::from_rule(2, "RRULE:FREQ=WEEKLY;BYDAY=TU;", 1),
            Repeat::Weekly
        );
        assert_eq!(Repeat::from_rule(4, "", 0), Repeat::Yearly);
        assert_eq!(
            Repeat::from_rule(4, "RRULE:FREQ=DAILY;INTERVAL=3;", 0),
            Repeat::Custom
        );
    }

    #[test]
    fn chosen_days_and_years_come_round() {
        let start = Timestamp(MONDAY_9);
        assert_eq!(weekday(start, 0), 0);
        let mon_fri = Repeat::WeeklyOn(0b10001);
        let after = |d: i64| Timestamp(MONDAY_9 + d * DAY_MS);
        assert_eq!(next_occurrence(start, mon_fri, after(1), 0), Some(after(4)));
        assert_eq!(next_occurrence(start, mon_fri, after(5), 0), Some(after(7)));
        // Not before the start, and only on a chosen day.
        let wed = Repeat::WeeklyOn(0b100);
        assert_eq!(next_occurrence(start, wed, after(-30), 0), Some(after(2)));
        assert_eq!(
            next_occurrence(start, Repeat::Yearly, after(1), 0),
            Some(after(365))
        );
    }
}

#[cfg(test)]
mod not_voted_tests {
    use super::*;

    #[test]
    fn lists_members_without_a_vote_only_when_voters_are_known() {
        let members = [UserId::new("a"), UserId::new("b")];
        let mut poll = Poll {
            options: vec![PollOption {
                votes: 1,
                voters: vec![UserId::new("a")],
                ..PollOption::default()
            }],
            voter_count: 1,
            ..Poll::default()
        };
        assert_eq!(poll.not_voted(&members), Some(vec![&members[1]]));
        poll.voter_count = 2;
        assert_eq!(poll.not_voted(&members), None);
        poll.voter_count = 1;
        poll.anonymous = true;
        assert_eq!(poll.not_voted(&members), None);
    }
}

#[cfg(test)]
mod ics_tests {
    use super::*;

    #[test]
    fn a_reminder_becomes_a_calendar_event() {
        let r = Reminder {
            id: "../7".into(),
            title: "Họp, nhóm;\nphòng \\2".into(),
            // 2026-12-07 09:00 UTC.
            start: Timestamp(1_796_634_000_000),
            repeat: Repeat::WeeklyOn(0b10001),
            ..Reminder::default()
        };
        let ics = r.to_ics(7 * 3600, Timestamp(1_796_634_000_000));
        assert!(ics.contains("UID:7@zalor\r\n"), "{ics}");
        assert!(ics.contains("DTSTAMP:20261207T090000Z\r\n"), "{ics}");
        assert!(ics.contains("DTSTART:20261207T160000\r\n"), "{ics}");
        assert!(
            ics.contains("SUMMARY:Họp\\, nhóm\\;\\nphòng \\\\2\r\n"),
            "{ics}"
        );
        assert!(
            ics.contains("RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,FR\r\n"),
            "{ics}"
        );
        assert!(
            ics_fold(&"á".repeat(80))
                .split("\r\n")
                .all(|l| l.len() <= 75)
        );
    }
}
