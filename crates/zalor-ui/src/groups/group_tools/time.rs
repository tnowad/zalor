//! Picking a time for reminders and poll deadlines, the way PC's chips work: "In 15 minutes",
//! "In 30 minutes" (the default), "9:00 tomorrow" or "Other" (a typed date and time).

use crate::components::tabs;
use crate::i18n::{t, tf};
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use egui::{RichText, Ui};
use zalor_model::Timestamp;

use crate::components::text_field::TextField;
use crate::keyboard::Kind;
use crate::tokens::{size, text};
use crate::{input_mode, theme};

/// One of the time chips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quick {
    In15,
    #[default]
    In30,
    TomorrowNine,
    Other,
    /// Reminders only, as Zalo Android offers them.
    In60,
    LaterToday,
}

impl Quick {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::In15 => t("tools.in_15"),
            Self::In30 => t("tools.in_30"),
            Self::TomorrowNine => t("tools.tomorrow_9"),
            Self::Other => t("tools.other"),
            Self::In60 => t("tools.in_60"),
            Self::LaterToday => t("tools.later_today"),
        }
    }
}

/// A time being picked: a chip, or a typed `dd/mm/yyyy` and `HH:MM` (local time).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeInput {
    pub quick: Quick,
    pub date: String,
    pub time: String,
}

impl Default for TimeInput {
    fn default() -> Self {
        Self::at(
            Timestamp(Local::now().timestamp_millis() + 30 * 60_000),
            Quick::In30,
        )
    }
}

/// The local date-time of `ms`.
fn local(ms: i64) -> Option<NaiveDateTime> {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.naive_local())
}

/// ms of a local date-time (the earlier one in a DST fold).
pub fn from_local(at: NaiveDateTime) -> Option<Timestamp> {
    Local
        .from_local_datetime(&at)
        .earliest()
        .map(|t| Timestamp(t.timestamp_millis()))
}

/// Parses `dd/mm/yyyy` and `HH:MM`.
pub fn parse(date: &str, time: &str) -> Option<NaiveDateTime> {
    let d = NaiveDate::parse_from_str(date.trim(), "%d/%m/%Y").ok()?;
    let t = NaiveTime::parse_from_str(time.trim(), "%H:%M").ok()?;
    Some(d.and_time(t))
}

impl TimeInput {
    /// A typed time showing `at` (for editing).
    pub fn at(at: Timestamp, quick: Quick) -> Self {
        let naive = local(at.millis()).unwrap_or_default();
        Self {
            quick,
            date: naive.format("%d/%m/%Y").to_string(),
            time: naive.format("%H:%M").to_string(),
        }
    }

    /// The chosen time, relative to `now` for the chips.
    pub fn resolve(&self, now: Timestamp) -> Option<Timestamp> {
        match self.quick {
            Quick::In15 => Some(Timestamp(now.millis() + 15 * 60_000)),
            Quick::In30 => Some(Timestamp(now.millis() + 30 * 60_000)),
            Quick::TomorrowNine => {
                let today = local(now.millis())?.date();
                let nine = (today + Duration::days(1)).and_hms_opt(9, 0, 0)?;
                from_local(nine)
            }
            Quick::In60 => Some(Timestamp(now.millis() + 60 * 60_000)),
            Quick::LaterToday => later_today(local(now.millis())?).and_then(from_local),
            Quick::Other => from_local(parse(&self.date, &self.time)?),
        }
    }

    /// The chips, then the date and time fields for "Other".
    pub fn show(&mut self, ui: &mut Ui, id: &str) {
        let chips = [
            Quick::In15,
            Quick::In30,
            Quick::In60,
            Quick::LaterToday,
            Quick::TomorrowNine,
            Quick::Other,
        ];
        let chips = chips.map(|q| (q, q.label()));
        tabs::show_wrapped(ui, &format!("{id}-quick"), &chips, &mut self.quick);
        if self.quick == Quick::Other {
            ui.horizontal_wrapped(|ui| {
                let height = input_mode::target(ui.ctx(), size::CONTROL);
                ui.allocate_ui(egui::vec2(130.0, height), |ui| {
                    TextField::new(&format!("{id}-date"), &mut self.date)
                        .hint("dd/mm/yyyy")
                        .kind(Kind::Date)
                        .show(ui);
                });
                ui.allocate_ui(egui::vec2(80.0, height), |ui| {
                    TextField::new(&format!("{id}-time"), &mut self.time)
                        .hint("HH:MM")
                        .kind(Kind::Time)
                        .show(ui);
                });
                if parse(&self.date, &self.time).is_none() {
                    let p = theme::palette(ui);
                    let format = RichText::new("dd/mm/yyyy HH:MM");
                    ui.label(
                        format
                            .size(crate::theme::scaled(text::CAPTION))
                            .color(p.error),
                    );
                }
            });
        }
    }
}

