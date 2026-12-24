//! Small shared widgets.

use egui::{Align2, FontId, Response, Sense, Ui, Vec2};
use zalor_model::zalo_icons::{PANEL_TOGGLE, USERS_PLUS};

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

/// How an icon is drawn into a button: centre, colour.
pub type IconPaint<'a> = &'a dyn Fn(&egui::Painter, egui::Pos2, egui::Color32);

/// A square, frameless button like [`icon_button`] whose icon is drawn by `paint` in a single,
/// light stroke (the header and the quick actions of the official client use thin icons).
pub fn thin_icon_button(
    ui: &mut Ui,
    size: f32,
    hint: &str,
    active: bool,
    paint: IconPaint<'_>,
) -> Response {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if active {
            painter.rect_filled(rect, 6.0, p.row_selected);
        } else if response.hovered() {
            painter.rect_filled(rect, 6.0, p.row_hover);
        }
        paint(
            painter,
            rect.center(),
            if active { p.primary } else { p.text },
        );
    }
    response
}

/// A single-stroke glyph centred at `center`, `size` points tall.
pub fn thin_glyph(
    painter: &egui::Painter,
    center: egui::Pos2,
    icon: &str,
    size: f32,
    color: egui::Color32,
) {
    painter.text(
        center,
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(size),
        color,
    );
}

/// Two people with a small plus at the top right: "add members" and "create group".
pub fn paint_users_plus(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    color: egui::Color32,
) {
    if crate::zalo_icons::has(painter.ctx(), USERS_PLUS) {
        locator(painter, center, crate::icons::USERS);
        let icon = USERS_PLUS.to_string();
        thin_glyph(painter, center, &icon, size * 1.1, color);
        return;
    }
    thin_glyph(
        painter,
        center + egui::vec2(-size * 0.05, size * 0.1),
        crate::icons::USERS,
        size * 1.05,
        color,
    );
    let at = center + egui::vec2(size * 0.36, -size * 0.36);
    let arm = size * 0.16;
    let stroke = egui::Stroke::new(1.3, color);
    painter.line_segment(
        [at - egui::vec2(arm, 0.0), at + egui::vec2(arm, 0.0)],
        stroke,
    );
    painter.line_segment(
        [at - egui::vec2(0.0, arm), at + egui::vec2(0.0, arm)],
        stroke,
    );
}

/// An invisible glyph where a custom-painted button sits: headless tests find buttons by the
/// icon text they paint, and the shapes drawn by hand carry none.
pub fn locator(painter: &egui::Painter, center: egui::Pos2, icon: &str) {
    thin_glyph(painter, center, icon, 12.0, egui::Color32::TRANSPARENT);
}

/// The info-panel toggle: a square outline with its right third filled.
pub fn paint_panel_toggle(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    locator(painter, center, crate::icons::SIDEBAR_SIMPLE);
    if crate::zalo_icons::has(painter.ctx(), PANEL_TOGGLE) {
        thin_glyph(painter, center, &PANEL_TOGGLE.to_string(), 22.0, color);
        return;
    }
    let outer = egui::Rect::from_center_size(center, egui::vec2(18.0, 18.0));
    painter.rect_stroke(
        outer,
        egui::CornerRadius::same(2),
        egui::Stroke::new(1.6, color),
        egui::StrokeKind::Inside,
    );
    let filled = egui::Rect::from_min_max(egui::pos2(outer.max.x - 8.0, outer.min.y), outer.max);
    painter.rect_filled(
        filled,
        egui::CornerRadius {
            nw: 0,
            sw: 0,
            ne: 2,
            se: 2,
        },
        color,
    );
}
