//! The photo with the four corners of the page on it, to be dragged or moved with the arrows.

use egui::{Color32, Key, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, Vec2, vec2};

use super::detect::Quad;
use crate::i18n::t;
use crate::tokens::overlay;

/// How far one arrow key press moves a corner, as a part of the picture.
const NUDGE: f32 = 0.005;

/// The corners after the picture is turned a quarter to the right, still from the top left.
pub fn rotated_right(q: Quad) -> Quad {
    let turn = |(x, y): (f32, f32)| (1.0 - y, x);
    [turn(q[3]), turn(q[0]), turn(q[1]), turn(q[2])]
}

/// The corners after the picture is turned a quarter to the left.
pub fn rotated_left(q: Quad) -> Quad {
    let turn = |(x, y): (f32, f32)| (y, 1.0 - x);
    [turn(q[1]), turn(q[2]), turn(q[3]), turn(q[0])]
}

/// Draws the picture, at most `max` in size, and moves `corners` as they are dragged.
pub fn show(ui: &mut Ui, texture: &TextureHandle, max: Vec2, corners: &mut Quad) -> Rect {
    let size = texture.size_vec2();
    let margin = crate::input_mode::target(ui.ctx(), 24.0) / 2.0;
    let room = (max - Vec2::splat(2.0 * margin)).max(Vec2::splat(64.0));
    let scale = (room.x / size.x).min(room.y / size.y);
    let shown = size * scale;
    let (outer, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), shown.y + 2.0 * margin),
        Sense::hover(),
    );
    let rect = Rect::from_center_size(outer.center(), shown);
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        overlay::UNTINTED,
    );
    let at = |(x, y): (f32, f32)| rect.min + vec2(x * rect.width(), y * rect.height());
    let accent = crate::theme::palette(ui).primary;
    let names = [
        t("scan.top_left"),
        t("scan.top_right"),
        t("scan.bottom_right"),
        t("scan.bottom_left"),
    ];
    let mut focused = [false; 4];
    for (i, name) in names.into_iter().enumerate() {
        let hit = Rect::from_center_size(at(corners[i]), Vec2::splat(2.0 * margin));
        let response = ui.interact(
            hit,
            ui.scope_id().with(("scan-corner", i)),
            Sense::click_and_drag(),
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        if response.dragged() {
            let delta = response.drag_delta();
            corners[i].0 += delta.x / rect.width();
            corners[i].1 += delta.y / rect.height();
        }
        if response.has_focus() {
            focused[i] = true;
            // The arrows move the corner, not the focus.
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..egui::EventFilter::default()
                    },
                );
            });
            ui.input(|input| {
                for (key, dx, dy) in [
                    (Key::ArrowLeft, -1.0, 0.0),
                    (Key::ArrowRight, 1.0, 0.0),
                    (Key::ArrowUp, 0.0, -1.0),
                    (Key::ArrowDown, 0.0, 1.0),
                ] {
                    let presses = input.num_presses(key);
                    #[allow(clippy::cast_precision_loss, reason = "a few key presses")]
                    let step = NUDGE * presses as f32;
                    corners[i].0 += dx * step;
                    corners[i].1 += dy * step;
                }
            });
        }
        corners[i].0 = corners[i].0.clamp(0.0, 1.0);
        corners[i].1 = corners[i].1.clamp(0.0, 1.0);
    }
    let points = corners.map(at);
    for i in 0..4 {
        let edge = [points[i], points[(i + 1) % 4]];
        // A dark edge under the accent, to be seen on any paper.
        ui.painter()
            .line_segment(edge, Stroke::new(4.0, overlay::SHADE_STRONG));
        ui.painter().line_segment(edge, Stroke::new(2.0, accent));
    }
    for (i, point) in points.into_iter().enumerate() {
        let radius = if focused[i] { 11.0 } else { 8.0 };
        ui.painter().circle(
            point,
            radius,
            Color32::TRANSPARENT,
            Stroke::new(3.0, accent),
        );
        ui.painter()
            .circle_stroke(point, radius + 2.0, Stroke::new(1.0, overlay::FG));
    }
    rect
}
