//! Group tools: polls (bình chọn), reminders (nhắc hẹn) and board notes (ghi chú).
//!
//! Plain data, the commands the UI sends ([`ToolCommand`], wrapped in
//! [`crate::Command::GroupTools`]), the events the client reports ([`ToolEvent`], wrapped in
//! [`crate::ClientEvent::GroupTools`]) and the per-conversation store [`GroupTools`] that
//! [`crate::State`] keeps. Wire shapes are in `docs/re/group-tools.md`.
//!
//! Polls and notes exist in groups only (Zalo PC offers them only there); reminders exist in
//! groups and 1-1 chats.

use std::collections::{HashMap, HashSet};

use crate::event::Command;
use crate::ids::{ConvId, Timestamp, UserId};

/// A poll id (Zalo `poll_id`).
pub type PollId = i64;

/// Limits of PC's poll v3 dialog (`groupPoll` defaults).
pub const POLL_MIN_OPTIONS: usize = 2;
pub const POLL_MAX_OPTIONS: usize = 30;
pub const POLL_MAX_QUESTION: usize = 200;
pub const POLL_MAX_OPTION: usize = 120;
/// Longest note or reminder text PC accepts.
pub const TOPIC_MAX_TEXT: usize = 3000;

// ---- polls -------------------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq, Eq)]
pub struct PollOption {
    pub id: i64,
    pub content: String,
    pub votes: u32,
    /// The account picked it.
    pub voted: bool,
    /// Who picked it (empty for anonymous polls).
    pub voters: Vec<UserId>,
}

zalo_redact::redacted_debug!(struct PollOption { id, votes, voted });

#[allow(clippy::struct_excessive_bools)] // the poll's independent settings
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Poll {
    pub id: PollId,
    pub conv: ConvId,
    pub creator: UserId,
    pub question: String,
    pub options: Vec<PollOption>,
    pub multi: bool,
    pub allow_add: bool,
    /// Voters hidden (anonymous).
    pub anonymous: bool,
    /// Results hidden until the account voted.
    pub hide_results: bool,
    pub closed: bool,
    pub deadline: Option<Timestamp>,
    pub created: Timestamp,
    /// The account voted.
    pub joined: bool,
    /// People who voted, as the server counts them (`num_vote`).
    pub voter_count: u32,
}

zalo_redact::redacted_debug!(struct Poll { conv, creator, multi, allow_add, anonymous, hide_results, closed, deadline, created, joined, voter_count });

/// One row of [`PollResults`].
#[derive(Clone, PartialEq)]
pub struct OptionResult {
    pub id: i64,
    pub content: String,
    pub votes: u32,
    /// Share of the people who voted, 0..=1 (rows of a multiple-choice poll can add up to more
    /// than 1).
    pub fraction: f32,
    pub voted: bool,
    /// Among the options with the most votes (and at least one).
    pub leading: bool,
}

zalo_redact::redacted_debug!(struct OptionResult { id, votes, voted, leading });

/// What a poll widget shows.
#[derive(Clone, Debug, PartialEq)]
pub struct PollResults {
    pub rows: Vec<OptionResult>,
    /// Distinct people who voted.
    pub voters: u32,
    /// Sum of all option votes.
    pub votes: u32,
    /// Counts and bars may be shown (not hidden until the account votes).
    pub visible: bool,
}

