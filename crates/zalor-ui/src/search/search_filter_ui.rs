//! The filter row of the searches: "Filter:" then a sender chip (or a file-type chip) and a
//! sent-date chip, as in Zalo PC's `search-message-filter` bar (compact-app-pc @9146500, used
//! by the in-chat search @11785000 and the global search @13728000; `enable_ux_enhance` is on
//! by default, @4555669). The sender and type are dropdowns, the date a range with a clear
//! button on the active chip.
//!
//! The date range is two `DD/MM/YYYY` fields (the original shows dates in that format, @9149000)
//! where the original opens a calendar; egui has no calendar. A range typed backwards is
//! swapped (`_changeDateFilter`, @13592000), and a date with one end open runs to now or from
//! the oldest message (`onFilterDate`, @13727267).

use crate::components::button::Button;
use crate::components::when_field::WhenField;
use crate::tokens::space;
use chrono::{Local, NaiveDate, NaiveTime, TimeZone};
use egui::PopupCloseBehavior;
use egui::containers::menu::{MenuButton, MenuConfig};
use egui::{Color32, RichText, Ui};
use zalor_model::search_filter::{FileType, Filter};
use zalor_model::search_syntax::Kind;
use zalor_model::{Timestamp, UserId};

use crate::components::dropdown::Dropdown;
use crate::components::icon_button::IconButton;
use crate::components::{menu_body, touch_rows};
use crate::i18n::t;
use crate::{input_mode, theme};

/// The date format of the fields and of the chip.
const DATE_FORMAT: &str = "%d/%m/%Y";

/// What the row shows beside the filter it edits.
#[derive(Default)]
pub struct FilterRow {
    /// The two date fields while the popup is open.
    from_text: String,
    to_text: String,
    /// The last "Apply" had a date that did not parse.
    bad_date: bool,
    /// Offers "Go to date" after the chips (the search inside a chat).
    pub date_jump: bool,
    /// It was pressed.
    pub date_jump_asked: bool,
    /// Offers the kind chip and an "Unread" switch, set to this (the global search).
    pub unread: Option<bool>,
}

/// Which chips a search has.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Chips {
    /// Sender and date: messages.
    Sender,
    /// File type and date: the "Files" tab.
    FileType,
    /// Date only (a chat with yourself has no sender to pick, @9148000).
    None,
}

