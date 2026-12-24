//! Dates and times as the export shows them.

use chrono::{DateTime, FixedOffset, Local, NaiveDate, TimeZone as _, Utc};

pub(crate) fn at(ms: i64, offset: Option<i32>) -> DateTime<FixedOffset> {
    let utc = Utc.timestamp_millis_opt(ms).single().unwrap_or_default();
    match offset.and_then(FixedOffset::east_opt) {
        Some(zone) => utc.with_timezone(&zone),
        None => utc.with_timezone(&Local).fixed_offset(),
    }
}

/// The start (ms) of the day `YYYY-MM-DD`, or of the day after it with `after`, in the zone of
/// `offset` (`None` for this computer's): the two ends of a date range.
pub fn parse_date(text: &str, after: bool, offset: Option<i32>) -> Option<i64> {
    let mut day = NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()?;
    if after {
        day = day.succ_opt()?;
    }
    let midnight = day.and_hms_opt(0, 0, 0)?;
    match offset.and_then(FixedOffset::east_opt) {
        Some(zone) => zone.from_local_datetime(&midnight).earliest(),
        None => Local
            .from_local_datetime(&midnight)
            .earliest()
            .map(|t| t.fixed_offset()),
    }
    .map(|t| t.timestamp_millis())
}
