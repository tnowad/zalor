//! The one place where numbers, sizes, dates and times become text. A test
//! (`ui_guard_tests::locale`) finds screens that format one on their own.
//!
//! Vietnamese writes a decimal comma. Dates are day, month, year and times have 24 hours in
//! both languages: the order Vietnamese users read, and English readers are not misled by it.

use chrono::{Datelike, Timelike};

use crate::i18n::{Lang, language};

fn localized(number: String) -> String {
    if language() == Lang::Vi {
        number.replace('.', ",")
    } else {
        number
    }
}

/// `3.5`, or `3,5` in Vietnamese.
pub fn decimal(value: f64, places: usize) -> String {
    localized(format!("{value:.places$}"))
}

/// The size of a file as the official client shows it: "3.19 MB".
pub fn size(bytes: u64) -> String {
    localized(zalor_model::human_size(bytes))
}

/// The size of stored data, in binary units as the disk counts them: "12.3 MB".
pub fn disk_size(bytes: u64) -> String {
    localized(zalor_model::storage::format_bytes(bytes))
}

/// `14:05`.
pub fn clock(at: &impl Timelike) -> String {
    format!("{:02}:{:02}", at.hour(), at.minute())
}

/// `05/12/2026`.
pub fn date(day: &impl Datelike) -> String {
    format!("{}/{}", day_month(day), day.year())
}

/// `05/12`.
pub fn day_month(day: &impl Datelike) -> String {
    format!("{:02}/{:02}", day.day(), day.month())
}

/// `05/12/26`.
pub fn date_short_year(day: &impl Datelike) -> String {
    format!("{}/{:02}", day_month(day), day.year().rem_euclid(100))
}

/// `14:05 05/12/2026`.
pub fn clock_date(at: &(impl Datelike + Timelike)) -> String {
    format!("{} {}", clock(at), date(at))
}

/// `05/12/2026 14:05`.
pub fn date_clock(at: &(impl Datelike + Timelike)) -> String {
    format!("{} {}", date(at), clock(at))
}

/// `14:05 05/12`.
pub fn clock_day(at: &(impl Datelike + Timelike)) -> String {
    format!("{} {}", clock(at), day_month(at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::with_lang;

    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(with_lang(Lang::En, || size(3_190_000)), "3.19 MB");
        assert_eq!(with_lang(Lang::Vi, || size(3_190_000)), "3,19 MB");
        assert_eq!(with_lang(Lang::Vi, || disk_size(1536)), "1,5 KB");
        assert_eq!(with_lang(Lang::En, || decimal(12.34, 1)), "12.3");
        assert_eq!(with_lang(Lang::Vi, || decimal(12.34, 1)), "12,3");
    }

    #[test]
    fn dates_and_times() {
        let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
            .unwrap()
            .and_hms_opt(9, 7, 59)
            .unwrap();
        assert_eq!(clock_date(&at), "09:07 05/01/2026");
        assert_eq!(clock_day(&at), "09:07 05/01");
        assert_eq!(date_short_year(&at), "05/01/26");
    }
}