impl Poll {
    /// Who of `members` has not voted. `None` when the voters are not known (anonymous polls,
    /// results still hidden, or a poll listing fewer voters than the server counts).
    pub fn not_voted<'a>(&self, members: &'a [UserId]) -> Option<Vec<&'a UserId>> {
        if self.anonymous || !self.results().visible {
            return None;
        }
        let voted: HashSet<&UserId> = self.options.iter().flat_map(|o| &o.voters).collect();
        if voted.len() < usize::try_from(self.voter_count).unwrap_or(usize::MAX) {
            return None;
        }
        Some(members.iter().filter(|m| !voted.contains(m)).collect())
    }

    /// Open for votes at `now`: not locked and before the deadline.
    pub fn is_open(&self, now: Timestamp) -> bool {
        !self.closed && self.deadline.is_none_or(|d| now < d)
    }

    /// The options the account picked.
    pub fn selection(&self) -> Vec<i64> {
        self.options
            .iter()
            .filter(|o| o.voted)
            .map(|o| o.id)
            .collect()
    }

    /// The selection after clicking `option`: toggles it in a multiple-choice poll; in a single
    /// choice poll it replaces the pick, and clicking the pick again removes the vote.
    pub fn toggled(&self, option: i64) -> Vec<i64> {
        let mut sel = self.selection();
        if let Some(i) = sel.iter().position(|&o| o == option) {
            sel.remove(i);
        } else if self.multi {
            sel.push(option);
        } else {
            sel = vec![option];
        }
        sel
    }

    /// Applies the account's new selection locally (optimistic, until the server answers).
    pub fn set_selection(&mut self, me: &UserId, selection: &[i64]) {
        for o in &mut self.options {
            let now = selection.contains(&o.id);
            if now != o.voted {
                if now {
                    o.votes += 1;
                    if !self.anonymous && !o.voters.contains(me) {
                        o.voters.push(me.clone());
                    }
                } else {
                    o.votes = o.votes.saturating_sub(1);
                    o.voters.retain(|v| v != me);
                }
                o.voted = now;
            }
        }
        let joined = !selection.is_empty();
        if joined != self.joined {
            if joined {
                self.voter_count += 1;
            } else {
                self.voter_count = self.voter_count.saturating_sub(1);
            }
        }
        self.joined = joined;
    }

    /// Distinct voters: from the voter lists when the poll shows them, else the server count
    /// (never fewer than the votes of the most picked option).
    pub fn distinct_voters(&self) -> u32 {
        let max_votes = self.options.iter().map(|o| o.votes).max().unwrap_or(0);
        let listed: HashSet<&UserId> = self.options.iter().flat_map(|o| &o.voters).collect();
        let listed = u32::try_from(listed.len()).unwrap_or(u32::MAX);
        if listed > 0 {
            listed.max(max_votes)
        } else {
            self.voter_count.max(max_votes)
        }
    }

    /// The results as the widget shows them. Bars are each option's votes over the votes of all
    /// options (Zalo PC's option list, `weight = votes / sum of votes`).
    #[allow(clippy::cast_precision_loss)] // vote counts are small
    pub fn results(&self) -> PollResults {
        let voters = self.distinct_voters();
        let total: u32 = self.options.iter().map(|o| o.votes).sum();
        let max = self.options.iter().map(|o| o.votes).max().unwrap_or(0);
        let rows = self
            .options
            .iter()
            .map(|o| OptionResult {
                id: o.id,
                content: o.content.clone(),
                votes: o.votes,
                fraction: if total == 0 {
                    0.0
                } else {
                    o.votes as f32 / total as f32
                },
                voted: o.voted,
                leading: max > 0 && o.votes == max,
            })
            .collect();
        PollResults {
            rows,
            voters,
            votes: total,
            visible: !self.hide_results || self.joined || self.closed,
        }
    }
}

/// A poll to create.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, PartialEq, Eq)]
pub struct PollDraft {
    pub question: String,
    pub options: Vec<String>,
    pub multi: bool,
    pub allow_add: bool,
    pub hide_results: bool,
    pub anonymous: bool,
    pub deadline: Option<Timestamp>,
    pub pin: bool,
}

zalo_redact::redacted_debug!(struct PollDraft { multi, allow_add, hide_results, anonymous, deadline });

impl Default for PollDraft {
    /// PC's starting settings: multiple choice and adding options on, the rest off.
    fn default() -> Self {
        Self {
            question: String::new(),
            options: vec![String::new(); POLL_MIN_OPTIONS],
            multi: true,
            allow_add: true,
            hide_results: false,
            anonymous: false,
            deadline: None,
            pin: false,
        }
    }
}

/// Why a [`PollDraft`] cannot be sent.
#[derive(Clone, PartialEq, Eq)]
pub enum DraftError {
    EmptyQuestion,
    QuestionTooLong,
    TooFewOptions,
    TooManyOptions,
    OptionTooLong,
    DuplicateOption(String),
    PastTime,
    EmptyText,
    TextTooLong,
}

zalo_redact::redacted_debug!(
    enum DraftError {
        EmptyQuestion,
        QuestionTooLong,
        TooFewOptions,
        TooManyOptions,
        OptionTooLong,
        DuplicateOption,
        PastTime,
        EmptyText,
        TextTooLong,
    }
);

impl DraftError {
    pub fn text(&self) -> String {
        match self {
            Self::EmptyQuestion => "Enter a question.".into(),
            Self::QuestionTooLong => format!("The question is longer than {POLL_MAX_QUESTION}."),
            Self::TooFewOptions => format!("Add at least {POLL_MIN_OPTIONS} options."),
            Self::TooManyOptions => format!("At most {POLL_MAX_OPTIONS} options."),
            Self::OptionTooLong => format!("An option is longer than {POLL_MAX_OPTION}."),
            Self::DuplicateOption(o) => format!("\"{o}\" is already an option."),
            Self::PastTime => "Pick a time in the future.".into(),
            Self::EmptyText => "Enter some content.".into(),
            Self::TextTooLong => format!("The content is longer than {TOPIC_MAX_TEXT}."),
        }
    }
}

