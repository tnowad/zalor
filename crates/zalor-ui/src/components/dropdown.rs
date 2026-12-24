//! One choice out of a list that opens under its button. Its items are finger-sized in touch
//! mode, which egui's `ComboBox` items are not.

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Popup, Pos2, Response, Role, Sense, Stroke, Ui,
    WidgetInfo, vec2,
};

use crate::components::scroll::finger_scroll;
use crate::tokens::{radius, size, space, text};
use crate::{icons, input_mode, theme};

/// The tallest an open list gets; in a short window, half of it.
const LIST_HEIGHT: f32 = 320.0;

#[derive(Clone, Copy)]
enum Width {
    Fit,
    Full,
    Exact(f32),
}

#[must_use = "a dropdown does nothing until shown"]
pub struct Dropdown<'a> {
    id: &'a str,
    name: &'a str,
    width: Width,
    enabled: bool,
    placeholder: &'a str,
}

impl<'a> Dropdown<'a> {
    /// `id` must be unique among the dropdowns on screen. `name` says what is chosen ("Theme");
    /// it is the accessible name and is not painted.
    pub fn new(id: &'a str, name: &'a str) -> Self {
        Self {
            id,
            name,
            width: Width::Fit,
            enabled: true,
            placeholder: "",
        }
    }

    /// This wide (never wider than the room there is). Without it: as wide as the longest
    /// option.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Width::Exact(width);
        self
    }

    /// Fills the width left.
    pub fn full_width(mut self) -> Self {
        self.width = Width::Full;
        self
    }

    /// Shown while `current` is none of the options.
    pub fn placeholder(mut self, placeholder: &'a str) -> Self {
        self.placeholder = placeholder;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shows the button with the label of `current`, and the list when it is pressed. Sets
    /// `current` and returns true when another option is chosen.
    pub fn show<T: Clone + PartialEq, L: AsRef<str>>(
        self,
        ui: &mut Ui,
        options: &[(T, L)],
        current: &mut T,
    ) -> bool {
        let p = theme::palette(ui);
        let value = options
            .iter()
            .find(|(v, _)| v == current)
            .map_or(self.placeholder, |(_, label)| label.as_ref());
        // Text inset and the room of the caret.
        let extra = space::M + space::M + size::ICON_SMALL + space::M;
        let widest = options
            .iter()
            .map(|(_, label)| {
                ui.painter()
                    .layout_no_wrap(
                        label.as_ref().to_owned(),
                        theme::regular(text::SMALL),
                        Color32::PLACEHOLDER,
                    )
                    .size()
                    .x
            })
            .fold(0.0_f32, f32::max)
            .max(
                ui.painter()
                    .layout_no_wrap(
                        self.placeholder.to_owned(),
                        theme::regular(text::SMALL),
                        Color32::PLACEHOLDER,
                    )
                    .size()
                    .x,
            );
        let room = ui.available_width();
        let width = match self.width {
            Width::Fit => (widest + extra).max(size::BUTTON_MIN_WIDTH).min(room),
            Width::Full => room,
            Width::Exact(w) => w.min(room),
        };
        let height = input_mode::target(ui.ctx(), size::CONTROL);
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let id = ui.scope_id().with(("dropdown", self.id));
        let mut response = ui.interact(rect, id, sense);
        if self.enabled {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::ComboBox, self.enabled, self.name);
            info.current_text_value = Some(value.to_owned());
            info
        });
        let color = if self.enabled {
            p.text
        } else {
            p.text_secondary
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(radius::SMALL),
            if response.hovered() && self.enabled {
                p.row_hover
            } else {
                p.surface
            },
            Stroke::new(1.0, p.divider),
            egui::StrokeKind::Inside,
        );
        line(
            ui,
            value,
            color,
            Pos2::new(rect.min.x + space::M, rect.center().y),
            width - extra + space::M,
        );
        ui.painter().text(
            Pos2::new(rect.max.x - space::M, rect.center().y),
            Align2::RIGHT_CENTER,
            icons::CARET_DOWN,
            FontId::proportional(size::ICON_SMALL),
            p.text_secondary,
        );
        crate::components::focus_ring(ui, &response, rect, radius::SMALL, p.primary);
        if !self.enabled {
            return false;
        }

        // Set by the press that opens the list, taken by its first frame.
        let opening = id.with("opening");
        let by_keyboard = response.has_focus();
        if response.clicked() {
            ui.data_mut(|d| d.insert_temp(opening, by_keyboard));
        }
        let screen = ui.ctx().content_rect();
        let list_width = (widest + 2.0 * space::M + space::L)
            .max(width)
            .min(screen.width() - 2.0 * space::L);
        list(&response, list_width, opening, options, current)
    }
}

/// The open list under `button`. Returns whether another option was chosen.
fn list<T: Clone + PartialEq, L: AsRef<str>>(
    button: &Response,
    width: f32,
    opening: Id,
    options: &[(T, L)],
    current: &mut T,
) -> bool {
    let mut changed = false;
    Popup::menu(button).width(width).show(|ui| {
        let opened: Option<bool> = ui.data_mut(|d| d.remove_temp(opening));
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_width(width);
        let half = ui.ctx().content_rect().height() / 2.0;
        let scrolled = egui::ScrollArea::vertical()
            .max_height(LIST_HEIGHT.min(half))
            .show(ui, |ui| {
                for (i, (option, label)) in options.iter().enumerate() {
                    let selected = *current == *option;
                    let item = item(ui, button.id.with(i), label.as_ref(), selected);
                    // With nothing chosen the keyboard starts on the first option.
                    let start = selected || (i == 0 && !options.iter().any(|(v, _)| v == current));
                    if start && let Some(keyboard) = opened {
                        item.scroll_to_me(Some(egui::Align::Center));
                        if keyboard {
                            item.request_focus();
                        }
                    }
                    if item.clicked() {
                        // The keyboard goes back to the button, not to nowhere.
                        if item.has_focus() {
                            button.request_focus();
                        }
                        if !selected {
                            *current = option.clone();
                            changed = true;
                        }
                        // The popup closes itself for a pointer, not for a key.
                        ui.close();
                    }
                }
            });
        finger_scroll(ui, &scrolled);
    });
    changed
}

/// One line of an open list.
fn item(ui: &mut Ui, id: Id, label: &str, selected: bool) -> Response {
    let p = theme::palette(ui);
    let height = input_mode::target(ui.ctx(), size::BUTTON);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, label));
    let corner = CornerRadius::same(radius::SMALL);
    if selected {
        ui.painter().rect_filled(rect, corner, p.row_selected);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, corner, p.row_hover);
    }
    let at = Pos2::new(rect.min.x + space::M, rect.center().y);
    line(ui, label, p.text, at, rect.width() - 2.0 * space::M);
    crate::components::focus_ring(ui, &response, rect, corner, p.primary);
    response
}

/// One line of text cut with an ellipsis to `width`, its left edge and vertical centre at `at`.
fn line(ui: &Ui, value: &str, color: Color32, at: Pos2, width: f32) {
    let mut job =
        LayoutJob::simple_singleline(value.to_owned(), theme::regular(text::SMALL), color);
    job.wrap = TextWrapping::truncate_at_width(width.max(20.0));
    let galley = ui.painter().layout_job(job);
    let at = Pos2::new(at.x, at.y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, color);
}