impl FilterRow {
    /// Draws the row for `filter`. `senders` are the people the sender chip offers (the first
    /// is pinned, as the original pins the account's own entry). Returns whether `filter` changed.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        filter: &mut Filter,
        chips: Chips,
        senders: &[(UserId, String)],
    ) -> bool {
        let before = filter.clone();
        let p = theme::palette(ui);
        ui.horizontal_wrapped(|ui| {
            touch_rows(ui);
            ui.add_space(space::L);
            ui.label(RichText::new(t("search.filter")).color(p.text_secondary));
            match chips {
                Chips::Sender => {
                    sender_chip(ui, filter, senders);
                    mention_chip(ui, filter, senders);
                }
                Chips::FileType => type_chip(ui, filter),
                Chips::None => {}
            }
            self.date_chip(ui, filter);
            if let Some(unread) = &mut self.unread {
                if chips == Chips::Sender {
                    kind_chip(ui, filter);
                }
                let mut label = t("find.unread").to_owned();
                if *unread {
                    label = format!("{label}  {}", crate::icons::X);
                }
                if Button::secondary(&label).show(ui).clicked() {
                    *unread = !*unread;
                }
            }
            if self.date_jump {
                let label = format!("{}  {}", crate::icons::CALENDAR_BLANK, t("chat.date_go"));
                self.date_jump_asked |= Button::secondary(&label).show(ui).clicked();
            }
        });
        *filter != before
    }

    fn date_chip(&mut self, ui: &mut Ui, filter: &mut Filter) {
        let active = filter.from.is_some() || filter.to.is_some();
        let label = if active {
            chip_text(filter.from, filter.to)
        } else {
            t("search.send_date").to_owned()
        };
        let mut clear = false;
        let label = format!("{label}  {}", crate::icons::CARET_DOWN);
        // A row of its own does not wrap: move down when the chip would stick out.
        let font = egui::TextStyle::Button.resolve(ui.style());
        let text = ui
            .painter()
            .layout_no_wrap(label.clone(), font, Color32::PLACEHOLDER);
        let cross = if active {
            input_mode::target(ui.ctx(), 24.0) + ui.spacing().item_spacing.x
        } else {
            0.0
        };
        if ui.available_size_before_wrap().x
            < text.size().x + 2.0 * ui.spacing().button_padding.x + cross
        {
            ui.end_row();
            // Not against the panel's edge.
            ui.add_space(space::L);
        }
        ui.horizontal(|ui| {
            touch_rows(ui);
            // The calendar and the fields are clicked inside it: only a click outside closes.
            let stays = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
            let (response, _) = MenuButton::new(label).config(stays).ui(ui, |ui| {
                ui.set_min_width(220.0);
                menu_body(ui, |ui| {
                    ui.label(t("search.from_date"));
                    WhenField::past_day("search-from", &mut self.from_text)
                        .name(t("search.from_date"))
                        .show(ui);
                    ui.label(t("search.to_date"));
                    WhenField::past_day("search-to", &mut self.to_text)
                        .name(t("search.to_date"))
                        .show(ui);
                    ui.horizontal_wrapped(|ui| {
                        for (key, first, last) in PRESETS {
                            if Button::secondary(t(key)).show(ui).clicked() {
                                (filter.from, filter.to) =
                                    preset_range(Local::now().date_naive(), first, last);
                                self.bad_date = false;
                                ui.close();
                            }
                        }
                    });
                    if self.bad_date {
                        crate::components::note::error(ui, t("search.bad_date"));
                    }
                    ui.horizontal(|ui| {
                        if Button::primary(t("search.apply")).show(ui).clicked() {
                            match parse_range(&self.from_text, &self.to_text) {
                                Some((from, to)) => {
                                    filter.from = from;
                                    filter.to = to;
                                    self.bad_date = false;
                                    ui.close();
                                }
                                None => self.bad_date = true,
                            }
                        }
                        if Button::secondary(t("search.clear")).show(ui).clicked() {
                            clear = true;
                            ui.close();
                        }
                    });
                });
            });
            if response.clicked() && !active {
                // Start from empty fields when no date is set.
                self.bad_date = false;
            }
            if active
                && IconButton::new(crate::icons::X, t("search.clear"))
                    .size(24.0)
                    .show(ui)
                    .clicked()
            {
                clear = true;
            }
        });
        if clear {
            filter.from = None;
            filter.to = None;
            self.from_text.clear();
            self.to_text.clear();
            self.bad_date = false;
        }
    }
}

/// A dropdown chip `width` wide: on the next line when this one has no room for it.
fn chip<T: Clone + PartialEq>(
    ui: &mut Ui,
    name: &'static str,
    width: f32,
    options: &[(T, &str)],
    current: &mut T,
) {
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    Dropdown::new(name, t(name))
        .width(width)
        .show(ui, options, current);
}

/// "Anyone" (the chip's own label) and each of `people`.
fn people_options<'a>(
    none: &'a str,
    people: &'a [(UserId, String)],
) -> Vec<(Option<UserId>, &'a str)> {
    std::iter::once((None, none))
        .chain(
            people
                .iter()
                .map(|(id, name)| (Some(id.clone()), name.as_str())),
        )
        .collect()
}

fn sender_chip(ui: &mut Ui, filter: &mut Filter, senders: &[(UserId, String)]) {
    let options = people_options(t("search.sender"), senders);
    chip(ui, "search.sender", 150.0, &options, &mut filter.sender);
}

/// "Mention…": the same people as the sender chip, the account's own entry first.
fn mention_chip(ui: &mut Ui, filter: &mut Filter, people: &[(UserId, String)]) {
    let options = people_options(t("search.mention"), people);
    chip(ui, "search.mention", 120.0, &options, &mut filter.mention);
}

