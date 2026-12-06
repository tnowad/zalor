//! Local-time formatting for timestamps.
//!
//! The pure formatting rules take naive local date-times, so the tests do not depend on the
//! machine's time zone; the wrappers convert [`Timestamp`]s with [`Local`].

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Weekday};
use zalor_model::Timestamp;

pub fn now() -> Timestamp {
    Timestamp(Local::now().timestamp_millis())
}

fn local(ts: Timestamp) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ts.millis()).single()
}

pub fn local_date(ts: Timestamp) -> Option<NaiveDate> {
    local(ts).map(|t| t.date_naive())
}

pub fn local_naive(ts: Timestamp) -> Option<NaiveDateTime> {
    local(ts).map(|t| t.naive_local())
}

/// `14:05`.
pub fn clock(ts: Timestamp) -> String {
    local(ts).map_or_else(String::new, |t| t.format("%H:%M").to_string())
}

fn weekday_short(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "Mon",
        Weekday::Tue => "Tue",
        Weekday::Wed => "Wed",
        Weekday::Thu => "Thu",
        Weekday::Fri => "Fri",
        Weekday::Sat => "Sat",
        Weekday::Sun => "Sun",
    }
}

/// Day separator text: "Today", "Yesterday", the weekday and date within the last week
/// ("Fri 04/12/2026"), else `dd/mm/yyyy` (the order Vietnamese users read).
pub fn day_label(date: NaiveDate, today: NaiveDate) -> String {
    let days = (today - date).num_days();
    match days {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        2..=6 => format!(
            "{} {}",
            weekday_short(date.weekday()),
            date.format("%d/%m/%Y")
        ),
        _ => date.format("%d/%m/%Y").to_string(),
    }
}

/// Separator for a long pause within a day: the clock and the day label ("15:38 Today",
/// "09:02 02/01/2026").
pub fn time_separator(at: NaiveDateTime, today: NaiveDate) -> String {
    format!("{} {}", at.format("%H:%M"), day_label(at.date(), today))
}

/// Chat-list time, relative for recent activity (docs/ui-reference.md §3): "now", "5 min",
/// "3 h" (same day), "Yesterday", the weekday within a week, then `dd/mm`, and `dd/mm/yy` for
/// earlier years.
pub fn relative(at: NaiveDateTime, now: NaiveDateTime) -> String {
    let elapsed = now - at;
    let minutes = elapsed.num_minutes();
    if minutes < 1 {
        return "now".to_owned();
    }
    if minutes < 60 {
        return format!("{minutes} min");
    }
    let days = (now.date() - at.date()).num_days();
    match days {
        0 => format!("{} h", elapsed.num_hours()),
        1 => "Yesterday".to_owned(),
        2..=6 => weekday_short(at.weekday()).to_owned(),
        _ if at.year() == now.year() => at.format("%d/%m").to_string(),
        _ => at.format("%d/%m/%y").to_string(),
    }
}

/// [`relative`] for a timestamp, in local time.
pub fn list_time_relative(ts: Timestamp, now: Timestamp) -> String {
    match (local_naive(ts), local_naive(now)) {
        (Some(at), Some(now)) => relative(at, now),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        date(y, m, d).and_hms_opt(h, min, 0).unwrap()
    }

    #[test]
    fn day_labels() {
        let today = date(2026, 12, 6); // a Sunday
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(day_label(date(2026, 12, 5), today), "Yesterday");
        assert_eq!(day_label(date(2026, 12, 4), today), "Fri 04/12/2026");
        assert_eq!(day_label(date(2026, 11, 30), today), "Mon 30/11/2026");
        assert_eq!(day_label(date(2026, 11, 29), today), "29/11/2026");
        assert_eq!(day_label(date(2026, 1, 2), today), "02/01/2026");
    }

    #[test]
    fn time_separators() {
        let today = date(2026, 12, 6);
        assert_eq!(
            time_separator(at(2026, 12, 6, 15, 38), today),
            "15:38 Today"
        );
        assert_eq!(
            time_separator(at(2026, 1, 2, 9, 2), today),
            "09:02 02/01/2026"
        );
    }

    #[test]
    fn relative_list_times() {
        let now = at(2026, 12, 6, 18, 30);
        assert_eq!(relative(at(2026, 12, 6, 18, 30), now), "now");
        assert_eq!(relative(now + chrono::Duration::minutes(3), now), "now");
        assert_eq!(relative(at(2026, 12, 6, 18, 28), now), "2 min");
        assert_eq!(relative(at(2026, 12, 6, 17, 31), now), "59 min");
        assert_eq!(relative(at(2026, 12, 6, 17, 30), now), "1 h");
        assert_eq!(relative(at(2026, 12, 6, 0, 5), now), "18 h");
        assert_eq!(relative(at(2026, 12, 5, 23, 0), now), "Yesterday");
        assert_eq!(relative(at(2026, 12, 4, 12, 0), now), "Fri");
        assert_eq!(relative(at(2026, 11, 30, 12, 0), now), "Mon");
        assert_eq!(relative(at(2026, 11, 29, 12, 0), now), "29/11");
        assert_eq!(relative(at(2025, 12, 29, 12, 0), now), "29/12/25");
        // Shortly after midnight, an hour-old message is from yesterday.
        let early = at(2026, 12, 7, 0, 30);
        assert_eq!(relative(at(2026, 12, 6, 23, 0), early), "Yesterday");
        assert_eq!(relative(at(2026, 12, 7, 0, 10), early), "20 min");
    }
}
