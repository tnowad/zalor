//! Group reminders: repeat rules, the next occurrence and the calendar file.

use super::{DraftError, TOPIC_MAX_TEXT};
use crate::ids::{ConvId, Timestamp, UserId};

// ---- reminders ---------------------------------------------------------------------------------

/// How a reminder repeats (Zalo `repeat` and `repeatRule`).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Repeat {
    #[default]
    None,
    Daily,
    Weekly,
    /// Weekly on the chosen days (bit 0 = Monday .. bit 6 = Sunday).
    WeeklyOn(u8),
    Monthly,
    Yearly,
    /// A rule zalor does not understand. Shown, not computed, and not sent back.
    Custom,
}

impl Repeat {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Daily,
        Self::Weekly,
        Self::WeeklyOn(0),
        Self::Monthly,
        Self::Yearly,
    ];

    /// The `repeat` number alone; 4 is yearly, as Zalo PC reads it.
    pub fn from_wire(v: i64) -> Self {
        match v {
            1 => Self::Daily,
            2 => Self::Weekly,
            3 => Self::Monthly,
            4 => Self::Yearly,
            _ => Self::None,
        }
    }

    /// `repeat` and the first rule of `repeatRule` / `repeatData` (`RRULE:FREQ=...;BYDAY=...;`,
    /// empty when there is none). `start_weekday` (0 = Monday) tells plain weekly from a choice
    /// of days.
    pub fn from_rule(repeat: i64, rule: &str, start_weekday: u8) -> Self {
        let Some(body) = rule.strip_prefix("RRULE:") else {
            return Self::from_wire(repeat);
        };
        let (mut freq, mut days) = ("", 0_u8);
        for part in body.split(';') {
            match part.split_once('=') {
                Some(("FREQ", v)) => freq = v,
                Some(("INTERVAL", v)) if v != "1" => return Self::Custom,
                Some(("BYDAY", v)) => {
                    for d in v.split(',') {
                        match WEEKDAYS.iter().position(|w| *w == d.trim()) {
                            Some(i) => days |= 1 << i,
                            None => return Self::Custom,
                        }
                    }
                }
                _ => {}
            }
        }
        match freq {
            "DAILY" => Self::Daily,
            "WEEKLY" if days == 0 || days == 1 << (start_weekday % 7) => Self::Weekly,
            "WEEKLY" => Self::WeeklyOn(days),
            "MONTHLY" => Self::Monthly,
            "YEARLY" => Self::Yearly,
            _ => Self::Custom,
        }
    }

    pub fn to_wire(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Daily => 1,
            Self::Weekly | Self::WeeklyOn(_) => 2,
            Self::Monthly => 3,
            Self::Yearly | Self::Custom => 4,
        }
    }

    /// The rule of `repeatRule`, empty for none (and for [`Repeat::Custom`]).
    pub fn rule(self) -> String {
        let (freq, days) = match self {
            Self::None | Self::Custom => return String::new(),
            Self::Daily => ("DAILY", 0),
            Self::Weekly => ("WEEKLY", 0),
            Self::WeeklyOn(days) => ("WEEKLY", days),
            Self::Monthly => ("MONTHLY", 0),
            Self::Yearly => ("YEARLY", 0),
        };
        let mut rule = format!("RRULE:FREQ={freq};INTERVAL=1;");
        let chosen: Vec<&str> = (0..7)
            .filter(|i| days & (1 << i) != 0)
            .map(|i| WEEKDAYS[i])
            .collect();
        if !chosen.is_empty() {
            rule.push_str("BYDAY=");
            rule.push_str(&chosen.join(","));
            rule.push(';');
        }
        rule
    }
}

/// The `BYDAY` names, Monday first.
pub(super) const WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

pub(super) const DAY_MS: i64 = 86_400_000;

