//! Calendar files (iCalendar, RFC 5545): the agenda written out, and events read back as
//! reminders of the account's own. A file from outside is read within limits.

use super::civil::{DAY_MS, Local, MINUTE_MS, Zone, date_of, day_number, to_utc, valid};
use super::{Every, MAX_OWN, Own, clean_title};
use crate::contacts::Date;

/// The largest calendar file read.
pub const MAX_BYTES: usize = 1 << 20;
/// Most entries named that were not taken.
const MAX_NAMED: usize = 1000;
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
    /// Times of a repeat that are not to happen.
    pub except: Vec<i64>,
}

zalo_redact::redacted_debug!(struct Event { at, all_day, every });

/// What a calendar file gave.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Import {
    pub events: Vec<Own>,
    /// The titles of the entries left out because they would not have been read exactly
    /// (cancelled ones, repeats and time zones zalor does not know).
    pub skipped: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct Import {}
);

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
        let mut uid: String = e
            .uid
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        if !uid.contains('@') {
            uid.push_str("@zalor");
        }
        fold(&mut out, "BEGIN:VEVENT");
        fold(&mut out, &format!("UID:{uid}"));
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
        if e.every != Every::Once {
            // Times before the first one written say nothing; a line holds a few, as a long
            // one is cut by readers (this one too).
            let times: Vec<String> = e
                .except
                .iter()
                .filter(|at| **at >= e.at)
                .map(|at| stamp(super::civil::to_local(*at, zone)))
                .collect();
            for few in times.chunks(50) {
                fold(&mut out, &format!("EXDATE:{}", few.join(",")));
            }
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

/// A clock time as written (`20261225`, `20261225T090000` or `...Z`) and whether it is UTC.
fn written(value: &str) -> Option<(Local, bool)> {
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
    Some((Local { ms }, value.last() == Some(&b'Z')))
}

/// One property of an event: `NAME;PARAM=x:value`.
struct Prop {
    name: String,
    params: String,
    value: String,
}

impl Prop {
    fn param(&self, key: &str) -> Option<&str> {
        self.params.split(';').find_map(|p| {
            let (k, v) = p.split_once('=')?;
            k.eq_ignore_ascii_case(key).then(|| v.trim_matches('"'))
        })
    }
}

fn prop(line: &str) -> Option<Prop> {
    // A colon inside a quoted parameter is not the value's.
    let mut quoted = false;
    let at = line.char_indices().find_map(|(i, c)| {
        quoted ^= c == '"';
        (c == ':' && !quoted).then_some(i)
    })?;
    let (head, value) = line.split_at(at);
    let (name, params) = head.split_once(';').unwrap_or((head, ""));
    Some(Prop {
        name: name.to_ascii_uppercase(),
        params: params.to_owned(),
        value: value.get(1..).unwrap_or("").to_owned(),
    })
}

/// `+0700` in seconds.
fn utc_offset(value: &str) -> Option<i32> {
    let value = value.trim();
    let sign = match value.get(..1)? {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let hours: i32 = value.get(1..3)?.parse().ok()?;
    let minutes: i32 = value.get(3..5)?.parse().ok()?;
    (hours < 24 && minutes < 60).then_some(sign * (hours * 3600 + minutes * 60))
}

/// The time zones the file describes that never change their offset.
fn fixed_zones(lines: &[String]) -> std::collections::HashMap<String, Option<i32>> {
    let mut zones = std::collections::HashMap::new();
    let mut inside = false;
    let (mut id, mut offsets) = (String::new(), Vec::new());
    for p in lines.iter().filter_map(|l| prop(l)) {
        match (p.name.as_str(), p.value.trim()) {
            ("BEGIN", "VTIMEZONE") => {
                inside = true;
                id.clear();
                offsets.clear();
            }
            ("END", "VTIMEZONE") => {
                inside = false;
                let one = offsets.first().copied().flatten();
                let same = offsets.iter().all(|o| *o == one);
                zones.insert(std::mem::take(&mut id), one.filter(|_| same));
            }
            ("TZID", name) if inside => name.clone_into(&mut id),
            ("TZOFFSETTO", value) if inside && offsets.len() < 64 => {
                offsets.push(utc_offset(value));
            }
            _ => {}
        }
    }
    zones
}

/// How the times of a file are placed.
struct Zones<'a> {
    fixed: std::collections::HashMap<String, Option<i32>>,
    here: Zone<'a>,
}

impl Zones<'_> {
    /// The instant of `value` of the property `p`, and its date where it was written; `None`
    /// when the time or its zone cannot be told.
    fn instant(&self, p: &Prop, value: &str) -> Option<(i64, Local)> {
        let (local, utc) = written(value)?;
        let at = if utc {
            local.ms
        } else if let Some(zone) = p.param("TZID") {
            let offset = match zone {
                "UTC" | "Etc/UTC" => 0,
                "Asia/Ho_Chi_Minh" | "Asia/Saigon" | "Asia/Bangkok" => 7 * 3600,
                _ => (*self.fixed.get(zone)?)?,
            };
            local.ms - i64::from(offset) * 1000
        } else {
            to_utc(local, self.here)
        };
        Some((at, local))
    }
}

