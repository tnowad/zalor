//! An on/off switch: a 34 x 20 track, with a 44 pt target in touch mode.

use egui::{Color32, CornerRadius, Id, Pos2, Rect, Response, Sense, Ui, Vec2, vec2};

use crate::{input_mode, theme};

const TRACK: Vec2 = vec2(34.0, 20.0);

#[must_use = "a switch does nothing until shown"]
pub struct Switch {
    id: Id,
    on: bool,
    enabled: bool,
}

impl Switch {
    /// `id` must be unique among the switches on screen. The caller flips its value when the
    /// response was clicked.
    pub fn new(id: Id, on: bool) -> Self {
        Self {
            id,
            on,
            enabled: true,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Allocates its own space.
    pub fn show(self, ui: &mut Ui) -> Response {
        let size = vec2(
            input_mode::target(ui.ctx(), TRACK.x),
            input_mode::target(ui.ctx(), TRACK.y),
        );
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        self.show_at(ui, Rect::from_center_size(rect.center(), TRACK))
    }

    /// Draws the track in `rect`, which a painted layout has already set aside. In touch mode
    /// the target reaches past it.
    pub fn show_at(self, ui: &mut Ui, rect: Rect) -> Response {
        let p = theme::palette(ui);
        let hit = Rect::from_center_size(
            rect.center(),
            vec2(
                input_mode::target(ui.ctx(), rect.width()),
                input_mode::target(ui.ctx(), rect.height()),
            ),
        );
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let mut response = ui.interact(hit, self.id, sense);
        if self.enabled {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        let off = if ui.visuals().dark_mode {
            p.text_secondary
        } else {
            Color32::from_gray(0xb5)
        };
        let mut track = if self.on { p.primary } else { off };
        if !self.enabled {
            track = track.lerp_to_gamma(p.surface, 0.62);
        }
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(10), track);
        let knob = Pos2::new(
            if self.on {
                rect.max.x - 10.0
            } else {
                rect.min.x + 10.0
            },
            rect.center().y,
        );
        painter.circle_filled(knob, 6.5, Color32::WHITE);
        response
    }
}