/// Days since 1970-01-01 of a civil date (H. Hinnant's `days_from_civil`).
pub(super) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date `(year, month 1..=12, day)` of a day count ([`days_from_civil`] inverse).
pub(super) fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub(super) fn days_in_month(y: i64, m: i64) -> i64 {
    let next = if m == 12 {
        days_from_civil(y + 1, 1, 1)
    } else {
        days_from_civil(y, m + 1, 1)
    };
    next - days_from_civil(y, m, 1)
}

pub(super) fn add_months(start_local: i64, n: i64) -> i64 {
    let days = start_local.div_euclid(DAY_MS);
    let time = start_local.rem_euclid(DAY_MS);
    let (y, m, d) = civil_from_days(days);
    let months = y * 12 + (m - 1) + n;
    let (ny, nm) = (months.div_euclid(12), months.rem_euclid(12) + 1);
    let nd = d.min(days_in_month(ny, nm));
    days_from_civil(ny, nm, nd) * DAY_MS + time
}

/// The weekday (0 = Monday) of an instant in the zone `utc_offset_s`.
pub fn weekday(at: Timestamp, utc_offset_s: i32) -> u8 {
    let days = (at.millis() + i64::from(utc_offset_s) * 1000).div_euclid(DAY_MS);
    // 1970-01-01 was a Thursday.
    u8::try_from((days + 3).rem_euclid(7)).unwrap_or(0)
}

/// The first occurrence of a reminder at or after `after`.
///
/// `start` is the first occurrence; `utc_offset_s` the local time zone's offset (monthly
/// repeats follow the local calendar; daily and weekly ones add whole days, so a DST change
/// moves them by an hour). `None` when a one-off reminder is in the past, or for
/// [`Repeat::Custom`] (its rule is not computed).
pub fn next_occurrence(
    start: Timestamp,
    repeat: Repeat,
    after: Timestamp,
    utc_offset_s: i32,
) -> Option<Timestamp> {
    let (s, a) = (start.millis(), after.millis());
    if let Repeat::WeeklyOn(days) = repeat {
        // The first chosen day at the start's time that is not before the start or `after`.
        let mut t = s + (a - s).max(0).div_euclid(DAY_MS) * DAY_MS;
        for _ in 0..16 {
            if t >= a && days & (1 << weekday(Timestamp(t), utc_offset_s)) != 0 {
                return Some(Timestamp(t));
            }
            t += DAY_MS;
        }
        return None;
    }
    if s >= a {
        return Some(start);
    }
    let step = match repeat {
        Repeat::None | Repeat::Custom | Repeat::WeeklyOn(_) => return None,
        Repeat::Daily => DAY_MS,
        Repeat::Weekly => 7 * DAY_MS,
        Repeat::Monthly | Repeat::Yearly => {
            // 29 February falls on the 28th in other years.
            let months = if repeat == Repeat::Yearly { 12 } else { 1 };
            let off = i64::from(utc_offset_s) * 1000;
            let local = s + off;
            // A step is at most 31 days a month: start from a guess that is not past the answer.
            let mut n = (a - s) / (months * 31 * DAY_MS);
            loop {
                let t = add_months(local, n * months) - off;
                if t >= a {
                    return Some(Timestamp(t));
                }
                n += 1;
            }
        }
    };
    let k = (a - s + step - 1) / step;
    Some(Timestamp(s + k * step))
}

