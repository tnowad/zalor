//! Dates and times written in words, in Vietnamese and English: "mai 3h chiều", "thứ 6 tuần sau
//! 9h", "20/1 lúc 14:00", "tomorrow 5pm", "15/7 âm". Read on this device only.
//!
//! [`quick_entry`] takes what the user typed to make a reminder, and believes any hint.
//! [`in_message`] looks into a message somebody wrote, and only answers when the words can hardly
//! mean anything else, with a time that is still to come.

use super::civil::{DAY_MS, Local, date_of, day_number, valid, weekday};
use super::lunar::{self, LunarDate};
use crate::contacts::Date;

/// The hour given to a day that was named without one.
pub const DEFAULT_HOUR: u8 = 9;

/// Words read at most: a date further into a long text is not looked for.
const MAX_WORDS: usize = 200;

/// What a text says about when.
#[derive(Clone, PartialEq, Eq)]
pub struct Phrase {
    pub when: Local,
    /// A time of day was named (else [`DEFAULT_HOUR`]).
    pub timed: bool,
    /// The date was named by the lunar calendar.
    pub lunar: bool,
    /// The text without the words that say when.
    pub rest: String,
    /// What is not sure enough to be taken as said.
    pub doubt: Option<Doubt>,
}

/// Why a text's time must not be taken as it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// A date that no calendar has ("31/4").
    NoSuchDate,
    /// A bare small hour ("at 5"): it was read as the morning's, the afternoon's is as likely.
    HalfOfDay,
}

zalo_redact::redacted_debug!(struct Phrase { when, timed, lunar });

/// What the user typed into the quick entry field; `None` when it names no time still to come.
pub fn quick_entry(text: &str, now: Local) -> Option<Phrase> {
    read(text, now)
        .filter(|(p, _)| p.when > now || p.doubt.is_some())
        .map(|(p, _)| p)
}

/// A date in a message, to offer a reminder of.
pub fn in_message(text: &str, now: Local) -> Option<Phrase> {
    read(text, now)
        .filter(|(p, sure)| {
            *sure && p.doubt.is_none() && p.when > now && p.when.ms - now.ms < 400 * DAY_MS
        })
        .map(|(p, _)| p)
}

struct Word {
    /// Lower case, without the punctuation around it.
    text: String,
    used: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Morning,
    Noon,
    Afternoon,
    Evening,
    Night,
}

struct Reader {
    words: Vec<Word>,
    doubt: Option<Doubt>,
}

impl Reader {
    fn word(&self, i: usize) -> &str {
        self.words
            .get(i)
            .filter(|w| !w.used)
            .map_or("", |w| w.text.as_str())
    }

    /// Whether the words from `i` are `phrase` (words split by spaces).
    fn is(&self, i: usize, phrase: &str) -> bool {
        phrase
            .split(' ')
            .enumerate()
            .all(|(n, w)| self.word(i + n) == w)
    }

    /// The first of `phrases` found anywhere: where it starts and how many words it has.
    fn find(&self, phrases: &[&str]) -> Option<(usize, usize)> {
        (0..self.words.len()).find_map(|i| {
            phrases
                .iter()
                .find(|p| self.is(i, p))
                .map(|p| (i, p.split(' ').count()))
        })
    }

    fn take(&mut self, at: usize, n: usize) {
        for w in self.words.iter_mut().skip(at).take(n) {
            w.used = true;
        }
    }

    /// Takes the first of `phrases` anywhere; whether one was there.
    fn eat(&mut self, phrases: &[&str]) -> bool {
        let found = self.find(phrases);
        if let Some((i, n)) = found {
            self.take(i, n);
        }
        found.is_some()
    }
}

