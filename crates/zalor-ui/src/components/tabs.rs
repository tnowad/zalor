//! A strip of equal-width tabs with an underline under the current one.

use egui::text::{LayoutJob, TextWrapping};
use egui::{CornerRadius, Pos2, Rect, Role, Sense, Ui, WidgetInfo, vec2};

use crate::tokens::{radius, size, space, text};
use crate::{input_mode, theme};

/// Shows `tabs` across the width that is left, with a divider under them. Sets `current` and
/// returns true when another tab is chosen. `id` must be unique among the strips on screen.
pub fn show<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    tabs: &[(T, &str)],
    current: &mut T,
) -> bool {
    strip(ui, id, tabs, current, false)
}

/// [`show`] for labels that must all be read: where one does not fit an equal share, the tabs
/// take their labels' widths, on as many lines as that needs.
pub fn show_wrapped<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    tabs: &[(T, &str)],
    current: &mut T,
) -> bool {
    strip(ui, id, tabs, current, true)
}

fn strip<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    tabs: &[(T, &str)],
    current: &mut T,
    wrap: bool,
) -> bool {
    let p = theme::palette(ui);
    let height = input_mode::target(ui.ctx(), size::TABS);
    let room = ui.available_width();
    let rows = arrange(ui, tabs, room, wrap);
    let lines = rows.last().map_or(1, |r| r.0 + 1);
    #[allow(clippy::cast_precision_loss, reason = "a handful of tabs")]
    let size = vec2(room, height * lines as f32);
    let (strip, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut changed = false;
    let mut left = strip.min.x;
    let mut line = 0;
    for (i, ((tab, label), &(row, width))) in tabs.iter().zip(&rows).enumerate() {
        if row != line {
            (line, left) = (row, strip.min.x);
        }
        #[allow(clippy::cast_precision_loss, reason = "a handful of tabs")]
        let top = strip.min.y + height * row as f32;
        let rect = Rect::from_min_size(Pos2::new(left, top), vec2(width, height));
        left += width;
        let response = ui
            .interact(rect, ui.scope_id().with((id, i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let active = current == tab;
        response.widget_info(|| WidgetInfo::selected(Role::Tab, true, active, *label));
        let font = if active {
            theme::semibold(text::BODY)
        } else {
            theme::regular(text::BODY)
        };
        let color = if active { p.primary } else { p.text_secondary };
        // A long label is cut short of its neighbours.
        let mut job = LayoutJob::simple_singleline((*label).to_owned(), font, color);
        job.wrap = TextWrapping::truncate_at_width(width - 2.0 * space::XS);
        let galley = ui.painter().layout_job(job);
        let at = rect.center() - vec2(0.0, 1.0) - galley.size() / 2.0;
        ui.painter().galley(at, galley, color);
        crate::components::focus_ring(ui, &response, rect, radius::SMALL, p.primary);
        if active {
            ui.painter().rect_filled(
                Rect::from_min_max(
                    Pos2::new(rect.min.x + space::M, rect.max.y - 2.0),
                    Pos2::new(rect.max.x - space::M, rect.max.y),
                ),
                CornerRadius::same(1),
                p.primary,
            );
        }
        if response.clicked() && !active {
            *current = *tab;
            changed = true;
        }
    }
    ui.painter().hline(
        strip.x_range(),
        strip.max.y - 0.5,
        egui::Stroke::new(1.0, p.divider),
    );
    changed
}

/// The line and width of each tab: equal widths on one line, unless `wrap` and a label does
/// not fit its share; then each line is filled with whole labels.
fn arrange<T>(ui: &Ui, tabs: &[(T, &str)], room: f32, wrap: bool) -> Vec<(usize, f32)> {
    let natural: Vec<f32> = tabs
        .iter()
        .map(|(_, label)| {
            let galley = ui.painter().layout_no_wrap(
                (*label).to_owned(),
                theme::semibold(text::BODY),
                egui::Color32::PLACEHOLDER,
            );
            galley.size().x + 2.0 * space::M
        })
        .collect();
    #[allow(clippy::cast_precision_loss, reason = "a handful of tabs")]
    let equal = room / tabs.len().max(1) as f32;
    if !wrap || natural.iter().all(|w| *w <= equal) {
        return vec![(0, equal); tabs.len()];
    }
    let mut out = Vec::with_capacity(tabs.len());
    let mut start = 0;
    let mut row = 0;
    while start < natural.len() {
        let mut end = start + 1;
        let mut used = natural[start];
        while end < natural.len() && used + natural[end] <= room {
            used += natural[end];
            end += 1;
        }
        #[allow(clippy::cast_precision_loss, reason = "a handful of tabs")]
        let extra = (room - used) / (end - start) as f32;
        out.extend(natural[start..end].iter().map(|w| (row, w + extra)));
        start = end;
        row += 1;
    }
    out
}
