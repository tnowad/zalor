//! A strip of equal-width tabs with an underline under the current one.

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, CornerRadius, FontId, Pos2, Rect, Role, ScrollArea, Sense, Ui, WidgetInfo, vec2,
};

use crate::components::scroll::finger_scroll;

use crate::tokens::{radius, size, space, text};
use crate::{input_mode, theme};

/// Past this text factor, tabs wrap rather than cut their labels.
const LARGE_TEXT: f32 = 1.3;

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
    let font = theme::semibold(text::BODY);
    let words = ui.fonts_mut(|f| f.row_height(&font));
    let height = input_mode::target(ui.ctx(), size::TABS).max(words + 2.0 * space::S);
    let room = ui.available_width();
    // With enlarged text every label is to be read: a second line rather than a cut word.
    let rows = arrange(ui, tabs, room, wrap || theme::text_scale() > LARGE_TEXT);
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
            (galley.size().x + 2.0 * space::M).max(input_mode::target(ui.ctx(), size::CONTROL))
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

/// Where [`show_scrolling`] notes its strips and their tabs, in tests.
#[cfg(test)]
pub(crate) const STRIPS: &str = "zalor-sideways-strips";

/// Tabs of an icon over its label, in one line that scrolls sideways where they do not fit, for
/// a switcher with more entries than a phone is wide. An entry marked waiting is painted in the
/// badge colour. Returns true when another tab was chosen.
pub fn show_scrolling<T>(
    ui: &mut Ui,
    id: &str,
    tabs: &[(T, &str, &str, bool)],
    current: &mut T,
) -> bool
where
    T: Copy + PartialEq + Send + Sync + 'static,
{
    let p = theme::palette(ui);
    // A mouse wheel has no other way to move a strip that only goes sideways.
    ui.style_mut().always_scroll_the_only_direction = true;
    let shown = ui.scope_id().with((id, "shown"));
    let moved = ui.data(|d| d.get_temp::<T>(shown)) != Some(*current);
    let mut changed = false;
    let scrolled = ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            for (i, &(tab, icon, label, waiting)) in tabs.iter().enumerate() {
                let galley = ui.painter().layout_no_wrap(
                    label.to_owned(),
                    theme::regular(text::CAPTION),
                    egui::Color32::PLACEHOLDER,
                );
                let size = vec2(
                    (galley.size().x + 2.0 * space::M).max(size::TOUCH_TARGET + space::L),
                    size::ICON_LARGE + galley.size().y + 3.0 * space::S,
                );
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let response = ui
                    .interact(rect, ui.scope_id().with((id, i)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                #[cfg(test)]
                ui.data_mut(|d| {
                    d.get_temp_mut_or_default::<std::collections::HashSet<egui::accesskit::NodeId>>(
                        egui::Id::unique(STRIPS),
                    )
                    .insert(response.id.accesskit_id());
                });
                let selected = tab == *current;
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, label));
                if response.clicked() {
                    changed = !selected;
                    *current = tab;
                }
                // Also on a tap: the tab may be only partly in view.
                if (moved && selected) || response.clicked() {
                    response.scroll_to_me(None);
                }
                let corner = CornerRadius::same(radius::SMALL);
                if selected {
                    ui.painter().rect_filled(rect, corner, p.row_selected);
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, corner, p.row_hover);
                }
                let color = match (waiting, selected) {
                    (true, _) => p.badge,
                    (false, true) => p.primary,
                    (false, false) => p.text,
                };
                ui.painter().text(
                    Pos2::new(
                        rect.center().x,
                        rect.min.y + space::S + size::ICON_LARGE / 2.0,
                    ),
                    Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(size::ICON_LARGE),
                    color,
                );
                let at = Pos2::new(
                    rect.center().x - galley.size().x / 2.0,
                    rect.max.y - space::S - galley.size().y,
                );
                ui.painter().galley(at, galley, color);
                crate::components::focus_ring(ui, &response, rect, corner, p.primary);
            }
        });
    });
    // The screen checks let words be cut at the end of a strip that scrolls sideways.
    #[cfg(test)]
    ui.data_mut(|d| {
        let strips: &mut Vec<egui::Rect> = d.get_temp_mut_or_default(egui::Id::unique(STRIPS));
        if !strips.contains(&scrolled.inner_rect) {
            strips.push(scrolled.inner_rect);
        }
    });
    finger_scroll(ui, &scrolled);
    ui.data_mut(|d| d.insert_temp(shown, *current));
    changed
}