fn number(s: &str, max: u32) -> Option<u32> {
    (!s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
        .filter(|n| *n <= max)
}

/// A clock written in one word: "3h", "3h30", "15:00", "5pm", "5:30pm", "3g". Returns hour,
/// minute, the am/pm said (true = pm) and whether it was written with a colon.
fn clock(s: &str) -> Option<(u32, u32, Option<bool>, bool)> {
    let (s, half) = match (s.strip_suffix("am"), s.strip_suffix("pm")) {
        (Some(rest), _) => (rest, Some(false)),
        (_, Some(rest)) => (rest, Some(true)),
        _ => (s, None),
    };
    let max = if half.is_some() { 12 } else { 24 };
    if let Some((h, m)) = s.split_once(':') {
        let m = (m.len() == 2).then(|| number(m, 59)).flatten()?;
        return Some((number(h, max)?, m, half, true));
    }
    for mark in ["giờ", "gio", "h", "g"] {
        if let Some((h, m)) = s.split_once(mark) {
            let m = match m {
                "" => 0,
                m => number(m.strip_suffix('p').unwrap_or(m), 59)?,
            };
            return Some((number(h, max)?, m, half, false));
        }
    }
    half.and_then(|_| Some((number(s, max)?, 0, half, false)))
}

/// "20/1", "20/1/2027", "20-1-2027".
fn slashed(s: &str) -> Option<(u32, u32, Option<i32>)> {
    let sep = if s.contains('/') { '/' } else { '-' };
    let parts: Vec<&str> = s.split(sep).collect();
    // A dash without a year is a range ("3-4 người").
    if !(2..=3).contains(&parts.len()) || (sep == '-' && parts.len() == 2) {
        return None;
    }
    let year = match parts.get(2) {
        None => None,
        Some(y) => Some(match number(y, 2100)? {
            n @ 0..100 => 2000 + i32::try_from(n).ok()?,
            n => i32::try_from(n).ok().filter(|n| *n >= 1900)?,
        }),
    };
    let day = number(parts[0], 31).filter(|d| *d > 0)?;
    let month = number(parts[1], 12).filter(|m| *m > 0)?;
    Some((day, month, year))
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const MONTHS_LONG: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

fn month_name(s: &str) -> Option<u32> {
    let at = MONTHS
        .iter()
        .position(|m| *m == s)
        .or_else(|| MONTHS_LONG.iter().position(|m| *m == s))?;
    u32::try_from(at + 1).ok()
}

/// "20", "20th", "1st".
fn ordinal(s: &str) -> Option<u32> {
    let s = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|x| s.strip_suffix(x))
        .unwrap_or(s);
    number(s, 31).filter(|d| *d > 0)
}

/// The weekday names with 0 = Monday.
const WEEKDAYS: [&[&str]; 7] = [
    &[
        "thứ 2",
        "thứ hai",
        "thu 2",
        "thu hai",
        "t2",
        "monday",
        "mon",
    ],
    &["thứ 3", "thứ ba", "thu 3", "thu ba", "t3", "tuesday", "tue"],
    &["thứ 4", "thứ tư", "thu 4", "thu tu", "t4", "wednesday"],
    &[
        "thứ 5",
        "thứ năm",
        "thu 5",
        "thu nam",
        "t5",
        "thursday",
        "thu",
    ],
    &[
        "thứ 6",
        "thứ sáu",
        "thu 6",
        "thu sau",
        "t6",
        "friday",
        "fri",
    ],
    &["thứ 7", "thứ bảy", "thu 7", "thu bay", "t7", "saturday"],
    &["chủ nhật", "chu nhat", "cn", "sunday"],
];

const NEXT_WEEK: &[&str] = &[
    "tuần sau",
    "tuần tới",
    "tuần kế",
    "tuan sau",
    "tuan toi",
    "next week",
];

/// The day named, how it was named and how sure that is.
struct Day {
    date: Date,
    lunar: bool,
    sure: bool,
}

impl Day {
    fn sure(date: Date) -> Self {
        Self {
            date,
            lunar: false,
            sure: true,
        }
    }
}

/// The next lunar day `day` (of `month`, or of any month) on or after `from`.
fn next_lunar(from: i64, day: u8, month: Option<u8>) -> Option<Date> {
    (0..400).find_map(|n| {
        let date = date_of(from + n);
        let l = lunar::to_lunar(date)?;
        (l.day == day && month.is_none_or(|m| m == l.month && !l.leap)).then_some(date)
    })
}

/// A written day and month, in the year given or else the next one still to come.
fn dated(day: u32, month: u32, year: Option<i32>, today: Date, is_lunar: bool) -> Option<Date> {
    let day = u8::try_from(day).ok()?;
    let month = u8::try_from(month).ok()?;
    let make = |year: i32| {
        if is_lunar {
            lunar::to_solar(LunarDate {
                year,
                month,
                day,
                leap: false,
            })
        } else {
            let date = Date::new(year, month, day);
            valid(date).then_some(date)
        }
    };
    if let Some(year) = year {
        return make(year);
    }
    let from = if is_lunar {
        lunar::to_lunar(today)?.year
    } else {
        today.year
    };
    (from..from + 5)
        .filter_map(make)
        .find(|d| day_number(*d) >= day_number(today))
}

#[expect(
    clippy::too_many_lines,
    reason = "one way of naming a day after another"
)]
fn read_day(r: &mut Reader, now: Local) -> Option<Day> {
    let today = now.day();
    let day = |n: i64| Some(Day::sure(date_of(today + n)));

    // A date in figures.
    let written = (0..r.words.len()).find_map(|i| slashed(r.word(i)).map(|d| (i, d)));
    if let Some((i, (d, m, year))) = written {
        let before = i.checked_sub(1).map_or("", |b| r.word(b)).to_owned();
        let is_lunar = ["âm", "al", "âl"].contains(&r.word(i + 1)) || r.is(i + 1, "âm lịch");
        let Some(date) = dated(d, m, year, now.date(), is_lunar) else {
            r.doubt = Some(Doubt::NoSuchDate);
            return None;
        };
        r.take(i, 1);
        if is_lunar {
            r.take(
                i + 1,
                if r.word(i + 1) == "âm" && r.word(i + 2) == "lịch" {
                    2
                } else {
                    1
                },
            );
        }
        let said = ["ngày", "ngay", "on", "hôm", "vào"].contains(&before.as_str());
        if said {
            r.take(i - 1, 1);
        }
        return Some(Day {
            date,
            lunar: is_lunar,
            // "1/2" alone is a half.
            sure: said || is_lunar || year.is_some(),
        });
    }

    // "ngày 20 tháng 1", "20 tháng 1".
    for i in 0..r.words.len() {
        if !["tháng", "thang"].contains(&r.word(i + 1)) {
            continue;
        }
        let (Some(d), Some(m)) = (number(r.word(i), 31), number(r.word(i + 2), 12)) else {
            continue;
        };
        let mut n = 3;
        let year = ["năm", "nam"]
            .contains(&r.word(i + 3))
            .then(|| number(r.word(i + 4), 2100))
            .flatten()
            .and_then(|y| i32::try_from(y).ok())
            .filter(|y| *y >= 1900);
        if year.is_some() {
            n = 5;
        }
        let is_lunar = r.is(i + n, "âm lịch");
        if is_lunar {
            n += 2;
        }
        let Some(date) = dated(d, m, year, now.date(), is_lunar) else {
            r.doubt = Some(Doubt::NoSuchDate);
            return None;
        };
        r.take(i, n);
        if i > 0 && ["ngày", "ngay", "mùng", "mồng"].contains(&r.word(i - 1)) {
            r.take(i - 1, 1);
        }
        return Some(Day {
            date,
            lunar: is_lunar,
            sure: true,
        });
    }

    // "20 jan", "january 20th".
    for i in 0..r.words.len() {
        let pair = month_name(r.word(i))
            .zip(ordinal(r.word(i + 1)))
            .or_else(|| month_name(r.word(i + 1)).zip(ordinal(r.word(i))));
        if let Some((m, d)) = pair {
            let year = number(r.word(i + 2), 2100)
                .and_then(|y| i32::try_from(y).ok())
                .filter(|y| *y >= 1900);
            let Some(date) = dated(d, m, year, now.date(), false) else {
                r.doubt = Some(Doubt::NoSuchDate);
                return None;
            };
            r.take(i, if year.is_some() { 3 } else { 2 });
            return Some(Day::sure(date));
        }
    }

    if r.eat(&["ngày kia", "ngay kia", "ngày mốt", "day after tomorrow"]) {
        return day(2);
    }
    if r.eat(&["ngày mai", "ngay mai", "sớm mai", "tomorrow", "tmr", "tmrw"]) {
        return day(1);
    }
    // "tối mai", "mai lúc ...": "mai" after a part of the day. The part stays to be read.
    for part in [
        "sáng", "trưa", "chiều", "tối", "đêm", "sang", "chieu", "toi",
    ] {
        for (next, days) in [("mai", 1), ("nay", 0), ("mốt", 2)] {
            if let Some((i, _)) = r.find(&[&format!("{part} {next}")]) {
                r.take(i + 1, 1);
                return day(days);
            }
        }
    }
    if r.eat(&["hôm nay", "hom nay", "today", "tonight"]) {
        // "tonight" also names the evening.
        let tonight = r.words.iter().any(|w| w.used && w.text == "tonight");
        if tonight {
            r.words.push(Word {
                text: "evening".into(),
                used: false,
            });
        }
        return day(0);
    }

    for (wanted, names) in WEEKDAYS.iter().enumerate() {
        let Some((i, n)) = r.find(names) else {
            continue;
        };
        r.take(i, n);
        let wanted = i64::try_from(wanted).unwrap_or(0);
        let this = i64::from(weekday(today));
        let next_week = r.eat(NEXT_WEEK);
        let mut ahead = wanted - this;
        if next_week || ahead <= 0 {
            ahead += 7;
        }
        let english_next = i > 0 && r.word(i - 1) == "next";
        if english_next {
            r.take(i - 1, 1);
        }
        let found = date_of(today + ahead);
        // "thu" alone is more often Thu, a name or autumn than a day.
        let name = r.words[i].text.clone();
        let sure = n > 1 || next_week || !["thu", "mon", "cn", "t2", "t3"].contains(&name.as_str());
        return Some(Day {
            date: found,
            lunar: false,
            sure,
        });
    }

    if r.eat(NEXT_WEEK) {
        return day(7);
    }
    if r.eat(&["giỗ tổ", "gio to"]) {
        return lunar_day(next_lunar(today + 1, 10, Some(3))?);
    }
    if r.eat(&["rằm", "ngày rằm"]) {
        return lunar_day(next_lunar(today + 1, 15, None)?);
    }
    if r.eat(&["mùng 1", "mồng 1", "mùng một", "mồng một"]) {
        return lunar_day(next_lunar(today + 1, 1, None)?);
    }
    if r.eat(&["mai", "mốt"]) {
        let two = r.words.iter().any(|w| w.used && w.text == "mốt");
        let mut found = day(if two { 2 } else { 1 })?;
        // "Mai" is also a name.
        found.sure = false;
        return Some(found);
    }
    None
}

