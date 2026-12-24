//! A reminder as an iCalendar file (RFC 5545), for the computer's or the phone's calendar.

use std::fmt::Write as _;

use crate::group_tools::{Reminder, Repeat, utc_stamp};

/// Escapes a text value (RFC 5545 §3.3.11).
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' | ';' | ',' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Appends a content line, folded at 75 bytes (§3.1).
fn line(out: &mut String, text: &str) {
    let mut width = 0;
    for c in text.chars() {
        if width + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += c.len_utf8();
    }
    out.push_str("\r\n");
}

/// The calendar file of `reminder`. A custom repeat rule is not known, so only the first
/// occurrence of such a reminder is written.
pub fn reminder_ics(reminder: &Reminder) -> String {
    let mut out = String::new();
    let start = utc_stamp(reminder.start);
    let mut uid = String::new();
    let _ = write!(uid, "UID:zalor-reminder-{}@zalor", escape(&reminder.id));
    line(&mut out, "BEGIN:VCALENDAR");
    line(&mut out, "VERSION:2.0");
    line(&mut out, "PRODID:-//zalor//reminder//EN");
    line(&mut out, "BEGIN:VEVENT");
    line(&mut out, &uid);
    line(&mut out, &format!("DTSTAMP:{start}"));
    line(&mut out, &format!("DTSTART:{start}"));
    let frequency = match reminder.repeat {
        Repeat::Daily => Some("DAILY"),
        Repeat::Weekly => Some("WEEKLY"),
        Repeat::Monthly => Some("MONTHLY"),
        Repeat::None | Repeat::Custom => None,
    };
    if let Some(f) = frequency {
        line(&mut out, &format!("RRULE:FREQ={f}"));
    }
    line(&mut out, &format!("SUMMARY:{}", escape(&reminder.title)));
    line(&mut out, "BEGIN:VALARM");
    line(&mut out, "ACTION:DISPLAY");
    line(&mut out, "TRIGGER:PT0S");
    line(
        &mut out,
        &format!("DESCRIPTION:{}", escape(&reminder.title)),
    );
    line(&mut out, "END:VALARM");
    line(&mut out, "END:VEVENT");
    line(&mut out, "END:VCALENDAR");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group_tools::ReminderResponse;
    use crate::{ConvId, Timestamp, UserId};

    #[test]
    fn a_reminder_becomes_an_event() {
        let r = Reminder {
            id: "7".into(),
            conv: ConvId::new("g:1"),
            creator: UserId::new("u"),
            title: "Lunch; bring\ncash, please".repeat(4),
            emoji: String::new(),
            color: 0,
            start: Timestamp(1_700_000_000_000),
            repeat: Repeat::Weekly,
            accepted: 0,
            declined: 0,
            my_response: ReminderResponse::None,
        };
        let ics = reminder_ics(&r);
        assert!(ics.contains("DTSTART:20231114T221320Z\r\n"), "{ics}");
        assert!(ics.contains("RRULE:FREQ=WEEKLY\r\n"));
        assert!(ics.contains("SUMMARY:Lunch\\; bring\\ncash\\, please"));
        assert!(ics.lines().all(|l| l.len() <= 75), "{ics}");
    }
}