impl PollDraft {
    /// The draft as it is sent: question trimmed, options trimmed, blank ones dropped. Checks
    /// PC's rules (2..=30 unique options, deadline in the future).
    pub fn cleaned(&self, now: Timestamp) -> Result<Self, DraftError> {
        let question = self.question.trim().to_owned();
        if question.is_empty() {
            return Err(DraftError::EmptyQuestion);
        }
        if question.chars().count() > POLL_MAX_QUESTION {
            return Err(DraftError::QuestionTooLong);
        }
        let mut options: Vec<String> = Vec::new();
        for o in self
            .options
            .iter()
            .map(|o| o.trim())
            .filter(|o| !o.is_empty())
        {
            if o.chars().count() > POLL_MAX_OPTION {
                return Err(DraftError::OptionTooLong);
            }
            if options.iter().any(|x| x == o) {
                return Err(DraftError::DuplicateOption(o.to_owned()));
            }
            options.push(o.to_owned());
        }
        if options.len() < POLL_MIN_OPTIONS {
            return Err(DraftError::TooFewOptions);
        }
        if options.len() > POLL_MAX_OPTIONS {
            return Err(DraftError::TooManyOptions);
        }
        if self.deadline.is_some_and(|d| d <= now) {
            return Err(DraftError::PastTime);
        }
        Ok(Self {
            question,
            options,
            // PC turns "can add options" off while results are hidden.
            allow_add: self.allow_add && !self.hide_results,
            ..self.clone()
        })
    }
}

// ---- reminders ---------------------------------------------------------------------------------

/// How a reminder repeats (Zalo `repeat` and `repeatRule`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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

/// The `BYDAY` names, Monday first.
const WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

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

const DAY_MS: i64 = 86_400_000;

/// Days since 1970-01-01 of a civil date (H. Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date `(year, month 1..=12, day)` of a day count ([`days_from_civil`] inverse).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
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

fn days_in_month(y: i64, m: i64) -> i64 {
    let next = if m == 12 {
        days_from_civil(y + 1, 1, 1)
    } else {
        days_from_civil(y, m + 1, 1)
    };
    next - days_from_civil(y, m, 1)
}

fn add_months(start_local: i64, n: i64) -> i64 {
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
fn ics_text(s: &str) -> String {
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
fn ics_fold(line: &str) -> String {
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

// ---- notes -------------------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub conv: ConvId,
    pub title: String,
    pub creator: UserId,
    pub editor: UserId,
    pub created: Timestamp,
    pub edited: Timestamp,
    /// Pinned to the top of the chat, as far as zalor knows.
    pub pinned: bool,
}

zalo_redact::redacted_debug!(struct Note { conv, creator, editor, created, edited, pinned });

/// Checks a note's text.
pub fn clean_note(text: &str) -> Result<String, DraftError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(DraftError::EmptyText);
    }
    if text.chars().count() > TOPIC_MAX_TEXT {
        return Err(DraftError::TextTooLong);
    }
    Ok(text.to_owned())
}

// ---- commands and events -----------------------------------------------------------------------

/// What the UI asks for. Sent as [`Command::GroupTools`].
#[derive(Clone, PartialEq, Eq)]
pub enum ToolCommand {
    /// Load the polls, reminders and notes of `conv` (reminders only for 1-1).
    Load {
        conv: ConvId,
    },
    CreatePoll {
        conv: ConvId,
        draft: PollDraft,
    },
    /// Set the account's selection (empty = remove the vote).
    Vote {
        conv: ConvId,
        poll: PollId,
        options: Vec<i64>,
    },
    /// Add an option; `vote` also picks it. `keep` is the current selection.
    AddPollOption {
        conv: ConvId,
        poll: PollId,
        text: String,
        vote: bool,
        keep: Vec<i64>,
    },
    /// Fetch a poll's details (voters).
    RefreshPoll {
        conv: ConvId,
        poll: PollId,
    },
    LockPoll {
        conv: ConvId,
        poll: PollId,
    },
    /// Post the poll into its group's chat again.
    SharePoll {
        conv: ConvId,
        poll: PollId,
    },
    CreateReminder {
        conv: ConvId,
        draft: ReminderDraft,
    },
    EditReminder {
        conv: ConvId,
        id: String,
        creator: UserId,
        draft: ReminderDraft,
    },
    RemoveReminder {
        conv: ConvId,
        id: String,
    },
    /// Join (`accept`) or decline a group reminder.
    RespondReminder {
        conv: ConvId,
        id: String,
        accept: bool,
    },
    /// Who joined and who declined a group reminder.
    LoadReminderResponses {
        conv: ConvId,
        id: String,
    },
    CreateNote {
        conv: ConvId,
        text: String,
        pin: bool,
    },
    /// `pin`: `Some(true)` pin, `Some(false)` unpin, `None` leave as is.
    EditNote {
        conv: ConvId,
        id: String,
        text: String,
        pin: Option<bool>,
    },
}

zalo_redact::redacted_debug!(
    enum ToolCommand {
        SharePoll,
        Load,
        CreatePoll,
        Vote,
        AddPollOption,
        RefreshPoll,
        LockPoll,
        CreateReminder,
        EditReminder,
        RemoveReminder,
        RespondReminder,
        LoadReminderResponses,
        CreateNote,
        EditNote,
    }
);

