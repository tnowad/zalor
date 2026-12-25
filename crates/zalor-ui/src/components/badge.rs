//! Unread counts.

use egui::{Color32, CornerRadius, Pos2, Rect, Response, Sense, Ui, Widget, vec2};

use crate::theme::{self, Palette};
use crate::tokens::{radius, text};

/// The chat list's cap, like the official client's ("5+").
pub const CAP_CHAT_LIST: u32 = 5;
/// The cap everywhere else ("99+").
pub const CAP_DEFAULT: u32 = 99;
const HEIGHT: f32 = 16.0;

/// Taller where enlarged text needs it.
fn height(digits: &egui::Galley) -> f32 {
    HEIGHT.max(digits.size().y)
}

/// `count`, or "`cap`+" above the cap.
pub fn label(count: u32, cap: u32) -> String {
    if count > cap {
        format!("{cap}+")
    } else {
        count.to_string()
    }
}

#[derive(Clone, Copy)]
#[must_use = "a badge does nothing until shown"]
pub struct Badge {
    count: u32,
    cap: u32,
    muted: bool,
}

impl Badge {
    pub fn new(count: u32) -> Self {
        Self {
            count,
            cap: CAP_DEFAULT,
            muted: false,
        }
    }

    pub fn cap(mut self, cap: u32) -> Self {
        self.cap = cap;
        self
    }

    /// Grey, for a muted conversation.
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Paints it with its right edge at `right_center.x`, centred on `right_center.y`; returns
    /// where it went.
    pub fn paint(self, painter: &egui::Painter, p: &Palette, right_center: Pos2) -> Rect {
        let galley = painter.layout_no_wrap(
            label(self.count, self.cap),
            theme::semibold(text::BADGE),
            Color32::WHITE,
        );
        let height = height(&galley);
        let size = vec2((galley.size().x + 10.0).max(height), height);
        let rect = Rect::from_min_size(
            Pos2::new(right_center.x - size.x, right_center.y - size.y / 2.0),
            size,
        );
        painter.rect_filled(
            rect,
            CornerRadius::same(radius::CARD),
            if self.muted { p.badge_muted } else { p.badge },
        );
        painter.galley(
            rect.center() - galley.size() / 2.0,
            galley,
            Color32::PLACEHOLDER,
        );
        rect
    }
}

impl Widget for Badge {
    fn ui(self, ui: &mut Ui) -> Response {
        let galley = ui.painter().layout_no_wrap(
            label(self.count, self.cap),
            theme::semibold(text::BADGE),
            Color32::WHITE,
        );
        let height = height(&galley);
        let width = (galley.size().x + 10.0).max(height);
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let p = theme::palette(ui);
        self.paint(ui.painter(), p, rect.right_center());
        response
    }
}
