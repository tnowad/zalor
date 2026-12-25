//! The Vietnamese lunar calendar (âm lịch), computed: new moons and the sun's longitude at
//! the meridian its calendar goes by (UTC+7 since 1968, UTC+8 before) (the method of Hồ Ngọc Đức, after J. Meeus, chapters 25 and
//! 49). A month starts on the
//! day of a new moon, month 11 holds the winter solstice, and in a year of 13 months the first
//! one without a principal solar term is the leap month. Tested against the published tables for
//! 1900 to 2100.

use super::civil::{date_of, day_number};
use crate::contacts::Date;

/// The solar years [`to_lunar`] answers for.
pub const YEARS: std::ops::RangeInclusive<i32> = 1900..=2100;

/// A day of the lunar calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LunarDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    /// The second month of this number.
    pub leap: bool,
}

/// The Julian day number of 1970-01-01.
const JD_EPOCH: i64 = 2_440_588;
/// The mean length of a lunation in days.
const LUNATION: f64 = 29.530_588_861;
/// The new moon the lunations are counted from (6 January 2000).
const FIRST_MOON: f64 = 2_451_550.097_66;
/// The offset from UTC the calendar of Vietnam was worked out for at the Julian day `jd`, as a
/// part of a day: the meridian of China (UTC+8) until 1967, UTC+7 since.
fn zone(jd: f64) -> f64 {
    // 1 January 1968.
    if jd < 2_439_856.5 {
        8.0 / 24.0
    } else {
        7.0 / 24.0
    }
}

/// Terrestrial time less universal time in seconds in the year `y` (Espenak and Meeus).
fn delta_t(y: f64) -> f64 {
    let poly = |t: f64, c: &[f64]| c.iter().rev().fold(0.0, |sum, c| sum * t + c);
    if y < 1920.0 {
        poly(
            y - 1900.0,
            &[-2.79, 1.494_119, -0.059_893_9, 0.006_196_6, -0.000_197],
        )
    } else if y < 1941.0 {
        poly(y - 1920.0, &[21.20, 0.844_93, -0.076_100, 0.002_093_6])
    } else if y < 1961.0 {
        poly(y - 1950.0, &[29.07, 0.407, -1.0 / 233.0, 1.0 / 2547.0])
    } else if y < 1986.0 {
        poly(y - 1975.0, &[45.45, 1.067, -1.0 / 260.0, -1.0 / 718.0])
    } else if y < 2005.0 {
        let c = [
            63.86,
            0.3345,
            -0.060_374,
            0.001_727_5,
            0.000_651_814,
            0.000_023_735_99,
        ];
        poly(y - 2000.0, &c)
    } else if y < 2050.0 {
        poly(y - 2000.0, &[62.92, 0.322_17, 0.005_589])
    } else {
        let u = (y - 1820.0) / 100.0;
        -20.0 + 32.0 * u * u - 0.5628 * (2150.0 - y)
    }
}

/// The multiples of the sun's and moon's anomalies, the moon's latitude argument, the power of
/// the eccentricity and the size in days of each term of a new moon (Meeus, chapter 49).
#[rustfmt::skip]
const TERMS: [(f64, f64, f64, i32, f64); 24] = [
    (0.0, 1.0, 0.0, 0, -0.407_20), (1.0, 0.0, 0.0, 1, 0.172_41), (0.0, 2.0, 0.0, 0, 0.016_08),
    (0.0, 0.0, 2.0, 0, 0.010_39), (-1.0, 1.0, 0.0, 1, 0.007_39), (1.0, 1.0, 0.0, 1, -0.005_14),
    (2.0, 0.0, 0.0, 2, 0.002_08), (0.0, 1.0, -2.0, 0, -0.001_11), (0.0, 1.0, 2.0, 0, -0.000_57),
    (1.0, 2.0, 0.0, 1, 0.000_56), (0.0, 3.0, 0.0, 0, -0.000_42), (1.0, 0.0, 2.0, 1, 0.000_42),
    (1.0, 0.0, -2.0, 1, 0.000_38), (-1.0, 2.0, 0.0, 1, -0.000_24), (2.0, 1.0, 0.0, 0, -0.000_07),
    (0.0, 2.0, -2.0, 0, 0.000_04), (3.0, 0.0, 0.0, 0, 0.000_04), (1.0, 1.0, -2.0, 0, 0.000_03),
    (0.0, 2.0, 2.0, 0, 0.000_03), (1.0, 1.0, 2.0, 0, -0.000_03), (-1.0, 1.0, 2.0, 0, 0.000_03),
    (-1.0, 1.0, -2.0, 0, -0.000_02), (1.0, 3.0, 0.0, 0, -0.000_02), (0.0, 4.0, 0.0, 0, 0.000_02),
];

