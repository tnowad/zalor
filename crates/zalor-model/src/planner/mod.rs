//! Everything with a date: the account's own reminders (also by the lunar calendar), what is
//! known of the chats' reminders and polls, the words a date is written in, and calendar files.
//! All of it stays on this device: it is kept with the account's chat cache, goes at sign-out and
//! is never sent to Zalo.

pub mod civil;
pub mod ics;
pub mod lunar;
pub mod phrase;

use serde::{Deserialize, Serialize};

use crate::group_tools::Repeat;
use crate::ids::{ConvId, MsgId};

use civil::{DAY_MS, Local, Zone, date_of, to_local, to_utc};
use lunar::LunarDate;

/// Most reminders of the account's own, and most chat reminders and polls remembered.
pub const MAX_OWN: usize = 2000;
/// Most characters of a title.
pub const MAX_TITLE: usize = 500;
/// Most single times of one repeat remembered as done or put off.
pub const MAX_SKIPPED: usize = 400;
/// Two times of a repeat this close are the same one (the zone may have moved between).
const SAME_TIME: i64 = DAY_MS / 2;

/// How a reminder of the account's own repeats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Every {
    #[default]
    Once,
    Daily,
    Weekly,
    Monthly,
    Yearly,
    /// On the same day of every lunar month (the month's last day where it is shorter).
    LunarMonthly,
    /// On the same lunar day every lunar year.
    LunarYearly,
}

impl Every {
    pub const ALL: [Self; 7] = [
        Self::Once,
        Self::Daily,
        Self::Weekly,
        Self::Monthly,
        Self::Yearly,
        Self::LunarMonthly,
        Self::LunarYearly,
    ];
}

/// A reminder of the account's own, on this device.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Own {
    pub id: u64,
    pub title: String,
    /// The first time, in Unix milliseconds.
    pub at: i64,
    /// The time zone it was set in, in seconds: a repeat keeps that clock time wherever it is.
    pub offset: i32,
    pub every: Every,
    pub conv: Option<ConvId>,
    /// The message it was made from.
    pub msg: Option<MsgId>,
    /// Times up to this one have been said.
    pub told: i64,
    /// Single times of a repeat that were done or put off; the others stay.
    pub skipped: Vec<i64>,
    /// A one-off that was done.
    pub done: bool,
    /// Its `UID` in calendar files: random, or that of the file it was read from.
    pub uid: Option<String>,
}

zalo_redact::redacted_debug!(struct Own { id, at, every, done });

impl Own {
    /// The first time after `after` (Unix milliseconds).
    pub fn next_after(&self, after: i64, zone: Zone<'_>) -> Option<i64> {
        if self.every == Every::Once {
            return (self.at > after).then_some(self.at);
        }
        let start = Local {
            ms: self.at.saturating_add(i64::from(self.offset) * 1000),
        };
        // Look from a day earlier: the zone may have moved since it was set.
        let mut from = to_local(after.max(self.at - 1), zone).ms - DAY_MS;
        for _ in 0..8 {
            let local = next_local(self.every, start, from)?;
            let at = to_utc(local, zone);
            if at > after {
                return Some(at);
            }
            from = local.ms + 1;
        }
        None
    }

    /// The alarm for its time `at`: a repeat is a time of day, wherever the device is; a
    /// one-off is a moment.
    pub fn alarm(&self, at: i64, zone: Zone<'_>) -> Alarm {
        if self.every == Every::Once {
            return Alarm::moment(at);
        }
        let time = self
            .at
            .saturating_add(i64::from(self.offset) * 1000)
            .rem_euclid(DAY_MS);
        // The time of day as set, also where summer time skipped it that day.
        let landed = to_local(at, zone).ms;
        let off = (time - landed + DAY_MS / 2).rem_euclid(DAY_MS) - DAY_MS / 2;
        Alarm {
            at,
            local: Some(landed + off),
        }
    }

    /// The next time that is still to be said.
    pub fn pending(&self, zone: Zone<'_>) -> Option<i64> {
        if self.done {
            return None;
        }
        let next = |after| self.next_after(after, zone);
        first_kept(&self.skipped, self.told, next)
    }
}

