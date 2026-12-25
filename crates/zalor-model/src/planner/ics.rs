//! Calendar files (iCalendar, RFC 5545): the agenda written out, and events read back as
//! reminders of the account's own. A file from outside is read within limits.

use super::civil::{DAY_MS, Local, MINUTE_MS, Zone, date_of, day_number, to_utc, valid};
use super::{Every, MAX_OWN, Own, clean_title};
use crate::contacts::Date;

/// The largest calendar file read.
pub const MAX_BYTES: usize = 1 << 20;
/// Most characters of one unfolded line.
const MAX_LINE: usize = 4096;
/// The property that keeps a lunar repeat, which calendar files have no rule for.
const LUNAR: &str = "X-ZALOR-LUNAR";

/// One event to write.
#[derive(Clone, PartialEq, Eq)]
pub struct Event {
    /// Kept as letters, digits and `-`.
    pub uid: String,
    pub title: String,
    /// The first time, Unix milliseconds.
    pub at: i64,
    /// A date without a time of day.
    pub all_day: bool,
    pub every: Every,
}

zalo_redact::redacted_debug!(struct Event { at, all_day, every });

fn stamp(local: Local) -> String {
    let d = local.date();
    let m = local.minute_of_day();
    format!(
        "{:04}{:02}{:02}T{:02}{:02}00",
        d.year,
        d.month,
        d.day,
        m / 60,
        m % 60
    )
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace(['\r', '\n'], " ")
}

/// A content line ending in CRLF, folded so no part is longer than 75 bytes.
fn fold(out: &mut String, line: &str) {
    let mut len = 0;
    for c in line.chars() {
        if len + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(c);
        len += c.len_utf8();
    }
    out.push_str("\r\n");
}

/// The calendar file of `events`. Times are written as clock times of this zone without naming
/// it, so that a repeat stays at its hour.
pub fn export(events: &[Event], now: i64, zone: Zone<'_>) -> String {
    let mut out = String::new();
    for line in [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//zalor//agenda//EN",
    ] {
        fold(&mut out, line);
    }
    for e in events {
        let local = super::civil::to_local(e.at, zone);
        let uid: String = e
            .uid
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(64)
            .collect();
        fold(&mut out, "BEGIN:VEVENT");
        fold(&mut out, &format!("UID:{uid}@zalor"));
        fold(&mut out, &format!("DTSTAMP:{}Z", stamp(Local { ms: now })));
        if e.all_day {
            let d = local.date();
            fold(
                &mut out,
                &format!("DTSTART;VALUE=DATE:{:04}{:02}{:02}", d.year, d.month, d.day),
            );
        } else {
            fold(&mut out, &format!("DTSTART:{}", stamp(local)));
        }
        fold(&mut out, &format!("SUMMARY:{}", escape(&e.title)));
        let rule = match e.every {
            Every::Daily => Some("RRULE:FREQ=DAILY"),
            Every::Weekly => Some("RRULE:FREQ=WEEKLY"),
            Every::Monthly => Some("RRULE:FREQ=MONTHLY"),
            Every::Yearly => Some("RRULE:FREQ=YEARLY"),
            Every::Once => None,
            Every::LunarMonthly => Some("X-ZALOR-LUNAR:MONTHLY"),
            Every::LunarYearly => Some("X-ZALOR-LUNAR:YEARLY"),
        };
        if let Some(rule) = rule {
            fold(&mut out, rule);
        }
        if !e.all_day {
            for line in [
                "BEGIN:VALARM",
                "ACTION:DISPLAY",
                "DESCRIPTION:Reminder",
                "TRIGGER:PT0S",
                "END:VALARM",
            ] {
                fold(&mut out, line);
            }
        }
        fold(&mut out, "END:VEVENT");
    }
    fold(&mut out, "END:VCALENDAR");
    out
}

/// The unfolded lines of `text`; a line past the limit is cut.
fn lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let more = raw.strip_prefix([' ', '\t']);
        match (more, out.last_mut()) {
            (Some(more), Some(last)) => {
                let room = MAX_LINE.saturating_sub(last.len());
                last.extend(more.chars().take(room));
            }
            _ => out.push(raw.chars().take(MAX_LINE).collect()),
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some(x) => out.push(x),
                None => {}
            },
            (c, false) => out.push(c),
        }
    }
    out
}

/// `20261225`, `20261225T090000` or `...Z`: the instant and the zone offset it is kept with.
fn time(value: &str, zone: Zone<'_>) -> Option<(i64, i32)> {
    let value = value.trim().as_bytes();
    let digits = |from: usize, n: usize| -> Option<u32> {
        let part = value.get(from..from + n)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |sum, b| sum * 10 + u32::from(b - b'0')))
    };
    let date = Date::new(
        i32::try_from(digits(0, 4)?).ok()?,
        u8::try_from(digits(4, 2)?).ok()?,
        u8::try_from(digits(6, 2)?).ok()?,
    );
    if !(1900..=2100).contains(&date.year) || !valid(date) {
        return None;
    }
    let (hour, minute) = if value.get(8) == Some(&b'T') {
        (digits(9, 2)?, digits(11, 2)?)
    } else {
        (u32::from(super::phrase::DEFAULT_HOUR), 0)
    };
    if hour > 23 || minute > 59 {
        return None;
    }
    let ms = day_number(date) * DAY_MS + i64::from(hour * 60 + minute) * MINUTE_MS;
    let utc = value.last() == Some(&b'Z');
    let at = if utc { ms } else { to_utc(Local { ms }, zone) };
    Some((at, zone(at)))
}

