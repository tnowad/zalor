//! Square or round buttons showing one icon glyph (or a picture painted by the caller).

use egui::{Color32, CornerRadius, Response, Role, Sense, Ui, Vec2, Widget, WidgetInfo};

use crate::tokens::{overlay, radius, size};
use crate::widgets::{IconPaint, icon_glyph_size, paint_icon, thin_glyph};
use crate::{input_mode, theme};

#[must_use = "a button does nothing until shown"]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent looks of one button"
)]
pub struct IconButton<'a> {
    icon: &'a str,
    hint: &'a str,
    size: f32,
    enabled: bool,
    active: bool,
    color: Option<Color32>,
    round: bool,
    overlay: bool,
    fixed: bool,
    face: Face<'a>,
}

/// How the button's picture is drawn.
#[derive(Clone, Copy)]
enum Face<'a> {
    Bold,
    Thin(f32),
    Painted(IconPaint<'a>),
}

impl<'a> IconButton<'a> {
    /// `hint` is the hover text, and the button's only name: always give one.
    pub fn new(icon: &'a str, hint: &'a str) -> Self {
        Self {
            icon,
            hint,
            size: size::CONTROL,
            enabled: true,
            active: false,
            color: None,
            round: false,
            overlay: false,
            fixed: false,
            face: Face::Bold,
        }
    }

    /// A button whose picture `paint` draws, given the centre and the colour.
    pub fn painted(hint: &'a str, paint: IconPaint<'a>) -> Self {
        Self {
            face: Face::Painted(paint),
            ..Self::new("", hint)
        }
    }

    /// The glyph in a single light stroke, `glyph` points tall (headers and toolbars).
    pub fn thin(mut self, glyph: f32) -> Self {
        self.face = Face::Thin(glyph);
        self
    }

    /// The side with a mouse; touch mode makes it at least 44. The glyph follows this size, not
    /// the enlarged one.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// A toggle that is on: selected fill, accent glyph.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// The glyph's colour when enabled and not active.
    pub fn color(mut self, color: Option<Color32>) -> Self {
        self.color = color;
        self
    }

    /// A circle with a permanent fill.
    pub fn round(mut self) -> Self {
        self.round = true;
        self
    }

    /// For use on pictures and video: white on a dark fill in both themes.
    pub fn overlay(mut self) -> Self {
        self.overlay = true;
        self
    }

    /// Stays at its size under a finger too: for a strip that has no room for 44 pt targets
    /// yet. Not for new screens.
    pub fn fixed_size(mut self) -> Self {
        self.fixed = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        ui.add(self)
    }
}

impl Widget for IconButton<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let p = theme::palette(ui);
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let side = if self.fixed {
            self.size
        } else {
            input_mode::target(ui.ctx(), self.size)
        };
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), sense);
        let response = if self.enabled {
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(self.hint)
        } else {
            response.on_hover_text(self.hint)
        };
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::Button, self.enabled, self.hint);
            info.selected = self.active.then_some(true);
            info
        });
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let corner = if self.round {
                CornerRadius::same(u8::MAX)
            } else {
                CornerRadius::same(radius::CONTROL)
            };
            let hovered = self.enabled && response.hovered();
            if self.overlay {
                painter.rect_filled(rect, corner, overlay::CONTROL_BG);
                if hovered || self.active {
                    painter.rect_filled(rect, corner, overlay::HOVER);
                }
            } else if self.active {
                painter.rect_filled(rect, corner, p.row_selected);
            } else if hovered {
                painter.rect_filled(rect, corner, p.row_hover);
            } else if self.round {
                painter.rect_filled(rect, corner, p.input_bg);
            }
            let base = if self.overlay { overlay::FG } else { p.text };
            let fg = if !self.enabled {
                base.gamma_multiply(0.3)
            } else if self.active && !self.overlay {
                p.primary
            } else {
                self.color.unwrap_or(base)
            };
            let at = rect.center();
            match self.face {
                Face::Bold => paint_icon(painter, at, self.icon, icon_glyph_size(self.size), fg),
                Face::Thin(glyph) => thin_glyph(painter, at, self.icon, glyph, fg),
                Face::Painted(paint) => paint(painter, at, fg),
            }
            let ring = if self.overlay { overlay::FG } else { p.primary };
            crate::components::focus_ring(ui, &response, rect, corner, ring);
        }
        response
    }
}
