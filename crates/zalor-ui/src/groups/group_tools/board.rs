//! The group board (Zalo's "Bảng tin nhóm"): everything, pins, polls, notes and reminders, and
//! a month calendar of the chat's reminders.

use crate::components::scroll::finger_scroll;
use chrono::{Datelike, Duration, NaiveDate};
use egui::{RichText, Ui, vec2};
use zalor_model::group_tools::Reminder;
use zalor_model::{ConvId, State, Timestamp};

use super::time::{from_local, month_grid, shift_month, utc_offset_s, when};
use super::{Intent, cards};
use crate::components::button::Button;
use crate::components::tabs;
use crate::i18n::{t, tf};
use crate::tokens::{size, space, text};
use crate::{icons, input_mode, theme};

/// Which part of the board shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoardTab {
    #[default]
    All,
    Pinned,
    Polls,
    Notes,
    Calendar,
}

impl BoardTab {
    const ALL: [(Self, &'static str); 5] = [
        (Self::All, "tools.board_all"),
        (Self::Pinned, "tools.board_pinned"),
        (Self::Polls, "tools.board_polls"),
        (Self::Notes, "tools.board_notes"),
        (Self::Calendar, "tools.board_calendar"),
    ];
}

/// The open board.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardView {
    pub tab: BoardTab,
    /// The month the calendar shows (`None`: this one).
    pub month: Option<(i32, u32)>,
    /// The picked day.
    pub day: Option<NaiveDate>,
}

/// The reminders that happen on `day` (local), with their time that day.
pub fn on_day(
    reminders: &[Reminder],
    day: NaiveDate,
    offset_s: i32,
) -> Vec<(&Reminder, Timestamp)> {
    let start = |d: NaiveDate| d.and_hms_opt(0, 0, 0).and_then(from_local);
    let (Some(from), Some(to)) = (start(day), start(day + Duration::days(1))) else {
        return Vec::new();
    };
    let mut out: Vec<(&Reminder, Timestamp)> = reminders
        .iter()
        .filter_map(|r| {
            let at = r.next(from, offset_s)?;
            (at < to).then_some((r, at))
        })
        .collect();
    out.sort_by_key(|(_, at)| *at);
    out
}

fn pinned(ui: &mut Ui, state: &State, conv: &ConvId) {
    let p = theme::palette(ui);
    // Pinned notes are listed from the tools' own board below.
    let messages: Vec<_> = state
        .pins(conv)
        .map_or(&[][..], |b| b.items())
        .iter()
        .filter(|m| zalor_model::topic_pin(&m.msg).is_none_or(|(_, poll)| poll.is_some()))
        .collect();
    let notes = state
        .group_tools()
        .board(conv)
        .map_or(&[][..], |b| b.notes.as_slice());
    if messages.is_empty() && !notes.iter().any(|n| n.pinned) {
        crate::components::note::muted(ui, t("tools.board_no_pins"));
    }
    for m in messages {
        let name = if m.sender_name.is_empty() {
            state.display_name(&m.sender)
        } else {
            &m.sender_name
        };
        ui.label(
            RichText::new(format!("{} {name}", icons::PUSH_PIN))
                .font(theme::semibold(text::SMALL))
                .color(p.primary),
        );
        ui.label(&m.preview);
        ui.add_space(space::S);
    }
    for n in notes.iter().filter(|n| n.pinned) {
        cards::note_row(ui, state, n);
        ui.add_space(space::S);
    }
}