#[expect(clippy::unnecessary_wraps, reason = "as `read_day` answers")]
fn lunar_day(date: Date) -> Option<Day> {
    Some(Day {
        date,
        lunar: true,
        sure: true,
    })
}

fn read_part(r: &mut Reader) -> Option<Part> {
    let all: [(Part, &[&str]); 5] = [
        (Part::Morning, &["sáng", "buổi sáng", "morning", "sang"]),
        (Part::Noon, &["trưa", "buổi trưa", "noon", "trua"]),
        (
            Part::Afternoon,
            &["chiều", "buổi chiều", "afternoon", "chieu"],
        ),
        (Part::Evening, &["tối", "buổi tối", "evening"]),
        (Part::Night, &["đêm", "khuya", "midnight", "night"]),
    ];
    all.into_iter()
        .find_map(|(part, words)| r.eat(words).then_some(part))
}

/// The time named: hour, minute and how sure.
fn read_time(r: &mut Reader) -> Option<(u8, u8, bool)> {
    let at = ["lúc", "luc", "at", "vào", "@"];
    let mut found = None;
    let mut bare = false;
    for i in 0..r.words.len() {
        let word = r.word(i).to_owned();
        let after = i.checked_sub(1).is_some_and(|b| at.contains(&r.word(b)));
        let next = r.word(i + 1).to_owned();
        let mut n = 1;
        bare = false;
        let mut read = clock(&word).map(|(h, m, half, colon)| {
            let half = half.or(match next.as_str() {
                "am" => Some(false),
                "pm" => Some(true),
                _ => None,
            });
            if ["am", "pm"].contains(&next.as_str()) {
                n = 2;
            }
            (h, m, half, colon || half.is_some())
        });
        // "3 giờ 30", "3 giờ", "5 pm", "at 5".
        if read.is_none()
            && let Some(h) = number(&word, 23)
        {
            if ["giờ", "gio", "h"].contains(&next.as_str()) {
                n = 2;
                let mut m = 0;
                if let Some(x) = number(r.word(i + 2).trim_end_matches('p'), 59) {
                    (m, n) = (x, 3);
                } else if r.word(i + 2) == "rưỡi" {
                    (m, n) = (30, 3);
                }
                read = Some((h, m, None, false));
            } else if ["am", "pm"].contains(&next.as_str()) && h <= 12 {
                n = 2;
                read = Some((h, 0, Some(next == "pm"), true));
            } else if after && ["at", "@"].contains(&r.word(i - 1)) {
                bare = true;
                read = Some((h, 0, None, false));
            }
        }
        if let Some((h, m, half, clear)) = read {
            if r.word(i + n) == "rưỡi" && m == 0 {
                found = Some((i, n + 1, h, 30, half, clear || after, after));
            } else {
                found = Some((i, n, h, m, half, clear || after, after));
            }
            break;
        }
    }
    let part = read_part(r);
    let Some((i, n, mut hour, minute, half, mut sure, after)) = found else {
        // A part of the day alone is a rough time.
        let hour = match part? {
            Part::Morning => 8,
            Part::Noon => 12,
            Part::Afternoon => 15,
            Part::Evening => 19,
            Part::Night => 21,
        };
        return Some((hour, 0, false));
    };
    r.take(i, n);
    if after {
        r.take(i - 1, 1);
    }
    sure |= part.is_some();
    if bare && part.is_none() && (1..=7).contains(&hour) {
        r.doubt = Some(Doubt::HalfOfDay);
    }
    match (half, part) {
        (Some(pm), _) => hour = hour % 12 + if pm { 12 } else { 0 },
        (None, Some(Part::Afternoon | Part::Evening)) if hour < 12 => hour += 12,
        // "12h đêm" is midnight, "2h đêm" the small hours, "9h đêm" the evening.
        (None, Some(Part::Night)) if hour == 12 => hour = 0,
        (None, Some(Part::Night)) if (6..12).contains(&hour) => hour += 12,
        (None, Some(Part::Noon)) if hour < 3 => hour += 12,
        _ => {}
    }
    let hour = u8::try_from(hour % 24).ok()?;
    Some((hour, u8::try_from(minute).ok()?, sure))
}