/// The repeat of the rule `value` for an event that starts on `start`; `None` when zalor would
/// not repeat it exactly. `ours`: written by zalor, whose months clamp as zalor's do.
fn repeat(value: &str, start: Local, ours: bool) -> Option<Every> {
    let date = start.date();
    let parts: Vec<(&str, &str)> = value
        .trim()
        .split(';')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('='))
        .collect::<Option<_>>()?;
    let every = match parts.iter().find(|(k, _)| *k == "FREQ")?.1 {
        "DAILY" => Every::Daily,
        "WEEKLY" => Every::Weekly,
        "MONTHLY" => Every::Monthly,
        "YEARLY" => Every::Yearly,
        _ => return None,
    };
    let days = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
    let weekday = days.get(usize::from(super::civil::weekday(day_number(date))))?;
    let monthly = matches!(every, Every::Monthly | Every::Yearly);
    let exact = parts.iter().all(|(key, v)| match *key {
        "FREQ" | "WKST" => true,
        "INTERVAL" => *v == "1",
        // The same as what the start says anyway.
        "BYDAY" => every == Every::Weekly && v == weekday,
        "BYMONTHDAY" => monthly && v.parse() == Ok(date.day),
        "BYMONTH" => every == Every::Yearly && v.parse() == Ok(date.month),
        _ => false,
    });
    // Calendars skip a month that is too short; zalor would ring on its last day.
    let short = (every == Every::Monthly && date.day > 28)
        || (every == Every::Yearly && (date.month, date.day) == (2, 29));
    (exact && (ours || !short)).then_some(every)
}

/// One event as read.
enum Read {
    Event(Box<Own>),
    /// One time of a repeat, moved or cancelled.
    Override {
        uid: String,
        time: i64,
        instead: Option<Box<Own>>,
    },
    Skipped(String),
}

fn read_event(props: &[Prop], zones: &Zones<'_>, now: i64) -> Read {
    let find = |name: &str| props.iter().find(|p| p.name == name);
    let title = find("SUMMARY").map_or_else(String::new, |p| clean_title(&unescape(&p.value)));
    let uid: Option<String> = find("UID").map(|p| p.value.chars().take(200).collect());
    let skipped = || Read::Skipped(title.clone());
    let cancelled = find("STATUS").is_some_and(|p| p.value.trim() == "CANCELLED");
    let moved = find("RECURRENCE-ID");
    if let Some(p) = moved {
        let Some(((time, _), uid)) = zones.instant(p, &p.value).zip(uid.clone()) else {
            return skipped();
        };
        if cancelled {
            return Read::Override {
                uid,
                time,
                instead: None,
            };
        }
    }
    let Some(start) = find("DTSTART") else {
        return skipped();
    };
    let Some((at, local)) = zones.instant(start, &start.value) else {
        return skipped();
    };
    if title.is_empty() || cancelled || find("RDATE").is_some() {
        return skipped();
    }
    let ours = uid.as_ref().is_some_and(|u| u.ends_with("@zalor"));
    let mut own = Own {
        title: title.clone(),
        at,
        offset: (zones.here)(at),
        told: now,
        ..Own::default()
    };
    if let Some(p) = find(LUNAR) {
        own.every = match p.value.trim() {
            "MONTHLY" => Every::LunarMonthly,
            "YEARLY" => Every::LunarYearly,
            _ => return skipped(),
        };
    } else if let Some(p) = find("RRULE") {
        let Some(every) = repeat(&p.value, local, ours) else {
            return skipped();
        };
        own.every = every;
    }
    for p in props.iter().filter(|p| p.name == "EXDATE") {
        for value in p.value.split(',') {
            let Some((time, _)) = zones.instant(p, value) else {
                return skipped();
            };
            super::skip(&mut own.skipped, time);
        }
    }
    own.done = own.every == Every::Once && own.at <= now;
    own.uid = uid;
    if let Some(p) = moved
        && let Some((time, _)) = zones.instant(p, &p.value)
        && let Some(uid) = own.uid.clone()
    {
        own.uid = Some(format!("{uid}#{time}"));
        return Read::Override {
            uid,
            time,
            instead: Some(Box::new(own)),
        };
    }
    Read::Event(Box::new(own))
}