/// The events of a calendar file as reminders. Times before `now` that do not repeat come in as
/// done, and none of the past is announced. `None` when it is no calendar or is too large.
pub fn import(text: &str, now: i64, zone: Zone<'_>) -> Option<Vec<Own>> {
    if text.len() > MAX_BYTES
        || !text
            .trim_start_matches('\u{feff}')
            .starts_with("BEGIN:VCALENDAR")
    {
        return None;
    }
    let mut out = Vec::new();
    let mut event: Option<Own> = None;
    let mut timed = false;
    // Inside an alarm of an event, whose own lines are not the event's.
    let mut nested = 0_u32;
    for line in lines(text) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.split(';').next().unwrap_or("").to_ascii_uppercase();
        match (name.as_str(), &mut event) {
            ("BEGIN", None) if value.trim() == "VEVENT" => {
                event = Some(Own::default());
                (timed, nested) = (false, 0);
            }
            ("BEGIN", Some(_)) => nested += 1,
            ("END", Some(_)) if nested > 0 => nested -= 1,
            ("END", Some(own)) => {
                if timed && !own.title.is_empty() {
                    own.done = own.every == Every::Once && own.at <= now;
                    own.told = now;
                    out.push(std::mem::take(own));
                    if out.len() >= MAX_OWN {
                        return Some(out);
                    }
                }
                event = None;
            }
            (_, Some(own)) if nested == 0 => match name.as_str() {
                "SUMMARY" => own.title = clean_title(&unescape(value)),
                "UID" => own.uid = Some(value.chars().take(200).collect()),
                "DTSTART" => {
                    if let Some((at, offset)) = time(value, zone) {
                        (own.at, own.offset, timed) = (at, offset, true);
                    }
                }
                "RRULE" => {
                    let part = |key: &str| {
                        value
                            .split(';')
                            .find_map(|p| p.strip_prefix(key))
                            .map(str::trim)
                    };
                    // A rule with steps or chosen days is read as a single time.
                    if part("INTERVAL=").is_none_or(|i| i == "1") && part("BYDAY=").is_none() {
                        own.every = match part("FREQ=") {
                            Some("DAILY") => Every::Daily,
                            Some("WEEKLY") => Every::Weekly,
                            Some("MONTHLY") => Every::Monthly,
                            Some("YEARLY") => Every::Yearly,
                            _ => Every::Once,
                        };
                    }
                }
                LUNAR => {
                    own.every = match value.trim() {
                        "MONTHLY" => Every::LunarMonthly,
                        "YEARLY" => Every::LunarYearly,
                        _ => own.every,
                    };
                }
                _ => {}
            },
            _ => {}
        }
    }
    Some(out)
}

/// The date a whole-day item falls on, at the hour zalor gives such a day.
pub fn morning_of(date: Date, zone: Zone<'_>) -> i64 {
    to_utc(
        Local::new(date_of(day_number(date)), super::phrase::DEFAULT_HOUR, 0),
        zone,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const VN: fn(i64) -> i32 = |_| 7 * 3600;

    fn event(every: Every, title: &str) -> Event {
        Event {
            uid: "own-1".into(),
            title: title.into(),
            at: Local::new(Date::new(2027, 1, 20), 7, 0).ms,
            all_day: false,
            every,
        }
    }

    #[test]
    fn what_is_written_is_read_back() {
        let long = "Đám giỗ; ông, bà \\ nhớ mang hoa ".repeat(5);
        let events: Vec<Event> = Every::ALL.iter().map(|e| event(*e, &long)).collect();
        let file = export(&events, 0, &VN);
        assert!(file.split("\r\n").all(|l| l.len() <= 75));
        let back = import(&file, 0, &VN).unwrap();
        assert_eq!(back.len(), events.len());
        for (own, e) in back.iter().zip(&events) {
            assert_eq!((own.at, own.every), (e.at, e.every));
            assert_eq!(own.title, clean_title(&e.title));
        }
    }

    #[test]
    fn a_file_from_outside_is_read_within_limits() {
        assert!(import("hello", 0, &VN).is_none());
        assert!(import(&"x".repeat(MAX_BYTES + 1), 0, &VN).is_none());
        let junk = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:99999999T999999\nSUMMARY:x\nEND:VEVENT\n\
                    BEGIN:VEVENT\nDTSTART:ăăăăăăăăă\nEND:VEVENT\nEND:VEVENT\n";
        assert!(import(junk, 0, &VN).unwrap().is_empty());
        let many = format!(
            "BEGIN:VCALENDAR\n{}",
            "BEGIN:VEVENT\nDTSTART:20270101T000000Z\nSUMMARY:x\nEND:VEVENT\n".repeat(MAX_OWN + 5)
        );
        assert_eq!(import(&many, 0, &VN).unwrap().len(), MAX_OWN);
    }

    #[test]
    fn past_events_come_in_done_and_quiet() {
        let file = export(&[event(Every::Once, "a"), event(Every::Daily, "b")], 0, &VN);
        let now = Local::new(Date::new(2028, 1, 1), 0, 0).ms;
        let back = import(&file, now, &VN).unwrap();
        assert!(back[0].done && back[0].pending(&VN).is_none());
        assert!(back[1].pending(&VN).unwrap() > now);
    }
}
