use super::*;
use crate::contacts::Date;

const VN: fn(i64) -> i32 = |_| 7 * 3600;
const UTC: fn(i64) -> i32 = |_| 0;

fn utc(y: i32, m: u8, d: u8, h: u8) -> i64 {
    Local::new(Date::new(y, m, d), h, 0).ms
}

/// A reminder set in Vietnam for `h` o'clock there.
fn own(every: Every, date: Date, h: u8) -> Own {
    Own {
        at: to_utc(Local::new(date, h, 0), &VN),
        offset: 7 * 3600,
        every,
        ..Own::default()
    }
}

#[test]
fn a_repeat_keeps_its_clock_time_in_another_zone() {
    let daily = own(Every::Daily, Date::new(2026, 12, 1), 8);
    let after = utc(2026, 12, 25, 12);
    assert_eq!(daily.next_after(after, &VN), Some(utc(2026, 12, 26, 1)));
    assert_eq!(daily.next_after(after, &UTC), Some(utc(2026, 12, 26, 8)));
    // A one-off is an instant.
    let once = own(Every::Once, Date::new(2026, 12, 26), 8);
    assert_eq!(once.next_after(after, &UTC), Some(utc(2026, 12, 26, 1)));
}

#[test]
fn lunar_repeats_follow_the_moon() {
    // Rằm of the first month 2026 was 3 March.
    let yearly = own(Every::LunarYearly, Date::new(2026, 3, 3), 9);
    let next = yearly.next_after(yearly.at, &VN).unwrap();
    assert_eq!(to_local(next, &VN).date(), Date::new(2027, 2, 20));
    let monthly = own(Every::LunarMonthly, Date::new(2026, 3, 3), 9);
    let mut at = monthly.at;
    for _ in 0..14 {
        at = monthly.next_after(at, &VN).unwrap();
        let l = lunar::to_lunar(to_local(at, &VN).date()).unwrap();
        assert_eq!(l.day, 15);
    }
    // The 30th: a short month's 29th, never skipped.
    let first = (0..400)
        .map(|n| date_of(civil::day_number(Date::new(2026, 1, 1)) + n))
        .find(|d| lunar::to_lunar(*d).unwrap().day == 30)
        .unwrap();
    let thirty = own(Every::LunarMonthly, first, 9);
    let mut at = thirty.at;
    for _ in 0..24 {
        let next = thirty.next_after(at, &VN).unwrap();
        assert!((28 * DAY_MS..=31 * DAY_MS).contains(&(next - at)));
        at = next;
    }
}

#[test]
fn a_missed_time_is_pending_once_until_said() {
    let mut daily = own(Every::Daily, Date::new(2026, 12, 1), 8);
    daily.told = daily.at - 1;
    assert_eq!(daily.pending(&VN), Some(daily.at));
    let now = utc(2026, 12, 25, 12);
    daily.told = now;
    assert!(daily.pending(&VN) > Some(now));
    daily.done = true;
    assert_eq!(daily.pending(&VN), None);
}

#[test]
fn titles_are_one_short_line() {
    assert_eq!(clean_title("  a\n\tb  "), "a b");
    assert_eq!(clean_title(&"ă".repeat(900)).chars().count(), MAX_TITLE);
}

#[test]
fn every_lunar_month_is_found_whatever_day_it_starts_on() {
    let start = civil::day_number(Date::new(2025, 1, 1));
    for offset in 0..60 {
        let own = own(Every::LunarMonthly, date_of(start + offset), 9);
        let wanted = lunar::to_lunar(date_of(start + offset)).unwrap().day;
        let mut at = own.at;
        for _ in 0..30 {
            let next = own.next_after(at, &VN).unwrap();
            assert!(next - at <= 31 * DAY_MS, "{offset}: a month was skipped");
            let day = lunar::to_lunar(to_local(next, &VN).date()).unwrap().day;
            assert!(
                day == wanted || (wanted == 30 && day == 29),
                "{offset}: {day}"
            );
            at = next;
        }
    }
}