fn kind_chip(ui: &mut Ui, filter: &mut Filter) {
    let options: Vec<(Option<Kind>, &str)> = std::iter::once((None, t("find.kind")))
        .chain(
            Kind::ALL
                .into_iter()
                .map(|k| (Some(k), crate::typed::kind_text(k))),
        )
        .collect();
    chip(ui, "find.kind", 130.0, &options, &mut filter.kind);
}

fn type_chip(ui: &mut Ui, filter: &mut Filter) {
    let options: Vec<(Option<FileType>, &str)> = std::iter::once((None, t("search.file_type")))
        .chain(FileType::ALL.into_iter().map(|ty| (Some(ty), ty.label())))
        .collect();
    chip(
        ui,
        "search.file_type",
        120.0,
        &options,
        &mut filter.file_type,
    );
}

/// The chip's text for a range: "On 05/12/2026", or "From 01/12/2026 to 05/12/2026", or
/// "From …" / "To …" for one open end (`STR_ON_DAY`, `STR_FROM`, `STR_TO_3`, `STR_TO_2`).
pub fn chip_text(from: Option<Timestamp>, to: Option<Timestamp>) -> String {
    let day = |ts: Timestamp| {
        crate::time_fmt::local_date(ts)
            .map(|d| d.format(DATE_FORMAT).to_string())
            .unwrap_or_default()
    };
    match (from, to) {
        (Some(f), Some(t_))
            if crate::time_fmt::local_date(f) == crate::time_fmt::local_date(t_) =>
        {
            format!("{} {}", t("search.on_day"), day(f))
        }
        (Some(f), Some(t_)) => format!(
            "{} {} {} {}",
            t("search.from"),
            day(f),
            t("search.to_lower"),
            day(t_)
        ),
        (Some(f), None) => format!("{} {}", t("search.from"), day(f)),
        (None, Some(t_)) => format!("{} {}", t("search.to"), day(t_)),
        (None, None) => String::new(),
    }
}

/// A day typed or picked in a date field, looking back.
pub fn parse_date(text: &str) -> Option<NaiveDate> {
    crate::components::when_field::read_day(text, Local::now().date_naive())
}

/// The range the two fields give: the start of the first day to the end of the last, swapped
/// when backwards; one empty field leaves that end open. `None` when a filled field is not a
/// date, or both are empty.
pub fn parse_range(from: &str, to: &str) -> Option<(Option<Timestamp>, Option<Timestamp>)> {
    let parse = |s: &str| {
        if s.trim().is_empty() {
            Some(None)
        } else {
            parse_date(s).map(Some)
        }
    };
    let (mut a, mut b) = (parse(from)?, parse(to)?);
    if a.is_none() && b.is_none() {
        return None;
    }
    if let (Some(x), Some(y)) = (a, b)
        && x > y
    {
        (a, b) = (Some(y), Some(x));
    }
    Some((a.and_then(day_start), b.and_then(day_end)))
}

/// The ready ranges: label, then how many days back the first and the last day are.
const PRESETS: [(&str, u64, u64); 3] = [
    ("search.yesterday", 1, 1),
    ("search.last_7_days", 6, 0),
    ("search.last_30_days", 29, 0),
];

fn preset_range(today: NaiveDate, first: u64, last: u64) -> (Option<Timestamp>, Option<Timestamp>) {
    let back = |n| today.checked_sub_days(chrono::Days::new(n));
    (
        back(first).and_then(day_start),
        back(last).and_then(day_end),
    )
}

pub(crate) fn day_start(d: NaiveDate) -> Option<Timestamp> {
    at(d, NaiveTime::MIN)
}

fn day_end(d: NaiveDate) -> Option<Timestamp> {
    at(d, NaiveTime::from_hms_milli_opt(23, 59, 59, 999)?)
}

fn at(d: NaiveDate, time: NaiveTime) -> Option<Timestamp> {
    Local
        .from_local_datetime(&d.and_time(time))
        .earliest()
        .map(|dt| Timestamp(dt.timestamp_millis()))
}

