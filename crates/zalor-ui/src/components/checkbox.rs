//! A box that is ticked or not: for picking things from a list, or an option of a form that a
//! button then applies. A setting that takes effect at once is a
//! [`crate::components::switch::Switch`].

use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Response, Role, Sense, Stroke, Ui, Vec2,
    WidgetInfo, vec2,
};

use crate::tokens::{radius, size, space, text};
use crate::{icons, input_mode, theme};

/// The side of the drawn box, and of a radio button's circle.
const MARK: f32 = 18.0;

#[must_use = "a checkbox does nothing until shown"]
pub struct Checkbox<'a> {
    id: Id,
    on: bool,
    label: &'a str,
    enabled: bool,
    hide_label: bool,
}

impl<'a> Checkbox<'a> {
    /// `id` must be unique among the boxes on screen; `label` is also its accessible name. The
    /// caller flips its value when the response was clicked.
    pub fn new(id: Id, on: bool, label: &'a str) -> Self {
        Self {
            id,
            on,
            label,
            enabled: true,
            hide_label: false,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The box alone, beside something the caller draws: the label is only its name.
    pub fn hide_label(mut self) -> Self {
        self.hide_label = true;
        self
    }

    /// The box and its label, as wide as they are (a long label wraps). Both are the target.
    pub fn show(self, ui: &mut Ui) -> Response {
        self.into_mark().show(ui, None, false)
    }

    /// A line across the width, with `hint` under the label. The whole line is the target.
    pub fn show_row(self, ui: &mut Ui, hint: Option<&str>) -> Response {
        self.into_mark().show(ui, hint, true)
    }

    fn into_mark(self) -> Mark<'a> {
        Mark {
            id: self.id,
            on: self.on,
            label: self.label,
            enabled: self.enabled,
            hide_label: self.hide_label,
            round: false,
            text_size: text::BODY,
        }
    }
}

/// What a checkbox and a radio button share.
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent looks of one control"
)]
pub(super) struct Mark<'a> {
    pub id: Id,
    pub on: bool,
    pub label: &'a str,
    pub enabled: bool,
    pub hide_label: bool,
    /// A radio button.
    pub round: bool,
    pub text_size: f32,
}

impl Mark<'_> {
    pub(super) fn show(self, ui: &mut Ui, hint: Option<&str>, row: bool) -> Response {
        let p = theme::palette(ui);
        let color = if self.enabled {
            p.text
        } else {
            p.text_secondary
        };
        let gap = space::M;
        let room = (ui.available_width() - MARK - gap).max(20.0);
        let galley = |value: &str, size, color| {
            ui.painter()
                .layout(value.to_owned(), theme::regular(size), color, room)
        };
        let title = (!self.hide_label).then(|| galley(self.label, self.text_size, color));
        let hint = hint.map(|h| galley(h, text::CAPTION, p.text_secondary));
        let title_size = title.as_ref().map_or(Vec2::ZERO, |g| g.size());
        let text_height = title_size.y + hint.as_ref().map_or(0.0, |h| h.size().y + 2.0);
        let height = (text_height + 2.0 * space::XS).max(input_mode::target(ui.ctx(), MARK + 4.0));
        let width = if row {
            ui.available_width()
        } else if title.is_some() {
            // A one-letter label is narrower than a finger.
            (MARK + gap + title_size.x).max(input_mode::target(ui.ctx(), 0.0))
        } else {
            input_mode::target(ui.ctx(), MARK)
        };
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let mut response = ui.interact(rect, self.id, sense);
        if self.enabled {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        let role = if self.round {
            Role::RadioButton
        } else {
            Role::CheckBox
        };
        response.widget_info(|| WidgetInfo::selected(role, self.enabled, self.on, self.label));

        let left = if title.is_some() || row {
            rect.min.x
        } else {
            rect.center().x - MARK / 2.0
        };
        let mark = Rect::from_min_size(
            Pos2::new(left, rect.center().y - MARK / 2.0),
            Vec2::splat(MARK),
        );
        self.paint(ui, mark);
        let text_left = mark.max.x + gap;
        let top = rect.center().y - text_height / 2.0;
        if let Some(title) = title {
            ui.painter().galley(Pos2::new(text_left, top), title, color);
        }
        if let Some(hint) = hint {
            let at = Pos2::new(text_left, top + title_size.y + 2.0);
            ui.painter().galley(at, hint, p.text_secondary);
        }
        crate::components::focus_ring(ui, &response, rect, radius::SMALL, p.primary);
        response
    }

    fn paint(&self, ui: &Ui, rect: Rect) {
        let p = theme::palette(ui);
        let fade = |c: Color32| {
            if self.enabled {
                c
            } else {
                c.lerp_to_gamma(p.surface, 1.0 - theme::DISABLED_ALPHA)
            }
        };
        // A radio is a ring on the page; a checked box is a fill under a white tick. Disabled, the
        // box takes the lighter accent, which keeps its contrast faded.
        let accent = fade(if self.round || !self.enabled {
            p.primary
        } else {
            p.primary_fill
        });
        let border = Stroke::new(
            1.5,
            if self.on {
                accent
            } else {
                fade(p.text_secondary)
            },
        );
        let painter = ui.painter();
        if self.round {
            painter.circle_stroke(rect.center(), MARK / 2.0 - 1.0, border);
            if self.on {
                painter.circle_filled(rect.center(), MARK / 2.0 - 5.0, accent);
            }
            return;
        }
        let corner = CornerRadius::same(radius::SMALL);
        if self.on {
            painter.rect_filled(rect, corner, accent);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                icons::CHECK,
                FontId::proportional(size::ICON_SMALL),
                p.on_primary,
            );
        } else {
            painter.rect_stroke(rect, corner, border, egui::StrokeKind::Inside);
        }
    }
}
