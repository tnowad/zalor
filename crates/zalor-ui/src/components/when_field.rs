//! The one field for a day, or a day and a time: typed in the usual forms of Vietnamese and
//! English, picked on the calendar, or one of a few quick choices. What was understood is said
//! under it, so nobody has to know a format.

use chrono::{Datelike, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, Weekday};
use egui::{Id, Ui};
use zalor_model::text::fold_vietnamese;

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::components::note;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::keyboard::Kind;
use crate::tokens::size;
use crate::{icons, input_mode, locale_fmt};

/// What the typed words say: a day, and a time when they name one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub date: NaiveDate,
    pub time: Option<NaiveTime>,
}

/// Which way a day without a year, or a weekday, is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toward {
    /// Reminders, due dates: the next such day.
    Future,
    /// Searches, exports: the last such day.
    Past,
}

fn hm(hour: u32, minute: u32) -> Option<NaiveTime> {
    NaiveTime::from_hms_opt(hour, minute, 0)
}

fn weekday(words: &[&str]) -> Option<(Weekday, usize)> {
    use Weekday::{Fri, Mon, Sat, Sun, Thu, Tue, Wed};
    let first = *words.first()?;
    let one = match first {
        "monday" | "mon" | "t2" => Some(Mon),
        "tuesday" | "tue" | "t3" => Some(Tue),
        "wednesday" | "wed" | "t4" => Some(Wed),
        "thursday" | "thu" if words.len() == 1 || !is_vi_day(words[1]) => Some(Thu),
        "friday" | "fri" | "t6" => Some(Fri),
        "saturday" | "sat" | "t7" => Some(Sat),
        "sunday" | "sun" | "cn" => Some(Sun),
        "t5" => Some(Thu),
        _ => None,
    };
    if let Some(day) = one {
        return Some((day, 1));
    }
    let second = *words.get(1)?;
    let day = match (first, second) {
        ("thu", "hai" | "2") => Mon,
        ("thu", "ba" | "3") => Tue,
        ("thu", "tu" | "4") => Wed,
        ("thu", "nam" | "5") => Thu,
        ("thu", "sau" | "6") => Fri,
        ("thu", "bay" | "7") => Sat,
        ("chu", "nhat") => Sun,
        _ => return None,
    };
    Some((day, 2))
}

fn is_vi_day(word: &str) -> bool {
    matches!(
        word,
        "hai" | "ba" | "tu" | "nam" | "sau" | "bay" | "2" | "3" | "4" | "5" | "6" | "7"
    )
}

/// `5/1`, `05/01/2027`, `5-1-2027`, `2027-01-05`.
fn numeric_date(word: &str, today: NaiveDate, toward: Toward) -> Option<NaiveDate> {
    let parts: Vec<&str> = word.split(['/', '-', '.']).collect();
    let n: Vec<u32> = parts
        .iter()
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let year = |y: u32| i32::try_from(y).ok().filter(|y| *y >= 1000);
    match (n.as_slice(), parts.first()?.len()) {
        (&[y, m, d], 4) | (&[d, m, y], _) => NaiveDate::from_ymd_opt(year(y)?, m, d),
        (&[d, m], _) => {
            let this = today.year();
            let years = match toward {
                Toward::Future => [this, this + 1],
                Toward::Past => [this, this - 1],
            };
            years
                .into_iter()
                .filter_map(|y| NaiveDate::from_ymd_opt(y, m, d))
                .find(|day| match toward {
                    Toward::Future => *day >= today,
                    Toward::Past => *day <= today,
                })
        }
        _ => None,
    }
}