/// The planetary terms: angle, its change a lunation and size in days.
#[rustfmt::skip]
const PLANETS: [(f64, f64, f64); 14] = [
    (299.77, 0.107_408, 0.000_325), (251.88, 0.016_321, 0.000_165),
    (251.83, 26.651_886, 0.000_164), (349.42, 36.412_478, 0.000_126),
    (84.66, 18.206_239, 0.000_110), (141.74, 53.303_771, 0.000_062),
    (207.14, 2.453_732, 0.000_060), (154.84, 7.306_860, 0.000_056),
    (34.52, 27.261_239, 0.000_047), (207.19, 0.121_824, 0.000_042),
    (291.34, 1.844_379, 0.000_040), (161.72, 24.198_154, 0.000_037),
    (239.56, 25.513_099, 0.000_035), (331.55, 3.592_518, 0.000_023),
];

/// The new moons on which the printed calendars differ from this computation, as (computed
/// day, printed day): all but 1925's fall within ten minutes of midnight.
const PRINTED: [(i64, i64); 6] = [
    (2_417_325, 2_417_324), // April 1906
    (2_420_455, 2_420_454), // November 1914
    (2_420_898, 2_420_897), // February 1916
    (2_422_640, 2_422_639), // November 1920
    (2_424_175, 2_424_176), // January 1925
    (2_471_396, 2_471_395), // May 2054
];

/// The day (at [`zone`]'s meridian) of the `k`th new moon since January 2000.
#[expect(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
#[expect(clippy::many_single_char_names, reason = "the names of the formula")]
fn new_moon(k: i64) -> i64 {
    let k = k as f64;
    let t = k / 1236.85;
    let (t2, t3, t4) = (t * t, t * t * t, t * t * t * t);
    let dr = std::f64::consts::PI / 180.0;
    let s = |deg: f64| (deg * dr).sin();
    let mean = 2_451_550.097_66 + LUNATION * k + 0.000_154_37 * t2 - 0.000_000_150 * t3
        + 0.000_000_000_73 * t4;
    let e = 1.0 - 0.002_516 * t - 0.000_007_4 * t2;
    let sun = 2.5534 + 29.105_356_70 * k - 0.000_001_4 * t2 - 0.000_000_11 * t3;
    let moon =
        201.5643 + 385.816_935_28 * k + 0.010_758_2 * t2 + 0.000_012_38 * t3 - 0.000_000_058 * t4;
    let lat =
        160.7108 + 390.670_502_84 * k - 0.001_611_8 * t2 - 0.000_002_27 * t3 + 0.000_000_011 * t4;
    let node = 124.7746 - 1.563_755_88 * k + 0.002_067_2 * t2 + 0.000_002_15 * t3;
    let mut c = -0.000_17 * s(node);
    for (a, b, f, power, size) in TERMS {
        c += size * e.powi(power) * s(a * sun + b * moon + f * lat);
    }
    for (i, (at, rate, size)) in PLANETS.into_iter().enumerate() {
        let drift = if i == 0 { -0.009_173 * t2 } else { 0.0 };
        c += size * s(at + rate * k + drift);
    }
    let jd = mean + c - delta_t(2000.0 + 100.0 * t) / 86_400.0;
    let day = (jd + 0.5 + zone(jd)).floor() as i64;
    PRINTED
        .iter()
        .find_map(|(computed, printed)| (*computed == day).then_some(*printed))
        .unwrap_or(day)
}

/// Which twelfth of the ecliptic (0 from the March equinox) the sun is in as day `jd` begins.
#[expect(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn sun_sector(jd: i64) -> i64 {
    let ut = jd as f64 - 0.5 - zone(jd as f64);
    let tt = ut + delta_t(2000.0 + (ut - 2_451_545.0) / 365.25) / 86_400.0;
    let t = (tt - 2_451_545.0) / 36_525.0;
    let t2 = t * t;
    let dr = std::f64::consts::PI / 180.0;
    let m = (357.529_10 + 35_999.050_30 * t - 0.000_155_9 * t2 - 0.000_000_48 * t * t2) * dr;
    let mean = 280.466_45 + 36_000.769_83 * t + 0.000_303_2 * t2;
    let centre = (1.914_600 - 0.004_817 * t - 0.000_014 * t2) * m.sin()
        + (0.019_993 - 0.000_101 * t) * (2.0 * m).sin()
        + 0.000_290 * (3.0 * m).sin();
    let nutation = -0.005_69 - 0.004_78 * ((125.04 - 1934.136 * t) * dr).sin();
    ((mean + centre + nutation).rem_euclid(360.0) / 30.0).floor() as i64
}

#[expect(clippy::cast_possible_truncation)]
fn lunations(jd: f64) -> i64 {
    ((jd - FIRST_MOON) / LUNATION).floor() as i64
}

fn jd_of(d: Date) -> i64 {
    day_number(d) + JD_EPOCH
}

/// The first day of the 11th lunar month of the solar year `year`.
fn month_11(year: i32) -> i64 {
    #[expect(clippy::cast_precision_loss)]
    let k = lunations(jd_of(Date::new(year, 12, 31)) as f64);
    let start = new_moon(k);
    if sun_sector(start) >= 9 {
        new_moon(k - 1)
    } else {
        start
    }
}

