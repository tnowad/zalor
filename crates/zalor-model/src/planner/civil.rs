//! Civil dates and times without a time zone: day numbers since 1970-01-01.

use crate::contacts::Date;

pub const DAY_MS: i64 = 86_400_000;
pub const MINUTE_MS: i64 = 60_000;

/// Days since 1970-01-01 (H. Hinnant's `days_from_civil`).
pub fn day_number(d: Date) -> i64 {
    let m = i64::from(d.month);
    let y = i64::from(d.year) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + i64::from(d.day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day number.
pub fn date_of(day: i64) -> Date {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Date::new(
        i32::try_from(y).unwrap_or(0),
        u8::try_from(m).unwrap_or(1),
        u8::try_from(d).unwrap_or(1),
    )
}

/// Whether there is such a date.
pub fn valid(d: Date) -> bool {
    (1..=12).contains(&d.month) && d.day >= 1 && date_of(day_number(d)) == d
}

/// 0 = Monday .. 6 = Sunday.
pub fn weekday(day: i64) -> u8 {
    // 1970-01-01 was a Thursday.
    u8::try_from((day + 3).rem_euclid(7)).unwrap_or(0)
}

/// A local date and time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Local {
    /// Milliseconds since 1970-01-01 00:00 of the local clock.
    pub ms: i64,
}

impl Local {
    pub fn new(date: Date, hour: u8, minute: u8) -> Self {
        Self {
            ms: day_number(date) * DAY_MS
                + (i64::from(hour) * 60 + i64::from(minute)) * MINUTE_MS,
        }
    }

    pub fn date(self) -> Date {
        date_of(self.day())
    }

    pub fn day(self) -> i64 {
        self.ms.div_euclid(DAY_MS)
    }

    /// Minutes after midnight.
    pub fn minute_of_day(self) -> u16 {
        u16::try_from(self.ms.rem_euclid(DAY_MS) / MINUTE_MS).unwrap_or(0)
    }
}

/// The offset of the device's time zone from UTC, in seconds, at an instant (Unix ms).
pub type Zone<'a> = &'a dyn Fn(i64) -> i32;

/// The local time of the instant `utc_ms`.
pub fn to_local(utc_ms: i64, zone: Zone<'_>) -> Local {
    Local {
        ms: utc_ms.saturating_add(i64::from(zone(utc_ms)) * 1000),
    }
}

/// The instant of a local time. A time the clocks skip or repeat lands within the hour.
pub fn to_utc(local: Local, zone: Zone<'_>) -> i64 {
    let guess = local.ms - i64::from(zone(local.ms)) * 1000;
    local.ms - i64::from(zone(guess)) * 1000
}
