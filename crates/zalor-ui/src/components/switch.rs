//! An on/off switch: a 34 x 20 track, with a 44 pt target in touch mode. [`Switch::show_row`] is
//! a whole settings line: a label, an explanation and the switch.

use egui::{
    Color32, CornerRadius, Id, Pos2, Rect, Response, Role, Sense, Ui, Vec2, WidgetInfo, vec2,
};

use crate::tokens::{radius, space, text};

use crate::{input_mode, theme};

const TRACK: Vec2 = vec2(34.0, 20.0);
const TRACK_RADIUS: u8 = 10;

#[must_use = "a switch does nothing until shown"]
pub struct Switch<'a> {
    id: Id,
    on: bool,
    enabled: bool,
    label: &'a str,
}

impl<'a> Switch<'a> {
    /// `id` must be unique among the switches on screen. The caller flips its value when the
    /// response was clicked.
    pub fn new(id: Id, on: bool) -> Self {
        Self {
            id,
            on,
            enabled: true,
            label: "",
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The switch's accessible name, when the text beside it is drawn by the caller.
    /// [`Self::show_row`] names it itself.
    pub fn label(mut self, label: &'a str) -> Self {
        self.label = label;
        self
    }

    /// A line across the width: `label`, `hint` under it (both wrap) and the switch at the
    /// right. The whole line is the target.
    pub fn show_row(mut self, ui: &mut Ui, label: &'a str, hint: Option<&str>) -> Response {
        self.label = label;
        let id = self.id;
        let p = theme::palette(ui);
        let width = ui.available_width();
        let room = (width - TRACK.x - space::L).max(20.0);
        let color = if self.enabled {
            p.text
        } else {
            p.text_secondary
        };
        let galley = |value: &str, size, color| {
            ui.painter()
                .layout(value.to_owned(), theme::regular(size), color, room)
        };
        let title = galley(label, text::BODY, color);
        let said = hint;
        let hint = hint.map(|h| galley(h, text::CAPTION, p.text_secondary));
        // Enlarged text on a phone held sideways: a line taller than the window could never be
        // seen whole, so the explanation goes under it, outside what is pressed.
        let tall = |hint: &std::sync::Arc<egui::Galley>| {
            title.size().y + hint.size().y > ui.ctx().content_rect().height() / 2.0
        };
        let (hint, below) = match hint {
            Some(hint) if tall(&hint) => (None, Some(hint)),
            hint => (hint, None),
        };
        let text_height = title.size().y + hint.as_ref().map_or(0.0, |h| h.size().y + 2.0);
        let height = (text_height + 2.0 * space::S).max(input_mode::target(ui.ctx(), TRACK.y));
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let response = self.interact(ui, rect);
        let top = rect.center().y - text_height / 2.0;
        let second = top + title.size().y + 2.0;
        ui.painter()
            .galley(Pos2::new(rect.min.x, top), title, color);
        if let Some(hint) = hint {
            ui.painter()
                .galley(Pos2::new(rect.min.x, second), hint, p.text_secondary);
        }
        let track = Rect::from_center_size(
            Pos2::new(rect.max.x - TRACK.x / 2.0, rect.center().y),
            TRACK,
        );
        self.paint(ui, track);
        if let Some(said) = said {
            ui.ctx()
                .accesskit_node_builder(id, |node| node.set_description(said));
        }
        crate::components::focus_ring(ui, &response, rect, radius::SMALL, p.primary);
        if let Some(below) = below {
            let (at, _) = ui.allocate_exact_size(vec2(width, below.size().y), Sense::hover());
            ui.painter().galley(at.min, below, p.text_secondary);
        }
        response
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
        let response = self.interact(ui, hit);
        self.paint(ui, rect);
        crate::components::focus_ring(ui, &response, rect, TRACK_RADIUS, p.text);
        response
    }

    fn interact(&self, ui: &mut Ui, hit: Rect) -> Response {
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let mut response = ui.interact(hit, self.id, sense);
        if self.enabled {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        response.widget_info(|| {
            WidgetInfo::selected(Role::CheckBox, self.enabled, self.on, self.label)
        });
        response
    }

    fn paint(&self, ui: &Ui, rect: Rect) {
        let p = theme::palette(ui);
        let off = off_track(ui.visuals().dark_mode);
        let mut track = if self.on { p.primary_fill } else { off };
        let mut knob_fill = Color32::WHITE;
        let painter = ui.painter();
        let corner = CornerRadius::same(TRACK_RADIUS);
        if !self.enabled {
            let own = if self.on { p.primary } else { p.text_secondary };
            track = own.lerp_to_gamma(p.surface, 1.0 - theme::DISABLED_ALPHA);
            if !self.on {
                // Hollow: an outline and a knob of the same colour.
                knob_fill = track;
                track = Color32::TRANSPARENT;
                let line = egui::Stroke::new(1.5, knob_fill);
                painter.rect_stroke(rect, corner, line, egui::StrokeKind::Inside);
            }
        }
        painter.rect_filled(rect, corner, track);
        let knob = Pos2::new(
            if self.on {
                rect.max.x - 10.0
            } else {
                rect.min.x + 10.0
            },
            rect.center().y,
        );
        painter.circle_filled(knob, 6.5, knob_fill);
    }
}

/// The track of a switch that is off: 3:1 against the white knob and against the page, in
/// both themes (position and colour both say which way it is).
pub(crate) fn off_track(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(0x6b, 0x72, 0x80)
    } else {
        Color32::from_rgb(0x8a, 0x8f, 0x98)
    }
}

/// A settings line bound to `value`: [`Switch::show_row`] that flips it itself. The response is
/// marked changed when it did. `label` must be unique among the lines of its `ui`.
pub fn setting(
    ui: &mut Ui,
    value: &mut bool,
    label: &str,
    hint: Option<&str>,
    enabled: bool,
) -> Response {
    let id = ui.scope_id().with(("switch-setting", label));
    let mut response = Switch::new(id, *value)
        .enabled(enabled)
        .show_row(ui, label, hint);
    crate::settings_search::scroll_here(ui.ctx(), label, &response);
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response
}