/// Which month after the 11th month starting on `a11` is the leap one.
fn leap_offset(a11: i64) -> i64 {
    #[expect(clippy::cast_precision_loss)]
    let k = lunations(a11 as f64 + 0.5 * LUNATION);
    let mut i = 1;
    let mut arc = sun_sector(new_moon(k + i));
    loop {
        let last = arc;
        i += 1;
        arc = sun_sector(new_moon(k + i));
        if arc == last || i >= 14 {
            return i - 1;
        }
    }
}

/// The lunar date of a solar one; `None` outside [`YEARS`].
pub fn to_lunar(date: Date) -> Option<LunarDate> {
    if !YEARS.contains(&date.year) {
        return None;
    }
    let jd = jd_of(date);
    #[expect(clippy::cast_precision_loss)]
    let k = lunations(jd as f64);
    let mut start = new_moon(k + 1);
    if start > jd {
        start = new_moon(k);
    }
    if start > jd {
        start = new_moon(k - 1);
    }
    let mut a11 = month_11(date.year);
    let mut b11 = a11;
    let mut year = date.year;
    if a11 >= start {
        a11 = month_11(date.year - 1);
    } else {
        year += 1;
        b11 = month_11(date.year + 1);
    }
    let diff = (start - a11) / 29;
    let mut leap = false;
    let mut month = diff + 11;
    if b11 - a11 > 365 {
        let at = leap_offset(a11);
        if diff >= at {
            month = diff + 10;
            leap = diff == at;
        }
    }
    if month > 12 {
        month -= 12;
    }
    if month >= 11 && diff < 4 {
        year -= 1;
    }
    Some(LunarDate {
        year,
        month: u8::try_from(month).ok()?,
        day: u8::try_from(jd - start + 1).ok()?,
        leap,
    })
}

/// The solar date of a lunar one; `None` when there is no such day (a 30th of a short month, a
/// leap month the year does not have) or it is outside [`YEARS`].
pub fn to_solar(lunar: LunarDate) -> Option<Date> {
    let LunarDate {
        year,
        month,
        day,
        leap,
    } = lunar;
    if !(1..=12).contains(&month) || !(1..=30).contains(&day) || !(1899..=2101).contains(&year) {
        return None;
    }
    let (a11, b11) = if month < 11 {
        (month_11(year - 1), month_11(year))
    } else {
        (month_11(year), month_11(year + 1))
    };
    #[expect(clippy::cast_precision_loss)]
    let k = lunations(a11 as f64 + 0.5 * LUNATION);
    let month = i64::from(month);
    let mut offset = (month - 11).rem_euclid(12);
    if b11 - a11 > 365 {
        let at = leap_offset(a11);
        let leap_month = (at - 2).rem_euclid(12);
        if leap && month != leap_month {
            return None;
        }
        if leap || offset >= at {
            offset += 1;
        }
    } else if leap {
        return None;
    }
    let jd = new_moon(k + offset) + i64::from(day) - 1;
    let date = date_of(jd - JD_EPOCH);
    (to_lunar(date) == Some(lunar)).then_some(date)
}

/// A day people mark by the lunar calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holiday {
    /// Mùng 1 to 3 of the first month.
    Tet,
    /// The last day of the year.
    NewYearsEve,
    /// 15/1.
    FirstFullMoon,
    /// 10/3.
    HungKings,
    /// 5/5.
    DoanNgo,
    /// 15/7.
    VuLan,
    /// 15/8.
    MidAutumn,
    /// 23/12.
    KitchenGods,
    /// The first day of another month.
    NewMoon,
    /// The 15th of another month.
    FullMoon,
}

/// The lunar holiday of a solar day, if it is one.
pub fn holiday(date: Date) -> Option<Holiday> {
    let l = to_lunar(date)?;
    let special = if l.leap {
        None
    } else {
        match (l.day, l.month) {
            (1..=3, 1) => Some(Holiday::Tet),
            (15, 1) => Some(Holiday::FirstFullMoon),
            (10, 3) => Some(Holiday::HungKings),
            (5, 5) => Some(Holiday::DoanNgo),
            (15, 7) => Some(Holiday::VuLan),
            (15, 8) => Some(Holiday::MidAutumn),
            (23, 12) => Some(Holiday::KitchenGods),
            (29 | 30, 12) => {
                let next = to_lunar(date_of(day_number(date) + 1))?;
                (next.month == 1 && next.day == 1).then_some(Holiday::NewYearsEve)
            }
            _ => None,
        }
    };
    special.or(match l.day {
        1 => Some(Holiday::NewMoon),
        15 => Some(Holiday::FullMoon),
        _ => None,
    })
}

#[cfg(test)]
#[path = "lunar_tests.rs"]
mod tests;
