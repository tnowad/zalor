//! Small shared widgets.

use egui::{Align2, FontId, Response, Sense, Ui, Vec2};

use crate::theme;

/// A square, frameless icon button: `row_hover` fill on hover, `row_selected` fill and the accent
/// colour when `active`. Disabled buttons are dimmed and show `hint` as their disabled hover text.
pub fn icon_button(
    ui: &mut Ui,
    icon: &str,
    size: f32,
    hint: &str,
    enabled: bool,
    active: bool,
) -> Response {
    icon_button_colored(ui, icon, size, hint, enabled, active, None)
}

/// [`icon_button`] with the icon in `color` (when enabled and not active).
pub fn icon_button_colored(
    ui: &mut Ui,
    icon: &str,
    size: f32,
    hint: &str,
    enabled: bool,
    active: bool,
    color: Option<egui::Color32>,
) -> Response {
    let p = theme::palette(ui);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), sense);
    let response = if enabled {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(hint)
    } else {
        response.on_hover_text(hint)
    };
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if active {
            painter.rect_filled(rect, 6.0, p.row_selected);
        } else if enabled && response.hovered() {
            painter.rect_filled(rect, 6.0, p.row_hover);
        }
        let fg = if !enabled {
            p.text_secondary.gamma_multiply(0.5)
        } else if active {
            p.primary
        } else {
            color.unwrap_or(p.text_secondary)
        };
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional((size * 0.6).round()),
            fg,
        );
    }
    response
}