/// What the words say, and whether they can hardly mean anything else.
fn read(text: &str, now: Local) -> Option<(Phrase, bool)> {
    let words: Vec<&str> = text.split_whitespace().take(MAX_WORDS).collect();
    let mut r = Reader {
        words: words
            .iter()
            .map(|w| Word {
                text: w
                    .trim_matches(|c: char| ",.!?;:()[]\"'…".contains(c))
                    .to_lowercase(),
                used: false,
            })
            .collect(),
        doubt: None,
    };
    let day = read_day(&mut r, now);
    let time = read_time(&mut r);
    if r.doubt.is_none() && day.is_none() && time.is_none_or(|t| !t.2) {
        // Nothing, or only "3h" (a length of time as often as an hour of the day).
        time?;
    }
    let (mut hour, minute) = time.map_or((DEFAULT_HOUR, 0), |t| (t.0, t.1));
    let (date, lunar, sure) = if let Some(d) = &day {
        (d.date, d.lunar, d.sure || time.is_some_and(|t| t.2))
    } else {
        // A time alone: today, or tomorrow once it has passed.
        // "at 5" at 10:00 is this afternoon before it is tomorrow.
        if r.doubt == Some(Doubt::HalfOfDay)
            && Local::new(now.date(), hour, minute) <= now
            && Local::new(now.date(), hour + 12, minute) > now
        {
            hour += 12;
        }
        let today = Local::new(now.date(), hour, minute);
        let date = if today > now {
            now.date()
        } else {
            date_of(now.day() + 1)
        };
        (date, false, time.is_some_and(|t| t.2))
    };
    let rest = words
        .iter()
        .enumerate()
        .filter(|(i, _)| !r.words[*i].used)
        .map(|(_, w)| *w)
        .collect::<Vec<_>>()
        .join(" ");
    Some((
        Phrase {
            when: Local::new(date, hour, minute),
            timed: time.is_some(),
            lunar,
            rest,
            doubt: r.doubt,
        },
        sure,
    ))
}

#[cfg(test)]
#[path = "phrase_tests.rs"]
mod tests;
