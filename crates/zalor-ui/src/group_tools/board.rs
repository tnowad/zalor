//! The group board (Zalo's "Bảng tin nhóm"): everything, pins, polls, notes and reminders, and
//! a month calendar of the chat's reminders.

use chrono::{Datelike, Duration, NaiveDate};
use egui::{RichText, Ui, vec2};
use zalor_model::group_tools::Reminder;
use zalor_model::{ConvId, State, Timestamp};

use super::time::{from_local, month_grid, shift_month, utc_offset_s, when};
use super::{Intent, cards};
use crate::i18n::{t, tf};
use crate::{icons, theme};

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
    let messages = state.pins(conv).map_or(&[][..], |b| b.items());
    let notes = state
        .group_tools()
        .board(conv)
        .map_or(&[][..], |b| b.notes.as_slice());
    if messages.is_empty() && !notes.iter().any(|n| n.pinned) {
        ui.weak(t("tools.board_no_pins"));
    }
    for m in messages {
        let name = if m.sender_name.is_empty() {
            state.display_name(&m.sender)
        } else {
            &m.sender_name
        };
        ui.label(
            RichText::new(format!("{} {name}", icons::PUSH_PIN))
                .font(theme::semibold(13.0))
                .color(p.primary),
        );
        ui.label(&m.preview);
        ui.add_space(6.0);
    }
    for n in notes.iter().filter(|n| n.pinned) {
        cards::note_row(ui, state, n);
        ui.add_space(6.0);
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
        if ui.button(icons::CARET_LEFT).clicked() {
            view.month = Some(shift_month(year, month, -1));
        }
        ui.label(RichText::new(format!("{month:02}/{year}")).font(theme::semibold(14.0)));
        if ui.button(icons::CARET_RIGHT).clicked() {
            view.month = Some(shift_month(year, month, 1));
        }
    });
    egui::Grid::new("board-calendar")
        .spacing(vec2(4.0, 4.0))
        .show(ui, |ui| {
            for key in super::forms::WEEKDAY_KEYS {
                ui.weak(t(key));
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
                    let mut text = RichText::new(format!("{}{mark}", day.day()));
                    if busy || day == today {
                        text = text.color(p.primary).font(theme::semibold(13.0));
                    }
                    if ui
                        .add_sized(
                            vec2(44.0, 28.0),
                            egui::Button::selectable(view.day == Some(day), text),
                        )
                        .clicked()
                    {
                        view.day = Some(day);
                    }
                }
                ui.end_row();
            }
        });
    let day = view.day.unwrap_or(today);
    ui.add_space(8.0);
    ui.label(
        RichText::new(day.format("%d/%m/%Y").to_string())
            .font(theme::semibold(14.0))
            .color(p.text),
    );
    let list = on_day(reminders, day, offset);
    if list.is_empty() {
        ui.weak(t("tools.no_reminders"));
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
    ui.horizontal_wrapped(|ui| {
        for (tab, key) in BoardTab::ALL {
            ui.selectable_value(&mut view.tab, tab, t(key));
        }
    });
    ui.separator();
    egui::ScrollArea::vertical()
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
