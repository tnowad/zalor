//! Multi-line text inputs: [`TextField`](super::text_field::TextField)'s look and focus ring,
//! growing with their text.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Response, Ui};

use crate::keyboard::{self, Kind};
use crate::tokens::{radius, size, text};
use crate::{input_mode, theme};

use super::text_field::{LIGHT_FILL, focus_ring_box};

/// The box's side and top margins around the text.
const PADDING: Margin = Margin::symmetric(10, 8);

#[must_use = "a text area does nothing until shown"]
pub struct TextArea<'a> {
    id: &'a str,
    name: &'a str,
    value: &'a mut String,
    hint: &'a str,
    rows: usize,
    char_limit: usize,
    counter: bool,
    enabled: bool,
    width: f32,
}

impl<'a> TextArea<'a> {
    /// `id` must be unique among the fields on screen. `name` says what is written here ("Note
    /// text"); it is the accessible name and is not painted.
    pub fn new(id: &'a str, name: &'a str, value: &'a mut String) -> Self {
        Self {
            id,
            name,
            value,
            hint: "",
            rows: 3,
            char_limit: usize::MAX,
            counter: false,
            enabled: true,
            width: f32::INFINITY,
        }
    }

    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = hint;
        self
    }

    /// The lines shown while the text is shorter.
    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = rows;
        self
    }

    /// The most characters the field takes.
    pub fn char_limit(mut self, limit: usize) -> Self {
        self.char_limit = limit;
        self
    }

    /// Shows "typed/limit" under the text.
    pub fn counter(mut self) -> Self {
        self.counter = true;
        self
    }

    /// False shows the value without letting it change.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// This wide instead of all the width left (never wider than that).
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Takes the width that is left. Returns the text edit's response.
    pub fn show(self, ui: &mut Ui) -> Response {
        let p = theme::palette(ui);
        let width = self.width.min(ui.available_width());
        let inner = (width - PADDING.sum().x - 2.0).max(0.0);
        let border = if ui.visuals().dark_mode {
            p.divider
        } else {
            LIGHT_FILL
        };
        let corner = CornerRadius::same(radius::SMALL);
        let boxed = Frame::new()
            .fill(p.surface)
            .stroke(egui::Stroke::new(1.0, border))
            .corner_radius(corner)
            .inner_margin(PADDING)
            .show(ui, |ui| {
                ui.set_width(inner);
                ui.vertical(|ui| {
                    let field = ui.add(
                        egui::TextEdit::multiline(self.value)
                            .id_salt(self.id)
                            .hint_text(self.hint)
                            .interactive(self.enabled)
                            .char_limit(self.char_limit)
                            .text_color_opt((!self.enabled).then_some(p.text_secondary))
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .font(theme::regular(text::SMALL))
                            .desired_rows(self.rows)
                            .min_size(egui::vec2(0.0, input_mode::target(ui.ctx(), size::CONTROL)))
                            .desired_width(inner),
                    );
                    if self.counter {
                        let count = self.value.chars().count();
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            ui.label(
                                egui::RichText::new(format!("{count}/{}", self.char_limit))
                                    .font(theme::regular(text::CAPTION))
                                    .color(p.text_secondary),
                            );
                        });
                    }
                    field
                })
                .inner
            });
        let field = boxed.inner;
        keyboard::set(&field, Kind::Text);
        let name = self.name;
        ui.ctx()
            .accesskit_node_builder(field.id, |node| node.set_label(name));
        focus_ring_box(ui, &field, boxed.response.rect, corner);
        field
    }
}
