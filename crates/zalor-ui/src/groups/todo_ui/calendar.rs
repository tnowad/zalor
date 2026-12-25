//! The board's month view and due-date filter. Both work on the tasks already read.

use chrono::{Datelike, Days, Months, NaiveDate};
use egui::{Align2, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2};

use crate::components::focus_ring;
use crate::components::icon_button::IconButton;
use crate::i18n::{t, tf};
use crate::tokens::{radius, size, space, text};
use crate::{icons, input_mode, theme, time_fmt};

/// Which due dates the list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DueFilter {
    #[default]
    Any,
    Today,
    Week,
    NoDate,
}

impl DueFilter {
    pub(super) const ALL: [Self; 4] = [Self::Any, Self::Today, Self::Week, Self::NoDate];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Any => t("todo.filter.any"),
            Self::Today => t("todo.filter.today"),
            Self::Week => t("todo.filter.week"),
            Self::NoDate => t("todo.filter.no_date"),
        }
    }

    /// Whether a task due at `due` (Unix milliseconds) passes on `today`.
    pub(super) fn admits(self, due: Option<i64>, today: NaiveDate) -> bool {
        let date = due.and_then(day_of);
        match self {
            Self::Any => true,
            Self::Today => date == Some(today),
            Self::Week => date.is_some_and(|d| d >= today && d < today + Days::new(7)),
            Self::NoDate => date.is_none(),
        }
    }
}

/// The local day of a due time; `None` for none.
pub(super) fn day_of(due: i64) -> Option<NaiveDate> {
    (due > 0)
        .then(|| time_fmt::local_naive(zalor_model::Timestamp(due)))
        .flatten()
        .map(|d| d.date())
}

/// Today on this computer.
pub(super) fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// The weeks of the month of `month`, Monday first; `None` outside the month.
fn weeks(month: NaiveDate) -> Vec<[Option<NaiveDate>; 7]> {
    let first = month.with_day(1).unwrap_or(month);
    let mut weeks = Vec::new();
    let mut week = [None; 7];
    let mut day = first;
    while day.month() == first.month() {
        let column = day.weekday().num_days_from_monday() as usize;
        week[column] = Some(day);
        if column == 6 {
            weeks.push(std::mem::take(&mut week));
        }
        let Some(next) = day.succ_opt() else { break };
        day = next;
    }
    if week.iter().any(Option::is_some) {
        weeks.push(week);
    }
    weeks
}

