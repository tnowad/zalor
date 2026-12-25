//! Local-time formatting for timestamps.
//!
//! The pure formatting rules take naive local date-times, so the tests do not depend on the
//! machine's time zone; the wrappers convert [`Timestamp`]s with [`Local`].

use crate::i18n::{t, tf};
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, Offset, TimeZone, Weekday};
use zalor_model::Timestamp;

// Time that also works in the browser: `std::time` panics on wasm32-unknown-unknown.
#[cfg(not(target_arch = "wasm32"))]
pub use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
pub use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn now() -> Timestamp {
    Timestamp(Local::now().timestamp_millis())
}

fn local(ts: Timestamp) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ts.millis()).single()
}

/// The local time zone's offset from UTC at the instant `ms`, in seconds.
pub fn offset_at(ms: i64) -> i32 {
    local(Timestamp(ms)).map_or(0, |t| t.offset().local_minus_utc())
}

pub fn local_date(ts: Timestamp) -> Option<NaiveDate> {
    local(ts).map(|t| t.date_naive())
}

pub fn local_naive(ts: Timestamp) -> Option<NaiveDateTime> {
    local(ts).map(|t| t.naive_local())
}

/// Local dates and times for many timestamps in a row (a conversation's messages): asks the
/// time zone once per quarter hour of time instead of once per timestamp, which made laying out a
/// long history slow. Offsets only change on quarter-hour boundaries.
#[derive(Debug, Default)]
pub struct LocalClock {
    last: Option<(i64, Option<chrono::FixedOffset>)>,
}

impl LocalClock {
    const BUCKET_MS: i64 = 15 * 60 * 1000;

    fn offset(&mut self, ts: Timestamp) -> Option<chrono::FixedOffset> {
        let bucket = ts.millis().div_euclid(Self::BUCKET_MS);
        if let Some((b, offset)) = self.last
            && b == bucket
        {
            return offset;
        }
        let offset =
            local(Timestamp(bucket.saturating_mul(Self::BUCKET_MS))).map(|t| t.offset().fix());
        self.last = Some((bucket, offset));
        offset
    }

    pub fn naive(&mut self, ts: Timestamp) -> Option<NaiveDateTime> {
        let offset = self.offset(ts)?;
        DateTime::from_timestamp_millis(ts.millis()).map(|t| t.with_timezone(&offset).naive_local())
    }

    pub fn date(&mut self, ts: Timestamp) -> Option<NaiveDate> {
        self.naive(ts).map(|t| t.date())
    }
}

/// `14:05`.
pub fn clock(ts: Timestamp) -> String {
    local(ts).map_or_else(String::new, |t| t.format("%H:%M").to_string())
}

fn weekday_short(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => t("time.mon"),
        Weekday::Tue => t("time.tue"),
        Weekday::Wed => t("time.wed"),
        Weekday::Thu => t("time.thu"),
        Weekday::Fri => t("time.fri"),
        Weekday::Sat => t("time.sat"),
        Weekday::Sun => t("time.sun"),
    }
}