/// `14:30`, `14h30`, `14h`, `9am`, `9:30pm`: hour, minute and whether "pm" or "am" was said.
fn clock_word(word: &str) -> Option<(u32, u32, Option<bool>)> {
    let (word, pm) = match (word.strip_suffix("am"), word.strip_suffix("pm")) {
        (Some(w), _) => (w, Some(false)),
        (_, Some(w)) => (w, Some(true)),
        _ => (word, None),
    };
    if let Some((h, m)) = word.split_once([':', 'h', 'g']) {
        let minute = if m.is_empty() { 0 } else { m.parse().ok()? };
        return Some((h.parse().ok()?, minute, pm));
    }
    pm.and_then(|_| Some((word.parse().ok()?, 0, pm)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Morning,
    Noon,
    Afternoon,
    Evening,
    Night,
}

impl Part {
    fn of(word: &str) -> Option<Self> {
        Some(match word {
            "sang" | "morning" => Self::Morning,
            "trua" | "noon" => Self::Noon,
            "chieu" | "afternoon" => Self::Afternoon,
            "toi" | "evening" => Self::Evening,
            "dem" | "night" => Self::Night,
            _ => return None,
        })
    }

    fn usual(self) -> Option<NaiveTime> {
        match self {
            Self::Morning => hm(8, 0),
            Self::Noon => hm(12, 0),
            Self::Afternoon => hm(15, 0),
            Self::Evening => hm(20, 0),
            Self::Night => hm(22, 0),
        }
    }

    /// `hour` as said with this part of the day: "8 gio toi" is 20:00.
    fn hour(self, hour: u32) -> u32 {
        match self {
            Self::Morning => hour % 12,
            Self::Night if hour == 12 => 0,
            Self::Noon if hour >= 10 => hour,
            _ if hour < 12 => hour + 12,
            _ => hour,
        }
    }
}

/// "in 30 minutes", "2 gio nua", "3 days".
fn from_now(words: &[&str], now: NaiveDateTime) -> Option<Parsed> {
    let (["in", rest @ ..] | [rest @ .., "nua" | "sau" | "later"]) = words else {
        return None;
    };
    let [n, unit] = rest else { return None };
    let n: i64 = n.parse().ok().filter(|n| (0..=10_000).contains(n))?;
    let after = |minutes: i64| {
        let at = now.checked_add_signed(chrono::Duration::minutes(minutes))?;
        Some(Parsed {
            date: at.date(),
            time: Some(at.time()),
        })
    };
    let days = |days: u64| {
        Some(Parsed {
            date: now.date().checked_add_days(Days::new(days))?,
            time: None,
        })
    };
    match *unit {
        "phut" | "p" | "minute" | "minutes" | "min" | "mins" => after(n),
        "gio" | "tieng" | "hour" | "hours" | "h" => after(n * 60),
        "ngay" | "day" | "days" => days(n.unsigned_abs()),
        "tuan" | "week" | "weeks" => days(n.unsigned_abs() * 7),
        _ => None,
    }
}

#[expect(clippy::too_many_lines, reason = "one arm for each kind of word")]
/// Reads "mai 9h", "tối nay", "thứ hai tuần sau", "next monday 14:30", "5/1 at 9am", ...
/// `None` when any word is not understood.
pub fn parse(text: &str, now: NaiveDateTime, toward: Toward) -> Option<Parsed> {
    let folded = fold_vietnamese(text).replace(',', " ");
    let words: Vec<&str> = folded.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }
    if let Some(found) = from_now(&words, now) {
        return Some(found);
    }
    let today = now.date();
    let days = |n: u64| today.checked_add_days(Days::new(n));
    let mut date: Option<NaiveDate> = None;
    let mut wanted: Option<Weekday> = None;
    let mut next_week = false;
    let mut next = false;
    let mut part: Option<Part> = None;
    let mut clock: Option<(u32, u32, Option<bool>)> = None;
    let set = |slot: &mut Option<NaiveDate>, day: Option<NaiveDate>| -> Option<()> {
        // Two days in one line: not understood.
        if slot.is_some() {
            return None;
        }
        *slot = Some(day?);
        Some(())
    };
    let mut rest = words.as_slice();
    while let Some((&word, after)) = rest.split_first() {
        let mut used = 1;
        match (word, after.first().copied()) {
            ("hom", Some("nay")) => {
                set(&mut date, Some(today))?;
                used = 2;
            }
            ("hom", Some("qua")) => {
                set(&mut date, today.pred_opt())?;
                used = 2;
            }
            ("ngay", Some("mai")) => {
                set(&mut date, days(1))?;
                used = 2;
            }
            ("ngay", Some("kia" | "mot")) => {
                set(&mut date, days(2))?;
                used = 2;
            }
            ("tuan", Some("sau" | "toi")) | ("next", Some("week")) => {
                next_week = true;
                used = 2;
            }
            ("today" | "nay", _) => set(&mut date, Some(today))?,
            ("yesterday", _) => set(&mut date, today.pred_opt())?,
            ("tomorrow" | "mai", _) => set(&mut date, days(1))?,
            ("tonight", _) => {
                set(&mut date, Some(today))?;
                part = Some(Part::Evening);
            }
            ("next", _) => next = true,
            ("at" | "on" | "luc" | "vao" | "ngay" | "this", _) => {}
            ("midnight", _) => clock = Some((0, 0, None)),
            ("am" | "pm", _) => {
                let (h, m, None) = clock? else { return None };
                clock = Some((h, m, Some(word == "pm")));
            }
            _ => {
                if let Some((day, n)) = weekday(rest) {
                    wanted = Some(day);
                    used = n;
                } else if let Some(p) = Part::of(word) {
                    part = Some(p);
                } else if let Some(found) = clock_word(word) {
                    if clock.is_some() {
                        return None;
                    }
                    clock = Some(found);
                } else if let Some(day) = numeric_date(word, today, toward) {
                    set(&mut date, Some(day))?;
                } else if let Ok(hour) = word.parse::<u32>() {
                    // "9 gio", "9 gio 30", "9 gio ruoi", "9 pm", "at 9".
                    let mut minute = 0;
                    if matches!(after.first(), Some(&("gio" | "h"))) {
                        used = 2;
                        if after.get(1) == Some(&"ruoi") {
                            (minute, used) = (30, 3);
                        } else if let Some(m) = after.get(1).and_then(|m| m.parse().ok()) {
                            (minute, used) = (m, 3);
                        }
                    }
                    if clock.is_some() {
                        return None;
                    }
                    clock = Some((hour, minute, None));
                } else {
                    return None;
                }
            }
        }
        rest = &rest[used..];
    }
    let time = match clock {
        Some((h, m, pm)) => {
            let h = match (pm, part) {
                (Some(pm), _) if (1..=12).contains(&h) => h % 12 + if pm { 12 } else { 0 },
                (Some(_), _) => return None,
                (None, Some(part)) => part.hour(h),
                (None, None) => h,
            };
            Some(hm(h, m)?)
        }
        None => part.and_then(Part::usual),
    };
    if let Some(wanted) = wanted {
        if date.is_some() {
            return None;
        }
        let from_today = |d: Weekday| {
            u64::from((d.num_days_from_monday() + 7 - today.weekday().num_days_from_monday()) % 7)
        };
        let mut ahead = from_today(wanted);
        date = if next_week {
            let monday = from_today(Weekday::Mon);
            let monday = if monday == 0 { 7 } else { monday };
            days(monday + u64::from(wanted.num_days_from_monday()))
        } else if toward == Toward::Past {
            today.checked_sub_days(Days::new((7 - ahead) % 7))
        } else {
            // "Next Monday" said on a Monday is a week away.
            if ahead == 0 && next {
                ahead = 7;
            }
            days(ahead)
        };
    } else if next_week {
        if date.is_some() {
            return None;
        }
        date = days(u64::from(7 - today.weekday().num_days_from_monday()));
    } else if next {
        return None;
    }
    let date = if let Some(date) = date {
        date
    } else {
        // A time alone: today, or tomorrow once it has passed.
        if toward == Toward::Future && time? <= now.time() {
            days(1)?
        } else {
            time.map(|_| today)?
        }
    };
    Some(Parsed { date, time })
}

/// The day and time `text` means; `usual` is the time of a day typed without one.
pub fn read(text: &str, now: NaiveDateTime, usual: NaiveTime) -> Option<NaiveDateTime> {
    parse(text, now, Toward::Future).map(|p| p.date.and_time(p.time.unwrap_or(usual)))
}

/// The day `text` means, looking back: for searches and exports.
pub fn read_day(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let now = today.and_hms_opt(12, 0, 0)?;
    parse(text, now, Toward::Past).map(|p| p.date)
}

/// What a field shows for `at`; [`parse`] reads it back.
pub fn written(at: NaiveDateTime) -> String {
    locale_fmt::date_clock(&at)
}

fn weekday_name(day: NaiveDate) -> &'static str {
    let names = t("todo.weekdays");
    let at = day.weekday().num_days_from_monday() as usize;
    names.split(' ').nth(at).unwrap_or_default()
}