/// Whether the time `at` of a repeat was done or put off.
pub(crate) fn is_skipped(skipped: &[i64], at: i64) -> bool {
    skipped
        .iter()
        .any(|s| s.abs_diff(at) < SAME_TIME.unsigned_abs())
}

/// Remembers that the time `at` is not to be said.
pub(crate) fn skip(skipped: &mut Vec<i64>, at: i64) {
    if !is_skipped(skipped, at) {
        if skipped.len() >= MAX_SKIPPED {
            skipped.remove(0);
        }
        skipped.push(at);
    }
}

fn first_kept(skipped: &[i64], after: i64, next: impl Fn(i64) -> Option<i64>) -> Option<i64> {
    let mut at = next(after)?;
    for _ in 0..=skipped.len() {
        if !is_skipped(skipped, at) {
            return Some(at);
        }
        at = next(at)?;
    }
    None
}

/// The first local time at or after `from` of the repeat `every` that starts at `start`.
fn next_local(every: Every, start: Local, from: i64) -> Option<Local> {
    let from = from.max(start.ms);
    let repeat = match every {
        Every::Once => return (start.ms >= from).then_some(start),
        Every::Daily => Repeat::Daily,
        Every::Weekly => Repeat::Weekly,
        Every::Monthly => Repeat::Monthly,
        Every::Yearly => Repeat::Yearly,
        Every::LunarMonthly | Every::LunarYearly => return next_lunar(every, start, from),
    };
    crate::group_tools::next_occurrence(
        crate::ids::Timestamp(start.ms),
        repeat,
        crate::ids::Timestamp(from),
        0,
    )
    .map(|t| Local { ms: t.millis() })
}

fn next_lunar(every: Every, start: Local, from: i64) -> Option<Local> {
    let first = lunar::to_lunar(start.date())?;
    let time = start.ms.rem_euclid(DAY_MS);
    let at = |day: i64| Local {
        ms: day * DAY_MS + time,
    };
    let begin = Local { ms: from }.day();
    if every == Every::LunarMonthly {
        // From day to day of the month in jumps: a few conversions, not one a day.
        let mut day = begin;
        for _ in 0..8 {
            let l = lunar::to_lunar(date_of(day))?;
            // The 30th of a short month is its 29th.
            let last = first.day == 30
                && l.day == 29
                && lunar::to_lunar(date_of(day + 1)).is_some_and(|n| n.day == 1);
            if (l.day == first.day || last) && at(day).ms >= from {
                return Some(at(day));
            }
            let step = if l.day < first.day {
                i64::from(first.day.min(29).saturating_sub(l.day))
            } else {
                // To the 30th, or the first of the next month.
                30 - i64::from(l.day)
            };
            day += step.max(1);
        }
        return None;
    }
    let year = lunar::to_lunar(date_of(begin))?.year;
    (year - 1..year + 4).find_map(|year| {
        let wanted = LunarDate {
            year,
            leap: false,
            ..first
        };
        let date = lunar::to_solar(wanted).or_else(|| {
            lunar::to_solar(LunarDate {
                day: first.day.min(29),
                ..wanted
            })
        })?;
        let t = at(civil::day_number(date));
        (t.ms >= from).then_some(t)
    })
}

/// A time for the system's alarms. The system moves a clock time itself when the time zone
/// changes while zalor is closed; a moment stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Alarm {
    pub at: i64,
    /// The local date and time meant, as [`civil::Local::ms`]; `None` for a moment.
    pub local: Option<i64>,
}

impl Alarm {
    pub fn moment(at: i64) -> Self {
        Self { at, local: None }
    }

    /// The clock time `at` falls on in `zone`.
    pub fn wall(at: i64, zone: Zone<'_>) -> Self {
        Self {
            at,
            local: Some(to_local(at, zone).ms),
        }
    }

    /// The instant in `zone`.
    pub fn resolve(self, zone: Zone<'_>) -> i64 {
        self.local.map_or(self.at, |ms| to_utc(Local { ms }, zone))
    }
}

/// A chat's reminder or a poll's end, as last seen on this device.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub conv: ConvId,
    pub id: String,
    pub poll: bool,
    pub title: String,
    /// The first time, or the poll's end.
    pub at: i64,
    pub repeat: Repeat,
    /// It is for this account (not declined, not only its creator's).
    pub mine: bool,
    /// Times up to this one have been said; 0 until the next look.
    pub told: i64,
    /// Single times done or put off here.
    pub skipped: Vec<i64>,
}