/// The same `UID` for the same entry of a file that names none, so a second import adds
/// nothing.
fn uid_of(own: &Own) -> String {
    use sha2::{Digest as _, Sha256};
    let mut hash = Sha256::new();
    hash.update(own.at.to_le_bytes());
    hash.update(format!("{:?}{}", own.every, own.title).as_bytes());
    let bytes = hash.finalize();
    format!("h-{}", super::short_hex(&bytes))
}

/// The events of a calendar file as reminders. Times before `now` that do not repeat come in as
/// done, and none of the past is announced. `None` when it is no calendar or is too large.
pub fn import(text: &str, now: i64, zone: Zone<'_>) -> Option<Import> {
    if text.len() > MAX_BYTES
        || !text
            .trim_start_matches('\u{feff}')
            .starts_with("BEGIN:VCALENDAR")
    {
        return None;
    }
    let lines = lines(text);
    let zones = Zones {
        fixed: fixed_zones(&lines),
        here: zone,
    };
    let mut out = Import::default();
    let mut overrides = Vec::new();
    let mut event: Option<Vec<Prop>> = None;
    // Inside an alarm of an event, whose own lines are not the event's.
    let mut nested = 0_u32;
    for p in lines.iter().filter_map(|l| prop(l)) {
        match (p.name.as_str(), &mut event) {
            ("BEGIN", None) if p.value.trim() == "VEVENT" => {
                event = Some(Vec::new());
                nested = 0;
            }
            ("BEGIN", Some(_)) => nested += 1,
            ("END", Some(_)) if nested > 0 => nested -= 1,
            ("END", Some(props)) => {
                match read_event(props, &zones, now) {
                    Read::Event(mut own) => {
                        if own.uid.is_none() {
                            own.uid = Some(uid_of(&own));
                        }
                        if out.events.len() < MAX_OWN {
                            out.events.push(*own);
                        } else if out.skipped.len() < MAX_NAMED {
                            out.skipped.push(own.title);
                        }
                    }
                    Read::Override { uid, time, instead } => overrides.push((uid, time, instead)),
                    Read::Skipped(title) if out.skipped.len() < MAX_NAMED => {
                        out.skipped.push(title);
                    }
                    Read::Skipped(_) => {}
                }
                event = None;
            }
            (_, Some(props)) if nested == 0 && props.len() < 256 => props.push(p),
            _ => {}
        }
    }
    let by_uid: std::collections::HashMap<String, usize> = out
        .events
        .iter()
        .enumerate()
        .filter_map(|(i, o)| Some((o.uid.clone()?, i)))
        .collect();
    for (uid, time, instead) in overrides {
        if let Some(base) = by_uid.get(&uid).and_then(|i| out.events.get_mut(*i)) {
            super::skip(&mut base.skipped, time);
        }
        if let Some(own) = instead
            && out.events.len() < MAX_OWN
        {
            out.events.push(*own);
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
            except: Vec::new(),
        }
    }

    #[test]
    fn what_is_written_is_read_back() {
        let long = "Đám giỗ; ông, bà \\ nhớ mang hoa ".repeat(5);
        let events: Vec<Event> = Every::ALL.iter().map(|e| event(*e, &long)).collect();
        let file = export(&events, 0, &VN);
        assert!(file.split("\r\n").all(|l| l.len() <= 75));
        let back = import(&file, 0, &VN).unwrap().events;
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
        assert!(import(junk, 0, &VN).unwrap().events.is_empty());
        let many = format!(
            "BEGIN:VCALENDAR\n{}",
            "BEGIN:VEVENT\nDTSTART:20270101T000000Z\nSUMMARY:x\nEND:VEVENT\n".repeat(MAX_OWN + 5)
        );
        assert_eq!(import(&many, 0, &VN).unwrap().events.len(), MAX_OWN);
    }

    #[test]
    fn past_events_come_in_done_and_quiet() {
        let file = export(&[event(Every::Once, "a"), event(Every::Daily, "b")], 0, &VN);
        let now = Local::new(Date::new(2028, 1, 1), 0, 0).ms;
        let back = import(&file, now, &VN).unwrap().events;
        assert!(back[0].done && back[0].pending(&VN).is_none());
        assert!(back[1].pending(&VN).unwrap() > now);
    }

    fn read(events: &str) -> Import {
        let file = format!("BEGIN:VCALENDAR\n{events}END:VCALENDAR\n");
        import(&file, 0, &VN).unwrap()
    }

    #[test]
    fn what_would_be_read_wrong_is_named_and_left_out() {
        for extra in [
            "RRULE:FREQ=DAILY;COUNT=3",
            "RRULE:FREQ=DAILY;UNTIL=20270201T000000Z",
            "RRULE:FREQ=YEARLY;BYMONTH=5",
            "RRULE:FREQ=WEEKLY;BYDAY=MO,WE",
            "RRULE:FREQ=HOURLY",
            "STATUS:CANCELLED",
            "RDATE:20270301T090000",
        ] {
            let got = read(&format!(
                "BEGIN:VEVENT\nSUMMARY:x\nDTSTART:20270120T090000\n{extra}\nEND:VEVENT\n"
            ));
            assert_eq!((got.events.len(), got.skipped.len()), (0, 1), "{extra}");
        }
        let got = read(
            "BEGIN:VEVENT\nSUMMARY:x\nDTSTART;TZID=Europe/Paris:20270120T090000\nEND:VEVENT\n",
        );
        assert_eq!(
            (got.events.len(), got.skipped.as_slice()),
            (0, &["x".to_owned()][..])
        );
        // What only repeats the start is taken.
        let got = read(
            "BEGIN:VEVENT\nSUMMARY:x\nDTSTART:20270120T090000\nRRULE:FREQ=WEEKLY;BYDAY=WE\n\
             END:VEVENT\n",
        );
        assert_eq!(got.events[0].every, Every::Weekly);
    }

    #[test]
    fn zones_and_left_out_times_are_kept() {
        let got = read(
            "BEGIN:VTIMEZONE\nTZID:East\nBEGIN:STANDARD\nTZOFFSETTO:+0900\nEND:STANDARD\n\
             END:VTIMEZONE\n\
             BEGIN:VEVENT\nUID:a\nSUMMARY:x\nDTSTART;TZID=East:20270120T090000\n\
             RRULE:FREQ=DAILY\nEXDATE;TZID=East:20270121T090000\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:a\nSUMMARY:moved\nRECURRENCE-ID;TZID=East:20270122T090000\n\
             DTSTART;TZID=East:20270122T150000\nEND:VEVENT\n",
        );
        let nine_in_japan = Local::new(Date::new(2027, 1, 20), 0, 0).ms;
        let base = &got.events[0];
        assert_eq!(base.at, nine_in_japan);
        let next = base.next_after(base.at, &VN).unwrap();
        assert_eq!(base.pending(&VN).unwrap(), base.at);
        assert!(super::super::is_skipped(&base.skipped, next));
        assert!(super::super::is_skipped(&base.skipped, next + DAY_MS));
        assert_eq!(got.events[1].title, "moved");
        assert!(got.skipped.is_empty());
    }

    #[test]
    fn many_left_out_times_are_read_back() {
        let mut e = event(Every::Daily, "a");
        e.except = (1..=400).map(|n| e.at + n * DAY_MS).collect();
        let back = import(&export(&[e], 0, &VN), 0, &VN).unwrap();
        assert_eq!(back.events[0].skipped.len(), 400);
    }
}
