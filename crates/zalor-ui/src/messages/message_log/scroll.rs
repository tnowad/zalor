//! Measuring within a budget, handing a finger's drag to the scroll area, the sticky day pill.

use super::guard::row_height;
use super::header::paint_pill;
use super::metrics::MEASURE_BUDGET;
use super::metrics::PILL_MIN_WIDTH;
use super::metrics::PILL_TEXT;
use super::metrics::SEPARATOR_MARGIN;
use super::metrics::pill_height;
use super::rows::HeightKey;
use super::rows::Rows;
use super::rows::row_group;
use crate::log_extras as extras;
use crate::log_extras::DayPill;
use crate::msg_select;
use crate::theme;
use crate::time_fmt;
use crate::time_fmt::Instant;
use chrono::NaiveDate;
use egui::Pos2;
use egui::Ui;
use egui::Vec2;
use std::collections::HashMap;
use zalor_model::Message;
use zalor_model::State;

/// Measures the newest rows until they cover `height` points, ignoring the frame budget.
/// Returns whether any height changed.
pub(super) fn measure_bottom(
    ui: &Ui,
    state: &State,
    messages: &[&Message],
    rows: &mut Rows,
    cache: &mut HashMap<HeightKey, f32>,
    width: f32,
    height: f32,
) -> bool {
    let mut changed = false;
    let mut covered = 0.0;
    for row in (0..messages.len()).rev() {
        if covered >= height {
            break;
        }
        if !rows.measured[row] {
            let group = row_group(messages, row, rows.specs[row]);
            let h = row_height(ui, state, group, rows.specs[row], width);
            changed |= rows.set_measured(row, h, cache);
        }
        covered += rows.heights[row];
    }
    changed
}

fn reveal_id() -> egui::Id {
    egui::Id::unique("zalor-log-reveal")
}

/// The keyboard came to the message at `rect`: the log is to move so that it shows, with some
/// of its neighbour. The log holds its own place every frame, so egui's scroll-to does not do.
pub(super) fn ask_reveal(ui: &Ui, rect: egui::Rect) {
    let clip = ui.clip_rect();
    let around = rect.height().min(72.0);
    let above = rect.min.y - around - clip.min.y;
    let below = rect.max.y + around - clip.max.y;
    let by = if above < 0.0 {
        above
    } else if below > 0.0 {
        below.min(above)
    } else {
        return;
    };
    ui.ctx().data_mut(|d| d.insert_temp(reveal_id(), by));
    ui.ctx().request_repaint();
}

/// How far [`ask_reveal`] wants the log to move, once.
pub(super) fn take_reveal(ctx: &egui::Context) -> Option<f32> {
    ctx.data_mut(|d| d.remove_temp(reveal_id()))
}

/// Gives the drag of a finger that just landed on the log to its scroll area, for the first
/// touch after mouse input or none at all ([`MessageLog::finger_ready`] unset). The hit test uses the last frame's widgets, and egui
/// then had no drag-to-scroll yet (no touch screen seen) or had the text bubbles take drags.
pub(super) fn hand_drag_to_log<R>(ui: &Ui, output: &egui::scroll_area::ScrollAreaOutput<R>) {
    let landed = ui.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Touch {
                phase: egui::TouchPhase::Start,
                pos,
                ..
            } => Some(*pos),
            _ => None,
        })
    });
    if let Some(pos) = landed
        && output.content_size.y > output.inner_rect.height()
        && output.inner_rect.contains(pos)
        && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
    {
        // The id `ScrollArea` gives its drag-to-scroll background.
        ui.ctx().set_dragged_id(output.id.with("area"));
    }
}

/// Whether a finger is down, or the log `scroll_id` still coasts from one.
pub(super) fn finger_scrolls(ctx: &egui::Context, scroll_id: Option<egui::Id>) -> bool {
    msg_select::touch_input(ctx)
        // The frame that lifts the finger has no touch left, and starts the fling.
        && (ctx.input(|i| {
            i.any_touches() || i.events.iter().any(|e| matches!(e, egui::Event::Touch { .. }))
        }) || scroll_id
                .and_then(|id| egui::scroll_area::State::load(ctx, id))
                .is_some_and(|s| s.velocity() != Vec2::ZERO))
}

/// Measures rows that still have an estimated height, newest first, until the frame's budget
/// is spent. Returns whether any height changed.
pub(super) fn measure_some(
    ui: &Ui,
    state: &State,
    messages: &[&Message],
    rows: &mut Rows,
    cache: &mut HashMap<HeightKey, f32>,
    width: f32,
) -> bool {
    let start = Instant::now();
    let mut changed = false;
    while rows.unscanned > 0 {
        let row = rows.unscanned - 1;
        if !rows.measured[row] {
            if start.elapsed() > MEASURE_BUDGET {
                break;
            }
            let group = row_group(messages, row, rows.specs[row]);
            let height = row_height(ui, state, group, rows.specs[row], width);
            changed |= rows.set_measured(row, height, cache);
        }
        rows.unscanned = row;
    }
    changed
}

/// The sticky day pill: the day whose separator has scrolled off the top, drawn over the rows.
pub(super) fn paint_sticky_day(
    ui: &Ui,
    rows: &Rows,
    origin: Pos2,
    width: f32,
    scroll_top: f32,
) -> Option<NaiveDate> {
    if rows.day_starts.is_empty() {
        return None;
    }
    let pills: Vec<DayPill> = rows
        .day_starts
        .iter()
        .map(|(row, date)| DayPill {
            top: rows.geometry.top(*row) + SEPARATOR_MARGIN,
            date: *date,
        })
        .collect();
    let (date, y) = extras::sticky_day(&pills, scroll_top, pill_height())?;
    let p = theme::palette(ui);
    let label = match time_fmt::local_date(time_fmt::now()) {
        Some(today) => time_fmt::day_label(date, today),
        None => date.format("%d/%m/%Y").to_string(),
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label, theme::regular(PILL_TEXT), p.day_pill_text);
    paint_pill(
        ui,
        &galley,
        Pos2::new(origin.x + width / 2.0, origin.y + y + pill_height() / 2.0),
        pill_height(),
        PILL_MIN_WIDTH,
        p.day_pill,
    );
    Some(date)
}