/// A TEXT value of iCalendar (RFC 5545 3.3.11).
pub(super) fn ics_text(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\r')
        .map(|c| match c {
            '\\' => "\\\\".to_owned(),
            ';' => "\\;".to_owned(),
            ',' => "\\,".to_owned(),
            '\n' => "\\n".to_owned(),
            c if c.is_control() => " ".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

/// A content line ending in CRLF, folded so no part is longer than 75 bytes.
pub(super) fn ics_fold(line: &str) -> String {
    let mut out = String::new();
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
    out
}

/// The account's answer to a group reminder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReminderResponse {
    #[default]
    None,
    Accepted,
    Declined,
}

impl ReminderResponse {
    pub fn from_wire(v: i64) -> Self {
        match v {
            1 => Self::Accepted,
            2 => Self::Declined,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Reminder {
    /// Topic id (groups) or reminder id (1-1).
    pub id: String,
    pub conv: ConvId,
    pub creator: UserId,
    pub title: String,
    pub emoji: String,
    /// ARGB as Zalo sends it (signed).
    pub color: i64,
    /// The first occurrence.
    pub start: Timestamp,
    pub repeat: Repeat,
    /// Only the creator is reminded (`onlyMe`).
    pub only_me: bool,
    /// Groups only: people who joined / declined, and the account's answer.
    pub accepted: u32,
    pub declined: u32,
    pub my_response: ReminderResponse,
}

zalo_redact::redacted_debug!(struct Reminder { conv, creator, color, start, accepted, declined });

impl Reminder {
    /// An iCalendar file of this reminder, with local ("floating") times so weekly days stay
    /// the days that were picked.
    pub fn to_ics(&self, utc_offset_s: i32, stamp: Timestamp) -> String {
        let id: String = self
            .id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        let local = |t: Timestamp| {
            let ms = t.millis() + i64::from(utc_offset_s) * 1000;
            let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
            let s = ms.rem_euclid(DAY_MS) / 1000;
            format!(
                "{y:04}{m:02}{d:02}T{:02}{:02}{:02}",
                s / 3600,
                s / 60 % 60,
                s % 60
            )
        };
        let mut lines = vec![
            "BEGIN:VCALENDAR".to_owned(),
            "VERSION:2.0".to_owned(),
            "PRODID:-//zalor//reminder//EN".to_owned(),
            "BEGIN:VEVENT".to_owned(),
            format!("UID:{id}@zalor"),
            format!(
                "DTSTAMP:{}Z",
                local(Timestamp(stamp.millis() - i64::from(utc_offset_s) * 1000))
            ),
            format!("DTSTART:{}", local(self.start)),
            format!("SUMMARY:{}", ics_text(&self.title)),
        ];
        let rule = self.repeat.rule();
        if let Some(rule) = rule.strip_prefix("RRULE:") {
            lines.push(format!("RRULE:{}", rule.trim_end_matches(';')));
        }
        lines.extend(
            [
                "BEGIN:VALARM",
                "ACTION:DISPLAY",
                "DESCRIPTION:Reminder",
                "TRIGGER:PT0S",
                "END:VALARM",
                "END:VEVENT",
                "END:VCALENDAR",
            ]
            .map(str::to_owned),
        );
        lines.iter().map(|l| ics_fold(l)).collect()
    }

    pub fn next(&self, after: Timestamp, utc_offset_s: i32) -> Option<Timestamp> {
        next_occurrence(self.start, self.repeat, after, utc_offset_s)
    }

    /// Changes the account's answer locally (optimistic).
    pub fn respond(&mut self, response: ReminderResponse) {
        match self.my_response {
            ReminderResponse::Accepted => self.accepted = self.accepted.saturating_sub(1),
            ReminderResponse::Declined => self.declined = self.declined.saturating_sub(1),
            ReminderResponse::None => {}
        }
        match response {
            ReminderResponse::Accepted => self.accepted += 1,
            ReminderResponse::Declined => self.declined += 1,
            ReminderResponse::None => {}
        }
        self.my_response = response;
    }
}

/// A reminder to create or save.
#[derive(Clone, PartialEq, Eq)]
pub struct ReminderDraft {
    pub title: String,
    pub emoji: String,
    pub at: Timestamp,
    pub repeat: Repeat,
    pub only_me: bool,
}

zalo_redact::redacted_debug!(struct ReminderDraft { at });

impl ReminderDraft {
    pub fn cleaned(&self, now: Timestamp) -> Result<Self, DraftError> {
        let title = self.title.trim().to_owned();
        if title.is_empty() {
            return Err(DraftError::EmptyText);
        }
        if title.chars().count() > TOPIC_MAX_TEXT {
            return Err(DraftError::TextTooLong);
        }
        if self.at <= now {
            return Err(DraftError::PastTime);
        }
        Ok(Self {
            title,
            ..self.clone()
        })
    }
}