/// Day separator text: "Today", "Yesterday", the weekday and date within the last two months
/// ("Fri 04/12/2026"), else `dd/mm/yyyy` (the order Vietnamese users read).
pub fn day_label(date: NaiveDate, today: NaiveDate) -> String {
    let days = (today - date).num_days();
    match days {
        0 => t("time.today").to_owned(),
        1 => t("time.yesterday").to_owned(),
        2..=60 => format!(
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
    // The weekday is left out: the clock and the date are enough ("09:14 30/11/2026").
    let days = (today - at.date()).num_days();
    let day = if (2..=60).contains(&days) {
        at.format("%d/%m/%Y").to_string()
    } else {
        day_label(at.date(), today)
    };
    format!("{} {}", at.format("%H:%M"), day)
}

/// "1 min" / "5 mins": the singular key for 1, the plural one otherwise.
fn count(one: &'static str, many: &'static str, n: i64) -> String {
    tf(if n == 1 { one } else { many }, &[("n", &n.to_string())])
}

/// Chat-list time, relative for recent activity (as the official client shows it): "now",
/// "5 mins", "3 hours" (same day), "Yesterday", "3 days" (under a week), then `dd/mm`, and
/// `dd/mm/yy` for earlier years.
pub fn relative(at: NaiveDateTime, now: NaiveDateTime) -> String {
    let elapsed = now - at;
    let minutes = elapsed.num_minutes();
    if minutes < 1 {
        return t("time.now").to_owned();
    }
    if minutes < 60 {
        return count("time.minute", "time.minutes", minutes);
    }
    let days = (now.date() - at.date()).num_days();
    match days {
        0 => count("time.hour", "time.hours", elapsed.num_hours()),
        1 => t("time.yesterday").to_owned(),
        2..=6 => count("time.day", "time.days", days),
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

/// A file size in the language shown: Vietnamese writes a decimal comma ("3,19 MB").
pub fn human_size(bytes: u64) -> String {
    let size = zalor_model::human_size(bytes);
    if crate::i18n::language() == crate::i18n::Lang::Vi {
        size.replace('.', ",")
    } else {
        size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_follow_the_language() {
        use crate::i18n::{Lang, with_lang};
        assert_eq!(with_lang(Lang::En, || human_size(3_190_000)), "3.19 MB");
        assert_eq!(with_lang(Lang::Vi, || human_size(3_190_000)), "3,19 MB");
    }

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
        assert_eq!(day_label(date(2026, 11, 29), today), "Sun 29/11/2026");
        assert_eq!(day_label(date(2026, 8, 1), today), "01/08/2026");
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

    /// The cached conversion agrees with asking the time zone each time, over a year of
    /// timestamps (so across any DST change of the machine's zone).
    #[test]
    fn local_clock_matches_the_time_zone() {
        let mut clock = LocalClock::default();
        let start = 1_767_225_600_000_i64; // 2026-01-01 UTC
        for i in 0..20_000_i64 {
            let ts = Timestamp(start + i * 1_571_000);
            assert_eq!(clock.naive(ts), local_naive(ts), "{ts:?}");
            assert_eq!(clock.date(ts), local_date(ts));
        }
    }

    #[test]
    fn relative_list_times() {
        let now = at(2026, 12, 6, 18, 30);
        assert_eq!(relative(at(2026, 12, 6, 18, 30), now), "now");
        assert_eq!(relative(now + chrono::Duration::minutes(3), now), "now");
        assert_eq!(relative(at(2026, 12, 6, 18, 28), now), "2 mins");
        assert_eq!(relative(at(2026, 12, 6, 17, 31), now), "59 mins");
        assert_eq!(relative(at(2026, 12, 6, 17, 30), now), "1 hour");
        assert_eq!(relative(at(2026, 12, 6, 0, 5), now), "18 hours");
        assert_eq!(relative(at(2026, 12, 5, 23, 0), now), "Yesterday");
        assert_eq!(relative(at(2026, 12, 6, 16, 30), now), "2 hours");
        assert_eq!(relative(at(2026, 12, 6, 18, 29), now), "1 min");
        assert_eq!(relative(at(2026, 12, 4, 12, 0), now), "2 days");
        assert_eq!(relative(at(2026, 11, 30, 12, 0), now), "6 days");
        assert_eq!(relative(at(2026, 11, 29, 23, 0), now), "29/11");
        assert_eq!(relative(at(2026, 11, 29, 12, 0), now), "29/11");
        assert_eq!(relative(at(2025, 12, 29, 12, 0), now), "29/12/25");
        // Shortly after midnight, an hour-old message is from yesterday.
        let early = at(2026, 12, 7, 0, 30);
        assert_eq!(relative(at(2026, 12, 6, 23, 0), early), "Yesterday");
        assert_eq!(relative(at(2026, 12, 7, 0, 10), early), "20 mins");
    }

    /// The Vietnamese forms: "Hôm nay", "Hôm qua", "T6 04/12/2026", "Vừa xong", "5 phút", "3 giờ", "2 ngày".
    #[test]
    fn vietnamese_formats() {
        use crate::i18n::{Lang, with_lang};
        with_lang(Lang::Vi, || {
            let today = date(2026, 12, 6); // a Sunday
            assert_eq!(day_label(today, today), "Hôm nay");
            assert_eq!(day_label(date(2026, 12, 5), today), "Hôm qua");
            assert_eq!(day_label(date(2026, 12, 4), today), "T6 04/12/2026");
            assert_eq!(day_label(date(2026, 12, 1), today), "T3 01/12/2026");
            assert_eq!(day_label(date(2026, 11, 29), today), "CN 29/11/2026");
            assert_eq!(
                time_separator(at(2026, 12, 6, 15, 38), today),
                "15:38 Hôm nay"
            );
            let now = at(2026, 12, 6, 18, 30);
            assert_eq!(relative(at(2026, 12, 6, 18, 30), now), "Vừa xong");
            assert_eq!(relative(at(2026, 12, 6, 18, 25), now), "5 phút");
            assert_eq!(relative(at(2026, 12, 6, 15, 30), now), "3 giờ");
            assert_eq!(relative(at(2026, 12, 5, 23, 0), now), "Hôm qua");
            assert_eq!(relative(at(2026, 12, 4, 12, 0), now), "2 ngày");
            assert_eq!(relative(at(2026, 12, 1, 12, 0), now), "5 ngày");
            // Dates are the same in both languages.
            assert_eq!(relative(at(2026, 11, 29, 12, 0), now), "29/11");
            assert_eq!(relative(at(2025, 12, 29, 12, 0), now), "29/12/25");
        });
    }

    /// Every label in the English forms still reads as before.
    #[test]
    fn english_is_the_default() {
        assert_eq!(crate::i18n::language(), crate::i18n::Lang::En);
    }
}