/// The month of `selected` with the number of tasks on each day, `None` where days are only
/// picked. Changes `selected` when a day is picked or the month is turned; true when a day was
/// picked. The one month grid of the app: [`crate::components::when_field`] shows it too.
#[expect(clippy::too_many_lines, reason = "the grid and its cells")]
pub(crate) fn show(
    ui: &mut Ui,
    selected: &mut NaiveDate,
    count: impl Fn(NaiveDate) -> Option<usize>,
) -> bool {
    let mut picked = false;
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        if IconButton::new(icons::CARET_LEFT, t("todo.month.previous"))
            .show(ui)
            .clicked()
        {
            *selected = selected
                .checked_sub_months(Months::new(1))
                .unwrap_or(*selected);
        }
        // The month's name takes what the two arrows leave: large text wraps it rather than
        // pushing the second one out of a narrow window.
        let arrow = input_mode::target(ui.ctx(), size::CONTROL);
        let room = (ui.available_width() - arrow - ui.spacing().item_spacing.x).max(0.0);
        ui.scope(|ui| {
            ui.set_max_width(room);
            let name = egui::RichText::new(crate::group_admin::storage::month_label(*selected))
                .font(theme::semibold(text::BODY))
                .color(p.text);
            ui.add(egui::Label::new(name).wrap());
        });
        if IconButton::new(icons::CARET_RIGHT, t("todo.month.next"))
            .show(ui)
            .clicked()
        {
            *selected = selected
                .checked_add_months(Months::new(1))
                .unwrap_or(*selected);
        }
    });
    // Seven columns a finger wide are a few points more than the narrowest window leaves
    // between its margins: the grid then reaches into them.
    let available = ui.available_width();
    // Never wider than a seventh of the window: a phone with large text has not seven fingers.
    let finger = input_mode::target(ui.ctx(), 0.0).min(ui.ctx().content_rect().width() / 7.0);
    let width = (available / 7.0).max(finger).floor();
    let left = ((available - 7.0 * width) / 2.0).min(0.0);
    let height = input_mode::target(ui.ctx(), size::TABS).max(44.0);
    let day_font = crate::theme::regular(text::SMALL);
    let lunar_font = crate::theme::regular(text::BADGE);
    let count_font = theme::semibold(text::BADGE);
    let measure = |ui: &Ui, words: &str, font: &egui::FontId| {
        let color = egui::Color32::PLACEHOLDER;
        ui.painter()
            .layout_no_wrap(words.to_owned(), font.clone(), color)
            .size()
    };
    let day_size = measure(ui, "30", &day_font);
    let count_size = measure(ui, "9", &count_font);
    let lunar_height = measure(ui, "1/1", &lunar_font).y;
    // With large text the count no longer fits beside the day: it gets a line above it.
    let stacked = day_size.x / 2.0 + count_size.x + space::XS > width / 2.0;
    let cell_height = if stacked {
        (count_size.y + day_size.y + lunar_height + space::XS).max(height)
    } else {
        height
    };
    // One row of the parent's width; the cells are placed over it, so that reaching into
    // the margins widens nothing below.
    let row = |ui: &mut Ui, height: f32| {
        let (rect, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
        move |column: usize| {
            #[expect(clippy::cast_precision_loss, reason = "a column of seven")]
            let x = rect.min.x + left + width * column as f32;
            Rect::from_min_size(pos2(x, rect.min.y), vec2(width, height))
        }
    };
    let cell = row(ui, 18.0);
    for (column, name) in t("todo.weekdays").split(' ').take(7).enumerate() {
        ui.painter().text(
            cell(column).center(),
            Align2::CENTER_CENTER,
            name,
            crate::theme::regular(text::CAPTION),
            p.text_secondary,
        );
    }
    let now = today();
    for week in weeks(*selected) {
        let cell = row(ui, cell_height);
        for (column, day) in week.into_iter().enumerate() {
            let Some(day) = day else { continue };
            let rect = cell(column);
            let id = ui.scope_id().with(("todo-day", day));
            let response = ui
                .interact(rect, id, Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let n = count(day);
            let on = day == *selected;
            let date = crate::locale_fmt::date(&day);
            let mut name = match n {
                Some(n) => tf("todo.day", &[("date", &date), ("n", &n.to_string())]),
                None => date,
            };
            let lunar = super::agenda::lunar_words(day);
            if let Some((words, holiday)) = &lunar {
                name = format!("{name}, {words}");
                if let Some(holiday) = holiday {
                    name = format!("{name}, {holiday}");
                }
            }
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &name));
            if on {
                ui.painter()
                    .rect_filled(rect.shrink(1.0), radius::SMALL, p.row_selected);
            }
            let color = if day == now { p.primary } else { p.text };
            let number = if stacked {
                pos2(
                    rect.center().x,
                    rect.top() + count_size.y + day_size.y / 2.0,
                )
            } else {
                rect.center() - vec2(0.0, space::M)
            };
            ui.painter().text(
                number,
                Align2::CENTER_CENTER,
                day.day(),
                day_font.clone(),
                color,
            );
            // Under it the lunar day; the month too where a new one starts.
            if let Some((short, holiday)) = super::agenda::lunar_short(day) {
                let color = if holiday { p.primary } else { p.text_secondary };
                ui.painter().text(
                    if stacked {
                        number + vec2(0.0, f32::midpoint(day_size.y, lunar_height))
                    } else {
                        rect.center() + vec2(0.0, space::XS)
                    },
                    Align2::CENTER_CENTER,
                    short,
                    lunar_font.clone(),
                    color,
                );
            }
            if let Some(n) = n.filter(|n| *n > 0) {
                ui.painter().text(
                    rect.right_top() + vec2(-space::XS, if stacked { 0.0 } else { space::XS }),
                    Align2::RIGHT_TOP,
                    n,
                    count_font.clone(),
                    p.primary,
                );
            }
            focus_ring(ui, &response, rect, radius::SMALL, p.primary);
            if response.clicked() {
                *selected = day;
                picked = true;
            }
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn a_month_is_laid_out_from_monday() {
        // December 2026 starts on a Tuesday and has 31 days.
        let weeks = weeks(date(2026, 12, 24));
        assert_eq!(weeks.len(), 5);
        assert_eq!(weeks[0][0], None);
        assert_eq!(weeks[0][1], Some(date(2026, 12, 1)));
        assert_eq!(weeks[4][3], Some(date(2026, 12, 31)));
    }

    #[test]
    fn the_due_filter_goes_by_local_day() {
        let today = today();
        let noon = |d: NaiveDate| {
            d.and_hms_opt(12, 0, 0)
                .unwrap()
                .and_local_timezone(chrono::Local)
                .unwrap()
                .timestamp_millis()
        };
        let in_three = Some(noon(today + Days::new(3)));
        assert!(DueFilter::Week.admits(in_three, today));
        assert!(!DueFilter::Today.admits(in_three, today));
        assert!(DueFilter::Today.admits(Some(noon(today)), today));
        assert!(DueFilter::NoDate.admits(None, today));
        assert!(!DueFilter::Week.admits(None, today));
    }
}