/// "Sender" entries for a conversation: the people who sent the given messages, the account's
/// own entry first ("You"), then the rest in order of first appearance.
pub fn senders_of<'a>(
    messages: impl Iterator<Item = &'a UserId>,
    me: Option<&UserId>,
    name_of: impl Fn(&UserId) -> String,
) -> Vec<(UserId, String)> {
    let mut seen: Vec<UserId> = Vec::new();
    for id in messages {
        if !seen.contains(id) {
            seen.push(id.clone());
        }
    }
    let mut out: Vec<(UserId, String)> = Vec::new();
    if let Some(me) = me
        && seen.contains(me)
    {
        out.push((me.clone(), t("search.you").to_owned()));
    }
    out.extend(seen.into_iter().filter(|id| Some(id) != me).map(|id| {
        let name = name_of(&id);
        (id, name)
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_cover_whole_days_up_to_the_last_one() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let yesterday = NaiveDate::from_ymd_opt(2026, 2, 28).unwrap();
        assert_eq!(
            preset_range(today, 1, 1),
            (day_start(yesterday), day_end(yesterday))
        );
        let week = NaiveDate::from_ymd_opt(2026, 2, 23).unwrap();
        assert_eq!(preset_range(today, 6, 0), (day_start(week), day_end(today)));
    }

    #[test]
    fn dates_parse_as_dd_mm_yyyy() {
        assert_eq!(
            parse_date(" 05/12/2026 "),
            NaiveDate::from_ymd_opt(2026, 12, 5)
        );
        assert_eq!(parse_date("2026-12-05"), parse_date("05/12/2026"));
        assert_eq!(parse_date("31/02/2026"), None);
    }

    #[test]
    fn a_range_covers_whole_days_swaps_when_backwards_and_may_be_open() {
        let (from, to) = parse_range("05/12/2026", "01/12/2026").unwrap();
        let (from, to) = (from.unwrap(), to.unwrap());
        assert_eq!(
            crate::time_fmt::local_date(from),
            NaiveDate::from_ymd_opt(2026, 12, 1)
        );
        assert_eq!(
            crate::time_fmt::local_date(to),
            NaiveDate::from_ymd_opt(2026, 12, 5)
        );
        // The last day is included to its last millisecond.
        assert!(to.millis() - from.millis() >= 4 * 86_400_000 + 86_399_000);
        let (open_from, open_to) = parse_range("", "01/12/2026").unwrap();
        assert!(open_from.is_none() && open_to.is_some());
        assert_eq!(parse_range("", ""), None);
        assert_eq!(parse_range("x", "01/12/2026"), None);
    }

    #[test]
    fn the_chip_names_the_range() {
        let (from, to) = parse_range("01/12/2026", "05/12/2026").unwrap();
        let text = chip_text(from, to);
        assert!(
            text.contains("01/12/2026") && text.contains("05/12/2026"),
            "{text}"
        );
        let (day, day_to) = parse_range("03/12/2026", "03/12/2026").unwrap();
        assert!(chip_text(day, day_to).contains("03/12/2026"));
        assert_eq!(chip_text(None, None), "");
    }

    #[test]
    fn senders_put_the_account_first_and_list_each_once() {
        let me = UserId::new("me");
        let ids = [
            UserId::new("b"),
            UserId::new("me"),
            UserId::new("b"),
            UserId::new("c"),
        ];
        let list = senders_of(ids.iter(), Some(&me), |id| format!("name-{}", id.as_str()));
        let order: Vec<&str> = list.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(order, ["me", "b", "c"]);
        assert_eq!(list[1].1, "name-b");
        // Without messages of its own the account is not offered.
        let list = senders_of([UserId::new("b")].iter(), Some(&me), |_| "B".into());
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn the_menus_of_the_search_filters_fit() {
        let senders = [
            (UserId::new("me"), "Me".to_owned()),
            (UserId::new("2"), "An".to_owned()),
        ];
        for (chips, words) in [(Chips::Sender, "Mention"), (Chips::FileType, "PowerPoint")] {
            let menus = crate::menu_check::menus_fit("search filters", 1, || {
                let (mut row, mut filter) = (FilterRow::default(), Filter::default());
                let senders = senders.clone();
                move |ui: &mut Ui| {
                    row.show(ui, &mut filter, chips, &senders);
                }
            });
            crate::menu_check::assert_opens(&menus, words);
            crate::menu_check::assert_opens(&menus, "Yesterday");
        }
    }
}