/// 18:00 today, or three hours from now once that is less than an hour away.
fn later_today(now: NaiveDateTime) -> Option<NaiveDateTime> {
    let evening = now.date().and_hms_opt(18, 0, 0)?;
    Some(if now + Duration::hours(1) <= evening {
        evening
    } else {
        now + Duration::hours(3)
    })
}

/// Says that times are local when the zone is not Vietnam's (UTC+7), where Zalo's users are.
pub fn zone_note(offset_s: i32) -> Option<String> {
    if offset_s == 7 * 3600 {
        return None;
    }
    let sign = if offset_s < 0 { '-' } else { '+' };
    let minutes = offset_s.unsigned_abs() / 60;
    let zone = format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60);
    Some(tf("tools.zone_note", &[("zone", &zone)]))
}

/// The month `delta` months from `(year, month)`.
pub fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let index = year * 12 + i32::try_from(month).unwrap_or(1) - 1 + delta;
    (
        index.div_euclid(12),
        u32::try_from(index.rem_euclid(12)).unwrap_or(0) + 1,
    )
}

/// The weeks (Monday first) that cover `month`; the first and last may hold days of the
/// neighbouring months.
pub fn month_grid(year: i32, month: u32) -> Vec<[NaiveDate; 7]> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else {
        return Vec::new();
    };
    let start = first - Duration::days(i64::from(first.weekday().num_days_from_monday()));
    let (next_year, next_month) = shift_month(year, month, 1);
    let end = NaiveDate::from_ymd_opt(next_year, next_month, 1).unwrap_or(first);
    let mut weeks = Vec::new();
    let mut day = start;
    while day < end {
        weeks.push(std::array::from_fn(|i| {
            day + Duration::days(i64::try_from(i).unwrap_or(0))
        }));
        day += Duration::days(7);
    }
    weeks
}

/// `HH:MM dd/mm/yyyy` of a timestamp.
pub fn when(ts: Timestamp) -> String {
    local(ts.millis()).map_or_else(String::new, |t| t.format("%H:%M %d/%m/%Y").to_string())
}

/// The local offset from UTC now, in seconds.
pub fn utc_offset_s() -> i32 {
    Local::now().offset().local_minus_utc()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_resolve_relative_to_now() {
        let now = Timestamp(1_800_000_000_000);
        let mut t = TimeInput {
            quick: Quick::In15,
            ..TimeInput::default()
        };
        assert_eq!(t.resolve(now), Some(Timestamp(now.millis() + 900_000)));
        t.quick = Quick::TomorrowNine;
        let at = local(t.resolve(now).unwrap().millis()).unwrap();
        assert_eq!(at.format("%H:%M").to_string(), "09:00");
        assert_eq!(
            at.date(),
            local(now.millis()).unwrap().date() + Duration::days(1)
        );
    }

    #[test]
    fn months_shift_and_lay_out_in_weeks() {
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
        assert_eq!(shift_month(2026, 6, 0), (2026, 6));
        // December 2026 starts on a Tuesday and ends on a Thursday: five weeks, Monday first.
        let weeks = month_grid(2026, 12);
        assert_eq!(weeks.len(), 5);
        assert_eq!(weeks[0][1], NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(weeks[0][0], NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
        assert_eq!(weeks[4][6], NaiveDate::from_ymd_opt(2027, 1, 3).unwrap());
        // A month that fills exactly four weeks (Feb 2027 starts on a Monday).
        assert_eq!(month_grid(2027, 2).len(), 4);
    }

    #[test]
    fn typed_times_roundtrip() {
        let now = Timestamp(1_800_000_000_000);
        let t = TimeInput::at(now, Quick::Other);
        // Minutes only: the seconds are dropped.
        let back = t.resolve(now).unwrap();
        assert!((now.millis() - back.millis()) < 60_000);
        assert!(parse("31/02/2026", "10:00").is_none());
        assert!(parse("28/02/2026", "24:00").is_none());
        assert!(parse(" 01/03/2026", "07:05 ").is_some());
    }
}
