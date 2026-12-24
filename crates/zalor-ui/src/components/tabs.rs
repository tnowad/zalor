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
    let p = theme::palette(ui);
    let height = input_mode::target(ui.ctx(), size::TABS);
    let (strip, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    #[allow(clippy::cast_precision_loss, reason = "a handful of tabs")]
    let width = strip.width() / tabs.len().max(1) as f32;
    let mut changed = false;
    let mut left = strip.min.x;
    for (i, (tab, label)) in tabs.iter().enumerate() {
        let rect = Rect::from_min_size(Pos2::new(left, strip.min.y), vec2(width, height));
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
