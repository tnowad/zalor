//! Small shared widgets.

use egui::{Align2, FontId, Response, Sense, Ui, Vec2};

use crate::theme;

/// The glyph size of an icon button of `size`: the official client's 24 px icons in a 32 px or
/// larger button, three quarters of the button in a smaller one.
/// The inset of the chips above the composer input (reply quote, pasted images, uploads): the
/// composer panel has no margin of its own, so they sit 12 px in from its sides.
pub fn chip_inset() -> egui::Frame {
    egui::Frame::new().inner_margin(egui::Margin {
        left: 12,
        right: 12,
        top: 6,
        bottom: 0,
    })
}

pub fn icon_glyph_size(size: f32) -> f32 {
    (size * 0.75).min(24.0).round()
}

/// Paints `icon` centred at `center`, a little heavier than Phosphor's regular weight (the font
/// ships no bold or fill variant): the glyph is laid down twice, half a pixel apart.
pub fn paint_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    icon: &str,
    size: f32,
    color: egui::Color32,
) {
    let font = FontId::proportional(size);
    for d in [-0.25, 0.25] {
        painter.text(
            center + Vec2::splat(d),
            Align2::CENTER_CENTER,
            icon,
            font.clone(),
            color,
        );
    }
}

/// A square, frameless icon button: `row_hover` fill on hover, `row_selected` fill and the accent
/// colour when `active`. The glyph is 24 px (see [`icon_glyph_size`]) in the primary text colour;
/// disabled buttons are dimmed and show `hint` as their disabled hover text.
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
            p.text.gamma_multiply(0.3)
        } else if active {
            p.primary
        } else {
            color.unwrap_or(p.text)
        };
        paint_icon(painter, rect.center(), icon, icon_glyph_size(size), fg);
    }
    response
}