fn calendar(ui: &mut Ui, view: &mut BoardView, state: &State, conv: &ConvId, today: NaiveDate) {
    let p = theme::palette(ui);
    let reminders = state
        .group_tools()
        .board(conv)
        .map_or(&[][..], |b| b.reminders.as_slice());
    let offset = utc_offset_s();
    let (year, month) = view.month.unwrap_or((today.year(), today.month()));
    ui.horizontal(|ui| {
        if Button::text(icons::CARET_LEFT).show(ui).clicked() {
            view.month = Some(shift_month(year, month, -1));
        }
        let shown = format!("{month:02}/{year}");
        ui.label(RichText::new(shown).font(theme::semibold(text::BODY)));
        if Button::text(icons::CARET_RIGHT).show(ui).clicked() {
            view.month = Some(shift_month(year, month, 1));
        }
    });
    // Seven days across: no gaps and narrower cells where there is no room for more.
    let full = 7.0 * size::TOUCH_TARGET + 6.0 * space::XS;
    let gap = if ui.available_width() < full {
        0.0
    } else {
        space::XS
    };
    let width = ((ui.available_width() - 6.0 * gap) / 7.0).min(size::TOUCH_TARGET);
    let height = input_mode::target(ui.ctx(), 28.0);
    egui::Grid::new("board-calendar")
        .spacing(vec2(gap, space::XS))
        .min_col_width(width)
        .show(ui, |ui| {
            ui.spacing_mut().button_padding.x = 0.0;
            for key in super::forms::WEEKDAY_KEYS {
                crate::components::note::muted(ui, t(key));
            }
            ui.end_row();
            for week in month_grid(year, month) {
                for day in week {
                    if day.month() != month {
                        ui.label("");
                        continue;
                    }
                    let busy = !on_day(reminders, day, offset).is_empty();
                    let mark = if busy { " •" } else { "" };
                    let mut label = RichText::new(format!("{}{mark}", day.day()));
                    if busy || day == today {
                        label = label.color(p.primary).font(theme::semibold(text::SMALL));
                    }
                    let cell = egui::Button::selectable(view.day == Some(day), label)
                        .min_size(vec2(width, height));
                    if ui.add(cell).clicked() {
                        view.day = Some(day);
                    }
                }
                ui.end_row();
            }
        });
    let day = view.day.unwrap_or(today);
    ui.add_space(space::M);
    ui.label(
        RichText::new(crate::locale_fmt::date(&day))
            .font(theme::semibold(text::BODY))
            .color(p.text),
    );
    let list = on_day(reminders, day, offset);
    if list.is_empty() {
        crate::components::note::muted(ui, t("tools.no_reminders"));
    }
    for (r, at) in list {
        let emoji = if r.emoji.is_empty() { "⏰" } else { &r.emoji };
        ui.label(tf(
            "tools.board_at",
            &[
                ("what", &format!("{emoji} {}", r.title)),
                ("when", &when(at)),
            ],
        ));
    }
}

/// The board of `conv`. Returns what the user asked for in its cards.
pub fn show(
    ui: &mut Ui,
    view: &mut BoardView,
    state: &State,
    conv: &ConvId,
    now: Timestamp,
) -> Vec<Intent> {
    let mut out = Vec::new();
    let group = state
        .conversation(conv)
        .is_some_and(zalor_model::Conversation::is_group);
    let entries = BoardTab::ALL.map(|(tab, key)| (tab, t(key)));
    tabs::show_wrapped(ui, "board-tabs", &entries, &mut view.tab);
    let scrolled = egui::ScrollArea::vertical()
        .max_height(460.0)
        .id_salt(("board", view.tab as u8))
        .show(ui, |ui| {
            let all = view.tab == BoardTab::All;
            if view.tab == BoardTab::Pinned {
                pinned(ui, state, conv);
            }
            if group && (all || view.tab == BoardTab::Polls) {
                out.extend(cards::polls_section(ui, state, conv, now));
            }
            if all || view.tab == BoardTab::Notes {
                if group {
                    out.extend(cards::notes_section(ui, state, conv));
                }
                out.extend(cards::reminders_section(ui, state, conv, group, now));
            }
            if view.tab == BoardTab::Calendar {
                let today = chrono::Local::now().date_naive();
                calendar(ui, view, state, conv, today);
            }
        });
    finger_scroll(ui, &scrolled);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::group_tools::Repeat;

    #[test]
    fn a_day_lists_what_repeats_onto_it() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let at = |d: NaiveDate| from_local(d.and_hms_opt(9, 0, 0).unwrap()).unwrap();
        let reminders = [Reminder {
            id: "1".into(),
            start: at(day),
            repeat: Repeat::Weekly,
            ..Reminder::default()
        }];
        let offset = utc_offset_s();
        assert_eq!(on_day(&reminders, day, offset).len(), 1);
        let next = day + Duration::days(7);
        assert_eq!(on_day(&reminders, next, offset).len(), 1);
        assert!(on_day(&reminders, day + Duration::days(1), offset).is_empty());
        assert!(on_day(&reminders, day - Duration::days(7), offset).is_empty());
    }
}
