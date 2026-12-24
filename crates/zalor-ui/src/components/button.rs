//! Text buttons.

use egui::{Color32, Response, RichText, Ui, Widget, vec2};

use crate::tokens::{radius, size, text};
use crate::{input_mode, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// The one main action of a view.
    Primary,
    /// Everything else.
    Secondary,
    /// Removes or destroys something.
    Danger,
    /// No fill: a minor action inside text or a header.
    Text,
}

#[must_use = "a button does nothing until shown"]
pub struct Button<'a> {
    label: &'a str,
    kind: ButtonKind,
    enabled: bool,
    full_width: bool,
    one_line: bool,
}

impl<'a> Button<'a> {
    pub fn new(kind: ButtonKind, label: &'a str) -> Self {
        Self {
            label,
            kind,
            enabled: true,
            full_width: false,
            one_line: false,
        }
    }

    pub fn primary(label: &'a str) -> Self {
        Self::new(ButtonKind::Primary, label)
    }

    pub fn secondary(label: &'a str) -> Self {
        Self::new(ButtonKind::Secondary, label)
    }

    pub fn danger(label: &'a str) -> Self {
        Self::new(ButtonKind::Danger, label)
    }

    pub fn text(label: &'a str) -> Self {
        Self::new(ButtonKind::Text, label)
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Fills the width left in the row or column.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// A label that is somebody else's text and may be long: cut short on one line, with the
    /// whole of it on hover.
    pub fn one_line(mut self) -> Self {
        self.one_line = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        ui.add(self)
    }
}

impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let p = theme::palette(ui);
        let (fill, color) = match self.kind {
            ButtonKind::Text if self.enabled => (Color32::TRANSPARENT, p.primary),
            ButtonKind::Text => (Color32::TRANSPARENT, p.text_secondary),
            _ if !self.enabled => (p.input_bg, p.text_secondary),
            ButtonKind::Primary => (p.primary_fill, p.on_primary),
            ButtonKind::Secondary => (p.input_bg, p.text),
            ButtonKind::Danger => (p.input_bg, p.error),
        };
        let width = if self.full_width {
            ui.available_width()
        } else if self.kind == ButtonKind::Text {
            // No box to size: as wide as the words (44 under a finger).
            input_mode::target(ui.ctx(), 0.0)
        } else {
            size::BUTTON_MIN_WIDTH
        };
        let height = input_mode::target(ui.ctx(), size::BUTTON);
        let button = egui::Button::new(
            RichText::new(self.label)
                .font(theme::semibold(text::SMALL))
                .color(color),
        )
        .fill(fill)
        .corner_radius(radius::SMALL)
        .min_size(vec2(width, height));
        // The accent ring egui draws on focus does not show on a button filled with the accent.
        let ring = (self.kind == ButtonKind::Primary).then_some(p.on_primary);
        let ringed = |ui: &Ui, response: Response| {
            if let Some(colour) = ring {
                let rect = response.rect.shrink(1.0);
                crate::components::focus_ring(ui, &response, rect, radius::SMALL, colour);
            }
            response
        };
        if !self.full_width {
            let response = ui.add_enabled(self.enabled, button);
            return ringed(ui, response);
        }
        let (label, one_line) = (self.label, self.one_line);
        // Across a column the label stays in the middle.
        let centred = egui::Layout::centered_and_justified(egui::Direction::LeftToRight);
        let response = ui.allocate_ui_with_layout(vec2(width, height), centred, |ui| {
            if one_line {
                ui.add_enabled(self.enabled, button.truncate())
                    .on_hover_text(label)
            } else {
                ui.add_enabled(self.enabled, button.wrap())
            }
        });
        ringed(ui, response.inner)
    }
}
