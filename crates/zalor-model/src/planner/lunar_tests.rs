use super::*;

/// The published year table of Hồ Ngọc Đức's Vietnamese calendar for the lunar years 1900 to
/// 2100 (as carried by the MIT-licensed npm package `vietnamese-lunar` 2.3.0), one word a year:
/// the days from 1 January to Tết (bits 17 up), the leap month's length (bit 16: 30 days), the
/// twelve ordinary months' lengths (bits 15 to 4, month 1 first) and the leap month (bits 0 to 3).
#[rustfmt::skip]
#[allow(clippy::unreadable_literal, reason = "as published")]
const TABLE: [u32; 201] = [
    0x3c4bd8, 0x624ae0, 0x4ca570, 0x3854d5, 0x5cd260, 0x44d950, 0x315554, 0x5656a0,
    0x409ad0, 0x2a55d2, 0x504ae0, 0x3aa5b6, 0x60a4d0, 0x48d250, 0x33d255, 0x58b540,
    0x42d6a0, 0x2cada2, 0x5295b0, 0x3f4977, 0x644970, 0x4ca4b0, 0x36b4b5, 0x5c6a50,
    0x466d50, 0x312b54, 0x562b60, 0x409570, 0x2c52f2, 0x504970, 0x3a6566, 0x5ed4a0,
    0x48ea50, 0x336a95, 0x585ad0, 0x442b60, 0x2f86e3, 0x5292e0, 0x3dc8d7, 0x62c950,
    0x4cd4a0, 0x35d8a6, 0x5ab550, 0x4656a0, 0x31a5b4, 0x5625d0, 0x4092d0, 0x2ad2b2,
    0x50a950, 0x38b557, 0x5e6ca0, 0x48b550, 0x355355, 0x584da0, 0x42a5b0, 0x2f4573,
    0x5452b0, 0x3ca9a8, 0x60e950, 0x4c6aa0, 0x36aea6, 0x5aab50, 0x464b60, 0x30aae4,
    0x56a570, 0x405260, 0x28f263, 0x4ed940, 0x38db47, 0x5cd6a0, 0x4896d0, 0x344dd5,
    0x5a4ad0, 0x42a4d0, 0x2cd4b4, 0x52b250, 0x3cd558, 0x60b540, 0x4ab5a0, 0x3755a6,
    0x5c95b0, 0x4649b0, 0x30a974, 0x56a4b0, 0x40aa50, 0x29aa52, 0x4e6d20, 0x39ad47,
    0x5eab60, 0x489370, 0x344af5, 0x5a4970, 0x4464b0, 0x2c74a3, 0x50ea50, 0x3d6a58,
    0x6256a0, 0x4aaad0, 0x3696d5, 0x5c92e0, 0x46c960, 0x2ed954, 0x54d4a0, 0x3eda50,
    0x2a7552, 0x4e56a0, 0x38a7a7, 0x5ea5d0, 0x4a92b0, 0x32aab5, 0x58a950, 0x42b4a0,
    0x2cbaa4, 0x50ad50, 0x3c55d9, 0x624ba0, 0x4ca5b0, 0x375176, 0x5c5270, 0x466930,
    0x307934, 0x546aa0, 0x3ead50, 0x2a5b52, 0x504b60, 0x38a6e6, 0x5ea4e0, 0x48d260,
    0x32ea65, 0x56d520, 0x40daa0, 0x2d56a3, 0x5256d0, 0x3c4afb, 0x6249d0, 0x4ca4d0,
    0x37d0b6, 0x5ab250, 0x44b520, 0x2edd25, 0x54b5a0, 0x3e55d0, 0x2a55b2, 0x5049b0,
    0x3aa577, 0x5ea4b0, 0x48aa50, 0x33b255, 0x586d20, 0x40ad60, 0x2d4b63, 0x525370,
    0x3e49e8, 0x60c970, 0x4c54b0, 0x3768a6, 0x5ada50, 0x445aa0, 0x2fa6a4, 0x54aad0,
    0x4052e0, 0x28d2e3, 0x4ec950, 0x38d557, 0x5ed4a0, 0x46d950, 0x325d55, 0x5856a0,
    0x42a6d0, 0x2c55d4, 0x5252b0, 0x3ca9b8, 0x62a930, 0x4ab490, 0x34b6a6, 0x5aad50,
    0x4655a0, 0x2eab64, 0x54a570, 0x4052b0, 0x2ab173, 0x4e6930, 0x386b37, 0x5e6aa0,
    0x48ad50, 0x332ad5, 0x582b60, 0x42a570, 0x2e52e4, 0x50d160, 0x3ae958, 0x60d520,
    0x4ada90, 0x355aa6, 0x5a56d0, 0x462ae0, 0x30a9d4, 0x54a2d0, 0x3ed150, 0x28e952,
    0x4eb520,
];

/// Every month of lunar year `year` as the table has it: month, leap, first day, length.
fn months(year: i32) -> Vec<(u8, bool, i64, u8)> {
    let info = TABLE[usize::try_from(year - 1900).unwrap()];
    let leap = u8::try_from(info & 0xf).unwrap();
    let mut start = day_number(Date::new(year, 1, 1)) + i64::from(info >> 17);
    let mut out = Vec::new();
    for month in 1..=12_u8 {
        let long = info >> (4 + 12 - u32::from(month)) & 1;
        let days = 29 + u8::try_from(long).unwrap();
        out.push((month, false, start, days));
        start += i64::from(days);
        if month == leap {
            let days = 29 + u8::try_from(info >> 16 & 1).unwrap();
            out.push((month, true, start, days));
            start += i64::from(days);
        }
    }
    out
}

#[test]
fn every_day_from_1900_to_2100_is_as_the_published_tables_say() {
    let mut wrong = Vec::new();
    for year in 1900..=2100 {
        for (month, leap, start, days) in months(year) {
            for day in 1..=days {
                let date = date_of(start + i64::from(day) - 1);
                if !YEARS.contains(&date.year) {
                    continue;
                }
                let want = LunarDate {
                    year,
                    month,
                    day,
                    leap,
                };
                if to_lunar(date) != Some(want) || to_solar(want) != Some(date) {
                    wrong.push((date, want, to_lunar(date)));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} days differ, first: {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(8)]
    );
}

#[test]
fn the_holidays_fall_where_they_are_known_to() {
    let on = |y, m, d| holiday(Date::new(y, m, d));
    // Tết 2026 was 17 February, Giỗ Tổ 26 April, Trung Thu 25 September.
    assert_eq!(on(2026, 2, 17), Some(Holiday::Tet));
    assert_eq!(on(2026, 2, 16), Some(Holiday::NewYearsEve));
    assert_eq!(on(2026, 4, 26), Some(Holiday::HungKings));
    assert_eq!(on(2026, 9, 25), Some(Holiday::MidAutumn));
    assert_eq!(on(2025, 1, 29), Some(Holiday::Tet));
    // Vietnam's Tết and China's differ in 1985 (21 January).
    assert_eq!(on(1985, 1, 21), Some(Holiday::Tet));
}

#[test]
fn what_is_not_there_is_none() {
    assert_eq!(to_lunar(Date::new(1899, 12, 31)), None);
    assert_eq!(to_lunar(Date::new(2101, 1, 1)), None);
    // 2026 has no leap month; 2025 has a leap sixth.
    let leap = |year, month| {
        to_solar(LunarDate {
            year,
            month,
            day: 1,
            leap: true,
        })
    };
    assert_eq!(leap(2026, 6), None);
    assert_eq!(leap(2025, 6), Some(Date::new(2025, 7, 25)));
}