/// What the client reports. Applied as [`crate::ClientEvent::GroupTools`].
#[derive(Clone, PartialEq, Eq)]
pub enum ToolEvent {
    /// Everything of `conv`, replacing what was there. `None` keeps a kind that was not loaded
    /// (for example polls in a 1-1 chat).
    Loaded {
        conv: ConvId,
        polls: Option<Vec<Poll>>,
        reminders: Option<Vec<Reminder>>,
        notes: Option<Vec<Note>>,
    },
    LoadFailed {
        conv: ConvId,
        reason: String,
    },
    /// A poll was created or changed (whole).
    PollUpdated(Poll),
    /// New option list of a poll (the `vote` / `option/add` answer).
    PollOptions {
        conv: ConvId,
        poll: PollId,
        options: Vec<PollOption>,
    },
    PollClosed {
        conv: ConvId,
        poll: PollId,
    },
    ReminderUpdated(Reminder),
    ReminderRemoved {
        conv: ConvId,
        id: String,
    },
    ReminderResponses {
        conv: ConvId,
        id: String,
        accepted: Vec<UserId>,
        declined: Vec<UserId>,
    },
    NoteUpdated(Note),
    NoteRemoved {
        conv: ConvId,
        id: String,
    },
    /// A reminder is due now (local timer or the server's push).
    ReminderDue {
        conv: ConvId,
        id: String,
        title: String,
        emoji: String,
        at: Timestamp,
    },
}

zalo_redact::redacted_debug!(
    enum ToolEvent {
        Loaded,
        LoadFailed,
        PollOptions,
        PollClosed,
        ReminderRemoved,
        ReminderResponses,
        NoteRemoved,
        ReminderDue,
    },
    nested {
        PollUpdated,
        ReminderUpdated,
        NoteUpdated
    }
);

/// The tools of one conversation.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Board {
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub polls: Vec<Poll>,
    pub reminders: Vec<Reminder>,
    pub notes: Vec<Note>,
    /// Member answers of reminders, by id (accepted, declined).
    pub responses: HashMap<String, (Vec<UserId>, Vec<UserId>)>,
}

zalo_redact::redacted_debug!(struct Board { loaded, loading });

impl Board {
    pub fn poll(&self, id: PollId) -> Option<&Poll> {
        self.polls.iter().find(|p| p.id == id)
    }

    pub fn reminder(&self, id: &str) -> Option<&Reminder> {
        self.reminders.iter().find(|r| r.id == id)
    }

    pub fn note(&self, id: &str) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    fn sort(&mut self) {
        self.polls
            .sort_by(|a, b| b.created.cmp(&a.created).then(b.id.cmp(&a.id)));
        self.reminders.sort_by_key(|r| r.start);
        self.notes.sort_by_key(|n| std::cmp::Reverse(n.edited));
    }
}

/// A due reminder waiting for the user to dismiss its in-app card.
#[derive(Clone, PartialEq, Eq)]
pub struct DueReminder {
    pub conv: ConvId,
    pub id: String,
    pub title: String,
    pub emoji: String,
    pub at: Timestamp,
}

zalo_redact::redacted_debug!(struct DueReminder { conv, at });

/// Polls, reminders and notes by conversation. Part of [`crate::State`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupTools {
    boards: HashMap<ConvId, Board>,
    due: Vec<DueReminder>,
    /// Bumped on every change.
    rev: u64,
}

fn wrap(c: ToolCommand) -> Command {
    Command::GroupTools(c)
}

impl GroupTools {
    pub fn board(&self, conv: &ConvId) -> Option<&Board> {
        self.boards.get(conv)
    }