zalo_redact::redacted_debug!(struct Seen { conv, poll, at, mine });

impl Seen {
    pub fn next_after(&self, after: i64, zone: Zone<'_>) -> Option<i64> {
        crate::group_tools::next_occurrence(
            crate::ids::Timestamp(self.at),
            self.repeat,
            crate::ids::Timestamp(after.saturating_add(1)),
            zone(after),
        )
        .map(crate::ids::Timestamp::millis)
    }

    /// The next time zalor is to say it; a poll's is its end.
    pub fn pending(&self, zone: Zone<'_>) -> Option<i64> {
        if !self.mine || self.told == 0 {
            return None;
        }
        let next = |after| self.next_after(after, zone);
        first_kept(&self.skipped, self.told, next)
    }
}

/// The dated things of [`crate::organizer::Organizer`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Planner {
    pub own: Vec<Own>,
    pub seen: Vec<Seen>,
    pub last_id: u64,
}

impl Planner {
    pub fn is_empty(&self) -> bool {
        self.own.is_empty() && self.seen.is_empty()
    }

    pub fn own(&self, id: u64) -> Option<&Own> {
        self.own.iter().find(|o| o.id == id)
    }

    pub fn own_mut(&mut self, id: u64) -> Option<&mut Own> {
        self.own.iter_mut().find(|o| o.id == id)
    }

    /// Keeps `own` under a new id, its title cut; `None` when there are too many.
    pub fn add(&mut self, mut own: Own) -> Option<u64> {
        if self.own.len() >= MAX_OWN {
            return None;
        }
        self.last_id += 1;
        own.id = self.last_id;
        own.title = clean_title(&own.title);
        if own.uid.is_none() {
            own.uid = Some(new_uid(&own));
        }
        self.own.push(own);
        Some(self.last_id)
    }

    /// Puts back `own` as it was (undo).
    pub fn restore(&mut self, own: Own) {
        match self.own_mut(own.id) {
            Some(o) => *o = own,
            None => self.own.push(own),
        }
    }

    /// Takes in what a cache holds, keeping what is here already.
    pub(crate) fn merge(&mut self, cached: Self) {
        for own in cached.own {
            if self.own(own.id).is_none() {
                self.own.push(own);
            }
        }
        for seen in cached.seen {
            match self
                .seen
                .iter_mut()
                .find(|s| s.conv == seen.conv && s.id == seen.id && s.poll == seen.poll)
            {
                // What just arrived is newer; what was said stays said.
                Some(s) => {
                    s.told = s.told.max(seen.told);
                    for at in seen.skipped {
                        skip(&mut s.skipped, at);
                    }
                }
                None => self.seen.push(seen),
            }
        }
        self.last_id = self.last_id.max(cached.last_id);
    }
}

/// A `UID` no other device makes: from the standard library's random hasher keys (where the
/// platform has them), the time it was made and what it says.
fn new_uid(own: &Own) -> String {
    use sha2::{Digest as _, Sha256};
    use std::hash::{BuildHasher as _, RandomState};

    let mut hash = Sha256::new();
    hash.update(RandomState::new().hash_one(own.id).to_le_bytes());
    for n in [own.told, own.at, i64::from(own.offset)] {
        hash.update(n.to_le_bytes());
    }
    hash.update(own.id.to_le_bytes());
    hash.update(own.title.as_bytes());
    let bytes = hash.finalize();
    format!("{}@zalor", short_hex(&bytes))
}

/// The first 16 bytes of a digest in hex.
fn short_hex(digest: &[u8]) -> String {
    let mut first = [0; 16];
    for (to, from) in first.iter_mut().zip(digest) {
        *to = *from;
    }
    format!("{:032x}", u128::from_be_bytes(first))
}

/// A title as kept: one line, at most [`MAX_TITLE`] characters.
pub fn clean_title(text: &str) -> String {
    text.split_whitespace()
        .flat_map(|w| w.chars().chain([' ']))
        .filter(|c| !c.is_control())
        .take(MAX_TITLE)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[cfg(test)]
mod tests;