/// What happened to the field this frame.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    pub changed: bool,
    /// Enter was pressed in it.
    pub entered: bool,
}

/// The field. The text is the value: read it with [`read`] or [`read_day`].
#[must_use = "a field does nothing until shown"]
pub struct WhenField<'a> {
    id: &'a str,
    text: &'a mut String,
    name: &'a str,
    /// The time of a day picked or typed without one; `None` for a day alone.
    usual: Option<NaiveTime>,
    quick: bool,
    autofocus: bool,
    quiet: bool,
}

impl<'a> WhenField<'a> {
    /// A day and a time to come.
    pub fn time(id: &'a str, text: &'a mut String) -> Self {
        Self {
            id,
            text,
            name: "",
            usual: hm(9, 0),
            quick: true,
            autofocus: false,
            quiet: false,
        }
    }

    /// A day that has been.
    pub fn past_day(id: &'a str, text: &'a mut String) -> Self {
        Self {
            usual: None,
            quick: false,
            ..Self::time(id, text)
        }
    }

    /// Takes the keyboard when it appears, and Enter is its form's.
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    /// Without the line that says what was understood, for a form that says it itself.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "only the export uses it, which the page has not")
    )]
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// What the field is for, shown in it while empty and said by screen readers.
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = name;
        self
    }

    /// The time of a day picked or typed without one.
    pub fn usual(mut self, time: NaiveTime) -> Self {
        self.usual = Some(time);
        self
    }

    /// Without the quick choices, for a form that has chips of its own.
    pub fn no_quick(mut self) -> Self {
        self.quick = false;
        self
    }

    #[expect(clippy::too_many_lines, reason = "the field and the parts under it")]
    pub fn show(self, ui: &mut Ui) -> Shown {
        let now = Local::now().naive_local();
        let today = now.date();
        let toward = if self.usual.is_some() {
            Toward::Future
        } else {
            Toward::Past
        };
        let open_id = Id::unique(("when-open", self.id));
        // The month on show while the calendar is open.
        let mut month: Option<NaiveDate> = ui.data(|d| d.get_temp(open_id));
        let before = self.text.clone();
        let found = parse(self.text, now, toward);
        let mut entered = false;
        // The button first, from the right: the field takes what is left of the line.
        let height = input_mode::target(ui.ctx(), size::CONTROL);
        let line = egui::vec2(ui.available_width().min(320.0), height);
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(line, right, |ui| {
            if IconButton::new(icons::CALENDAR_BLANK, t("when.calendar"))
                .show(ui)
                .clicked()
            {
                month = month.is_none().then(|| found.map_or(today, |p| p.date));
            }
            let hint = if !self.name.is_empty() {
                self.name
            } else if self.usual.is_some() {
                t("when.hint")
            } else {
                t("when.hint_day")
            };
            let mut field = TextField::new(self.id, self.text)
                .hint(hint)
                .name(hint)
                .kind(Kind::Text);
            if self.autofocus {
                field = field.autofocus().submits();
            }
            let field = field.show(ui);
            entered = crate::components::text_field::entered(ui, &field);
        });
        if self.quick {
            ui.horizontal_wrapped(|ui| {
                let evening = today.and_hms_opt(20, 0, 0).filter(|at| *at > now);
                let tomorrow = today.succ_opt().and_then(|d| d.and_hms_opt(8, 0, 0));
                let monday = today
                    .checked_add_days(Days::new(u64::from(
                        7 - today.weekday().num_days_from_monday(),
                    )))
                    .and_then(|d| d.and_hms_opt(9, 0, 0));
                for (key, at) in [
                    ("when.tonight", evening),
                    ("when.tomorrow_morning", tomorrow),
                    ("when.next_monday", monday),
                ] {
                    if let Some(at) = at
                        && Button::secondary(t(key)).show(ui).clicked()
                    {
                        *self.text = written(at);
                        month = None;
                    }
                }
            });
        }
        if let Some(mut shown) = month {
            // With large text a month is taller than a small phone: it scrolls in half of it.
            let tallest = ui.ctx().content_rect().height() / 2.0;
            let scrolled = egui::ScrollArea::vertical()
                .id_salt("when-calendar")
                .max_height(tallest)
                .show(ui, |ui| {
                    crate::todo_ui::calendar::show(ui, &mut shown, |_| None)
                });
            crate::components::scroll::finger_scroll(ui, &scrolled);
            let picked = scrolled.inner;
            month = Some(shown);
            if picked {
                let time = found.and_then(|p| p.time).or(self.usual);
                *self.text = match time {
                    Some(time) => written(shown.and_time(time)),
                    None => locale_fmt::date(&shown),
                };
                month = None;
            }
        }
        ui.data_mut(|d| {
            if let Some(month) = month {
                d.insert_temp(open_id, month);
            } else {
                d.remove::<NaiveDate>(open_id);
            }
        });
        if !self.text.trim().is_empty() {
            match parse(self.text, now, toward) {
                Some(p) if !self.quiet => {
                    let mut said =
                        format!("{} {}", weekday_name(p.date), locale_fmt::date(&p.date));
                    if let Some(time) = p.time.or(self.usual) {
                        said = format!("{said} {}", locale_fmt::clock(&time));
                    }
                    let _ = note::muted(ui, tf("when.understood", &[("when", &said)]));
                }
                Some(_) => {}
                None => {
                    let _ = note::error(ui, t("when.bad"));
                }
            }
        }
        Shown {
            changed: *self.text != before,
            entered,
        }
    }
}

#[cfg(test)]
#[path = "when_field_tests.rs"]
mod tests;