    /// The poll `id` on whichever loaded board has it (poll ids are server-wide).
    pub fn find_poll(&self, id: PollId) -> Option<&Poll> {
        self.boards.values().find_map(|b| b.poll(id))
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn due(&self) -> &[DueReminder] {
        &self.due
    }

    pub fn dismiss_due(&mut self, index: usize) {
        if index < self.due.len() {
            self.due.remove(index);
            self.rev += 1;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.boards.clear();
        self.due.clear();
        self.rev += 1;
    }

    fn board_mut(&mut self, conv: &ConvId) -> &mut Board {
        self.rev += 1;
        self.boards.entry(conv.clone()).or_default()
    }

    // ---- intents (UI -> client) ------------------------------------------------------------

    /// Loads `conv` unless it is loaded or loading (`force` reloads).
    pub fn load(&mut self, conv: &ConvId, force: bool) -> Option<Command> {
        let board = self.board_mut(conv);
        if board.loading || (board.loaded && !force) {
            return None;
        }
        board.loading = true;
        Some(wrap(ToolCommand::Load { conv: conv.clone() }))
    }

    /// Clicking `option` in a poll: toggles the account's vote, optimistically.
    pub fn vote(
        &mut self,
        me: &UserId,
        conv: &ConvId,
        poll: PollId,
        option: i64,
        now: Timestamp,
    ) -> Option<Command> {
        let board = self.boards.get_mut(conv)?;
        let p = board.polls.iter_mut().find(|p| p.id == poll)?;
        if !p.is_open(now) {
            return None;
        }
        let options = p.toggled(option);
        p.set_selection(me, &options);
        self.rev += 1;
        Some(wrap(ToolCommand::Vote {
            conv: conv.clone(),
            poll,
            options,
        }))
    }

    /// Removes the account's vote.
    pub fn unvote(
        &mut self,
        me: &UserId,
        conv: &ConvId,
        poll: PollId,
        now: Timestamp,
    ) -> Option<Command> {
        let board = self.boards.get_mut(conv)?;
        let p = board.polls.iter_mut().find(|p| p.id == poll)?;
        if !p.is_open(now) || !p.joined {
            return None;
        }
        p.set_selection(me, &[]);
        self.rev += 1;
        Some(wrap(ToolCommand::Vote {
            conv: conv.clone(),
            poll,
            options: Vec::new(),
        }))
    }

    pub fn add_option(
        &self,
        conv: &ConvId,
        poll: PollId,
        text: &str,
        now: Timestamp,
    ) -> Option<Command> {
        let p = self.board(conv)?.poll(poll)?;
        let text = text.trim();
        if text.is_empty()
            || !p.allow_add
            || !p.is_open(now)
            || p.options.iter().any(|o| o.content == text)
        {
            return None;
        }
        // Like PC, a new option is picked right away; a single-choice poll moves the vote to it.
        let keep = if p.multi { p.selection() } else { Vec::new() };
        Some(wrap(ToolCommand::AddPollOption {
            conv: conv.clone(),
            poll,
            text: text.to_owned(),
            vote: true,
            keep,
        }))
    }

    /// Answers a group reminder, optimistically.
    pub fn respond(&mut self, conv: &ConvId, id: &str, accept: bool) -> Option<Command> {
        let board = self.boards.get_mut(conv)?;
        let r = board.reminders.iter_mut().find(|r| r.id == id)?;
        let response = if accept {
            ReminderResponse::Accepted
        } else {
            ReminderResponse::Declined
        };
        if r.my_response == response {
            return None;
        }
        r.respond(response);
        self.rev += 1;
        Some(wrap(ToolCommand::RespondReminder {
            conv: conv.clone(),
            id: id.to_owned(),
            accept,
        }))
    }

    /// Removes a reminder (optimistically).
    pub fn remove_reminder(&mut self, conv: &ConvId, id: &str) -> Option<Command> {
        let board = self.boards.get_mut(conv)?;
        let before = board.reminders.len();
        board.reminders.retain(|r| r.id != id);
        if board.reminders.len() == before {
            return None;
        }
        self.rev += 1;
        Some(wrap(ToolCommand::RemoveReminder {
            conv: conv.clone(),
            id: id.to_owned(),
        }))
    }

    // ---- reducer (client -> model) ---------------------------------------------------------

    #[allow(clippy::too_many_lines, reason = "one arm per event")]
    pub(crate) fn apply(&mut self, event: ToolEvent) {
        match event {
            ToolEvent::Loaded {
                conv,
                polls,
                reminders,
                notes,
            } => {
                let b = self.board_mut(&conv);
                b.loaded = true;
                b.loading = false;
                b.error = None;
                if let Some(p) = polls {
                    b.polls = p;
                }
                if let Some(r) = reminders {
                    b.reminders = r;
                }
                if let Some(n) = notes {
                    b.notes = n;
                }
                b.sort();
            }
            ToolEvent::LoadFailed { conv, reason } => {
                let b = self.board_mut(&conv);
                b.loading = false;
                b.loaded = true;
                b.error = Some(reason);
            }
            ToolEvent::PollUpdated(poll) => {
                let b = self.board_mut(&poll.conv.clone());
                match b.polls.iter_mut().find(|p| p.id == poll.id) {
                    Some(p) => *p = poll,
                    None => b.polls.push(poll),
                }
                b.sort();
            }
            ToolEvent::PollOptions {
                conv,
                poll,
                options,
            } => {
                if let Some(p) = self
                    .board_mut(&conv)
                    .polls
                    .iter_mut()
                    .find(|p| p.id == poll)
                {
                    p.joined = options.iter().any(|o| o.voted);
                    p.options = options;
                    let voters: HashSet<&UserId> =
                        p.options.iter().flat_map(|o| &o.voters).collect();
                    if !voters.is_empty() {
                        p.voter_count = u32::try_from(voters.len()).unwrap_or(u32::MAX);
                    }
                }
            }
            ToolEvent::PollClosed { conv, poll } => {
                if let Some(p) = self
                    .board_mut(&conv)
                    .polls
                    .iter_mut()
                    .find(|p| p.id == poll)
                {
                    p.closed = true;
                }
            }
            ToolEvent::ReminderUpdated(r) => {
                let b = self.board_mut(&r.conv.clone());
                match b.reminders.iter_mut().find(|x| x.id == r.id) {
                    Some(x) => *x = r,
                    None => b.reminders.push(r),
                }
                b.sort();
            }
            ToolEvent::ReminderRemoved { conv, id } => {
                let b = self.board_mut(&conv);
                b.reminders.retain(|r| r.id != id);
                b.responses.remove(&id);
            }
            ToolEvent::ReminderResponses {
                conv,
                id,
                accepted,
                declined,
            } => {
                let b = self.board_mut(&conv);
                if let Some(r) = b.reminders.iter_mut().find(|r| r.id == id) {
                    r.accepted = u32::try_from(accepted.len()).unwrap_or(u32::MAX);
                    r.declined = u32::try_from(declined.len()).unwrap_or(u32::MAX);
                }
                b.responses.insert(id, (accepted, declined));
            }
            ToolEvent::NoteUpdated(n) => {
                let b = self.board_mut(&n.conv.clone());
                match b.notes.iter_mut().find(|x| x.id == n.id) {
                    Some(x) => *x = n,
                    None => b.notes.push(n),
                }
                b.sort();
            }
            ToolEvent::NoteRemoved { conv, id } => {
                self.board_mut(&conv).notes.retain(|n| n.id != id);
            }
            ToolEvent::ReminderDue {
                conv,
                id,
                title,
                emoji,
                at,
            } => {
                if !self.due.iter().any(|d| d.id == id && d.at == at) {
                    self.due.push(DueReminder {
                        conv,
                        id,
                        title,
                        emoji,
                        at,
                    });
                    self.rev += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> UserId {
        UserId::new("me")
    }

    fn option(id: i64, count: u32, who: &[&str], picked: bool) -> PollOption {
        PollOption {
            id,
            content: format!("o{id}"),
            votes: count,
            voted: picked,
            voters: who.iter().map(|v| UserId::new(*v)).collect(),
        }
    }

    fn poll(multi: bool) -> Poll {
        Poll {
            id: 1,
            conv: ConvId::new("g:1"),
            question: "Q".into(),
            multi,
            options: vec![
                option(1, 2, &["a", "b"], false),
                option(2, 1, &["a"], false),
                option(3, 0, &[], false),
            ],
            voter_count: 2,
            ..Poll::default()
        }
    }

    #[test]
    fn results_are_shares_of_all_votes() {
        let r = poll(true).results();
        assert_eq!(r.voters, 2);
        assert_eq!(r.votes, 3);
        assert!((r.rows[0].fraction - 2.0 / 3.0).abs() < 1e-6);
        assert!((r.rows[1].fraction - 1.0 / 3.0).abs() < 1e-6);
        assert!(r.rows[0].leading && !r.rows[1].leading && !r.rows[2].leading);
        assert!(r.visible);
    }

    #[test]
    fn hidden_results_show_after_voting_or_closing() {
        let mut p = poll(false);
        p.hide_results = true;
        assert!(!p.results().visible);
        p.set_selection(&me(), &[3]);
        assert!(p.results().visible);
        p.set_selection(&me(), &[]);
        p.closed = true;
        assert!(p.results().visible);
    }

    #[test]
    fn anonymous_polls_count_from_the_server() {
        let mut p = poll(true);
        p.anonymous = true;
        for o in &mut p.options {
            o.voters.clear();
        }
        p.voter_count = 4;
        assert_eq!(p.results().voters, 4);
        assert!((p.results().rows[0].fraction - 2.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn single_choice_toggle_moves_and_removes_the_vote() {
        let mut p = poll(false);
        assert_eq!(p.toggled(2), [2]);
        p.set_selection(&me(), &[2]);
        assert_eq!(p.options[1].votes, 2);
        assert!(p.joined);
        assert_eq!(p.voter_count, 3);
        assert_eq!(p.toggled(1), [1]);
        p.set_selection(&me(), &p.toggled(1));
        assert_eq!((p.options[0].votes, p.options[1].votes), (3, 1));
        assert_eq!(p.toggled(1), Vec::<i64>::new());
        p.set_selection(&me(), &[]);
        assert!(!p.joined);
        assert_eq!(p.voter_count, 2);
        assert_eq!(p.options[0].voters.len(), 2);
    }

    #[test]
    fn multi_choice_toggle_adds() {
        let mut p = poll(true);
        p.set_selection(&me(), &p.toggled(1));
        p.set_selection(&me(), &p.toggled(3));
        assert_eq!(p.selection(), [1, 3]);
        assert_eq!(p.distinct_voters(), 3);
        p.set_selection(&me(), &p.toggled(1));
        assert_eq!(p.selection(), [3]);
    }

    #[test]
    fn closed_or_expired_polls_take_no_votes() {
        let mut tools = GroupTools::default();
        let conv = ConvId::new("g:1");
        let mut p = poll(true);
        p.deadline = Some(Timestamp(100));
        tools.apply(ToolEvent::PollUpdated(p));
        assert!(tools.vote(&me(), &conv, 1, 1, Timestamp(99)).is_some());
        assert!(tools.vote(&me(), &conv, 1, 1, Timestamp(100)).is_none());
        let board = tools.board(&conv).unwrap();
        assert_eq!(board.poll(1).unwrap().selection(), [1]);
    }

    #[test]
    fn vote_response_replaces_options() {
        let mut tools = GroupTools::default();
        let conv = ConvId::new("g:1");
        tools.apply(ToolEvent::PollUpdated(poll(true)));
        tools.apply(ToolEvent::PollOptions {
            conv: conv.clone(),
            poll: 1,
            options: vec![option(1, 3, &["a", "b", "me"], true)],
        });
        let p = tools.board(&conv).unwrap().poll(1).unwrap();
        assert!(p.joined);
        assert_eq!(p.voter_count, 3);
    }

    #[test]
    fn poll_draft_rules() {
        let now = Timestamp(1000);
        let mut d = PollDraft {
            question: "  Đi đâu? ".into(),
            options: vec![" A ".into(), String::new(), "B".into()],
            hide_results: true,
            ..PollDraft::default()
        };
        let c = d.cleaned(now).unwrap();
        assert_eq!(c.question, "Đi đâu?");
        assert_eq!(c.options, ["A", "B"]);
        assert!(!c.allow_add);
        d.options.push("A".into());
        assert_eq!(d.cleaned(now), Err(DraftError::DuplicateOption("A".into())));
        d.options = vec!["A".into()];
        assert_eq!(d.cleaned(now), Err(DraftError::TooFewOptions));
        d.options = vec!["A".into(), "B".into()];
        d.deadline = Some(now);
        assert_eq!(d.cleaned(now), Err(DraftError::PastTime));
        d.question = " ".into();
        assert_eq!(d.cleaned(now), Err(DraftError::EmptyQuestion));
    }

    const H: i64 = 3_600_000;

    /// ms of a UTC civil date-time.
    fn utc(y: i64, m: i64, d: i64, h: i64) -> Timestamp {
        Timestamp(days_from_civil(y, m, d) * DAY_MS + h * H)
    }

    #[test]
    fn civil_roundtrip() {
        for z in [-1, 0, 59, 10_956, 19_782, 20_000, 2_932_896] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
    }

    #[test]
    fn one_off_reminders() {
        let start = utc(2026, 12, 6, 2);
        assert_eq!(
            next_occurrence(start, Repeat::None, utc(2026, 12, 1, 0), 0),
            Some(start)
        );
        assert_eq!(
            next_occurrence(start, Repeat::None, utc(2026, 12, 7, 0), 0),
            None
        );
        assert_eq!(
            next_occurrence(start, Repeat::Custom, utc(2026, 12, 7, 0), 0),
            None
        );
    }

    #[test]
    fn daily_and_weekly_reminders() {
        let start = utc(2026, 12, 6, 2);
        assert_eq!(
            next_occurrence(start, Repeat::Daily, utc(2026, 12, 9, 1), 0),
            Some(utc(2026, 12, 9, 2))
        );
        assert_eq!(
            next_occurrence(start, Repeat::Daily, utc(2026, 12, 9, 2), 0),
            Some(utc(2026, 12, 9, 2))
        );
        assert_eq!(
            next_occurrence(start, Repeat::Daily, utc(2026, 12, 9, 3), 0),
            Some(utc(2026, 12, 10, 2))
        );
        assert_eq!(
            next_occurrence(start, Repeat::Weekly, utc(2026, 12, 7, 0), 0),
            Some(utc(2026, 12, 13, 2))
        );
    }

    #[test]
    fn monthly_reminders_follow_the_local_calendar() {
        // 31 Jan 2026, 08:00 in UTC+7 (01:00 UTC).
        let off = 7 * 3600;
        let start = utc(2026, 1, 31, 1);
        // February has no 31st: its last day.
        assert_eq!(
            next_occurrence(start, Repeat::Monthly, utc(2026, 2, 1, 0), off),
            Some(utc(2026, 2, 28, 1))
        );
        assert_eq!(
            next_occurrence(start, Repeat::Monthly, utc(2026, 3, 1, 0), off),
            Some(utc(2026, 3, 31, 1))
        );
        assert_eq!(
            next_occurrence(start, Repeat::Monthly, utc(2028, 2, 2, 0), off),
            Some(utc(2028, 2, 29, 1))
        );
        // The local date matters: 1 Mar 06:00 local is still 28 Feb in UTC.
        let start = utc(2026, 2, 28, 23); // 1 Mar 2026, 06:00 at UTC+7
        assert_eq!(
            next_occurrence(start, Repeat::Monthly, utc(2026, 3, 2, 0), off),
            Some(utc(2026, 3, 31, 23)) // 1 Apr, 06:00 local
        );
    }

    #[test]
    fn reminder_answers_and_due_cards() {
        let conv = ConvId::new("g:1");
        let mut tools = GroupTools::default();
        tools.apply(ToolEvent::ReminderUpdated(Reminder {
            id: "r".into(),
            conv: conv.clone(),
            accepted: 2,
            ..Reminder::default()
        }));
        assert!(tools.respond(&conv, "r", true).is_some());
        assert!(tools.respond(&conv, "r", true).is_none());
        assert!(tools.respond(&conv, "r", false).is_some());
        let r = tools.board(&conv).unwrap().reminder("r").unwrap();
        assert_eq!((r.accepted, r.declined), (2, 1));
        let due = ToolEvent::ReminderDue {
            conv: conv.clone(),
            id: "r".into(),
            title: "t".into(),
            emoji: String::new(),
            at: Timestamp(5),
        };
        tools.apply(due.clone());
        tools.apply(due);
        assert_eq!(tools.due().len(), 1);
        tools.dismiss_due(0);
        assert!(tools.due().is_empty());
        assert!(tools.remove_reminder(&conv, "r").is_some());
        assert!(tools.board(&conv).unwrap().reminders.is_empty());
    }

    #[test]
    fn load_once_unless_forced() {
        let conv = ConvId::new("g:1");
        let mut tools = GroupTools::default();
        assert!(tools.load(&conv, false).is_some());
        assert!(tools.load(&conv, false).is_none());
        tools.apply(ToolEvent::Loaded {
            conv: conv.clone(),
            polls: Some(vec![]),
            reminders: None,
            notes: Some(vec![]),
        });
        assert!(tools.load(&conv, false).is_none());
        assert!(tools.load(&conv, true).is_some());
    }
}

#[cfg(test)]
mod repeat_tests {
    use super::*;

    // 2026-12-07 09:00 UTC was a Monday.
    const MONDAY_9: i64 = 1_796_634_000_000;

    #[test]
    fn rules_round_trip() {
        for r in [
            Repeat::Daily,
            Repeat::Weekly,
            Repeat::WeeklyOn(0b10001),
            Repeat::Monthly,
            Repeat::Yearly,
        ] {
            assert_eq!(Repeat::from_rule(r.to_wire(), &r.rule(), 1), r);
        }
        assert_eq!(Repeat::None.rule(), "");
        // Weekly on the start's own day is plain weekly.
        assert_eq!(
            Repeat::from_rule(2, "RRULE:FREQ=WEEKLY;BYDAY=TU;", 1),
            Repeat::Weekly
        );
        assert_eq!(Repeat::from_rule(4, "", 0), Repeat::Yearly);
        assert_eq!(
            Repeat::from_rule(4, "RRULE:FREQ=DAILY;INTERVAL=3;", 0),
            Repeat::Custom
        );
    }

    #[test]
    fn chosen_days_and_years_come_round() {
        let start = Timestamp(MONDAY_9);
        assert_eq!(weekday(start, 0), 0);
        let mon_fri = Repeat::WeeklyOn(0b10001);
        let after = |d: i64| Timestamp(MONDAY_9 + d * DAY_MS);
        assert_eq!(next_occurrence(start, mon_fri, after(1), 0), Some(after(4)));
        assert_eq!(next_occurrence(start, mon_fri, after(5), 0), Some(after(7)));
        // Not before the start, and only on a chosen day.
        let wed = Repeat::WeeklyOn(0b100);
        assert_eq!(next_occurrence(start, wed, after(-30), 0), Some(after(2)));
        assert_eq!(
            next_occurrence(start, Repeat::Yearly, after(1), 0),
            Some(after(365))
        );
    }
}

#[cfg(test)]
mod not_voted_tests {
    use super::*;

    #[test]
    fn lists_members_without_a_vote_only_when_voters_are_known() {
        let members = [UserId::new("a"), UserId::new("b")];
        let mut poll = Poll {
            options: vec![PollOption {
                votes: 1,
                voters: vec![UserId::new("a")],
                ..PollOption::default()
            }],
            voter_count: 1,
            ..Poll::default()
        };
        assert_eq!(poll.not_voted(&members), Some(vec![&members[1]]));
        poll.voter_count = 2;
        assert_eq!(poll.not_voted(&members), None);
        poll.voter_count = 1;
        poll.anonymous = true;
        assert_eq!(poll.not_voted(&members), None);
    }
}

#[cfg(test)]
mod ics_tests {
    use super::*;

    #[test]
    fn a_reminder_becomes_a_calendar_event() {
        let r = Reminder {
            id: "../7".into(),
            title: "Họp, nhóm;\nphòng \\2".into(),
            // 2026-12-07 09:00 UTC.
            start: Timestamp(1_796_634_000_000),
            repeat: Repeat::WeeklyOn(0b10001),
            ..Reminder::default()
        };
        let ics = r.to_ics(7 * 3600, Timestamp(1_796_634_000_000));
        assert!(ics.contains("UID:7@zalor\r\n"), "{ics}");
        assert!(ics.contains("DTSTAMP:20261207T090000Z\r\n"), "{ics}");
        assert!(ics.contains("DTSTART:20261207T160000\r\n"), "{ics}");
        assert!(
            ics.contains("SUMMARY:Họp\\, nhóm\\;\\nphòng \\\\2\r\n"),
            "{ics}"
        );
        assert!(
            ics.contains("RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,FR\r\n"),
            "{ics}"
        );
        assert!(
            ics_fold(&"á".repeat(80))
                .split("\r\n")
                .all(|l| l.len() <= 75)
        );
    }
}
