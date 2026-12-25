//! One-line text inputs, with an optional leading icon and clear button.

use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Pos2, Rect, Response, Role, Sense, Ui,
    WidgetInfo, vec2,
};

use crate::i18n::t;
use crate::keyboard::{self, Kind};
use crate::tokens::{radius, size, text};
use crate::{icons, input_mode, theme};

/// The reference's search-field fill and border in the light theme.
pub(super) const LIGHT_FILL: Color32 = Color32::from_rgb(0xf1, 0xf2, 0xf4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldStyle {
    /// Grey fill, no border: lists and panels.
    Filled,
    /// Surface fill, 1 px border: inside page-coloured views.
    Outlined,
}

#[must_use = "a field does nothing until shown"]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of the builder"
)]
pub struct TextField<'a> {
    id: &'a str,
    value: &'a mut String,
    hint: &'a str,
    name: &'a str,
    style: FieldStyle,
    icon: Option<&'a str>,
    clearable: bool,
    password: bool,
    enabled: bool,
    char_limit: usize,
    width: f32,
    /// What the Android soft keyboard is told the field takes.
    kind: Kind,
    submits: bool,
    autofocus: bool,
}

impl<'a> TextField<'a> {
    /// `id` must be unique among the fields on screen.
    pub fn new(id: &'a str, value: &'a mut String) -> Self {
        Self {
            id,
            value,
            hint: "",
            name: "",
            style: FieldStyle::Outlined,
            icon: None,
            clearable: false,
            password: false,
            enabled: true,
            char_limit: usize::MAX,
            width: f32::INFINITY,
            kind: Kind::Text,
            submits: false,
            autofocus: false,
        }
    }

    /// A search field: magnifier and clear button, and the search keyboard.
    pub fn search(id: &'a str, value: &'a mut String) -> Self {
        Self::new(id, value)
            .icon(icons::MAGNIFYING_GLASS)
            .clearable()
            .kind(Kind::Search)
    }

    pub(crate) fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    /// What a screen reader calls the field, where the hint does not say it.
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = name;
        self
    }

    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = hint;
        self
    }

    pub fn style(mut self, style: FieldStyle) -> Self {
        self.style = style;
        self
    }

    pub fn icon(mut self, icon: &'a str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn clearable(mut self) -> Self {
        self.clearable = true;
        self
    }

    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }

    /// False shows the value without letting it change.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The most characters the field takes.
    pub fn char_limit(mut self, limit: usize) -> Self {
        self.char_limit = limit;
        self
    }

    /// This wide instead of all the width left (never wider than that).
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Enter in this field presses the main button of the dialog's [`Footer`] after it, if that
    /// one is on and removes nothing.
    ///
    /// [`Footer`]: crate::components::dialog::Footer
    pub fn submits(mut self) -> Self {
        self.submits = true;
        self
    }

    /// Takes the keyboard when it comes on screen: the field a dialog is opened to fill in.
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    #[allow(clippy::too_many_lines, reason = "one field, painted back to front")]
    /// Takes the width that is left. Returns the text edit's response.
    pub fn show(self, ui: &mut Ui) -> Response {
        if self.password {
            // Not to be in a shared picture of the screen.
            crate::calls::call_tools::mark_private(ui.ctx());
        }
        let p = theme::palette(ui);
        let height = input_mode::target(ui.ctx(), size::CONTROL);
        let (rect, _) = ui.allocate_exact_size(
            vec2(self.width.min(ui.available_width()), height),
            Sense::hover(),
        );
        let filled = self.style == FieldStyle::Filled;
        // The magnifier's left edge and size, and where the text starts after it.
        let (icon_x, icon_size, edit_left, font_size) = if filled {
            (10.0, 16.0, 32.0, text::BODY)
        } else {
            (7.0, size::ICON_SMALL, 30.0, text::SMALL)
        };
        paint_background(ui, rect, filled);
        let mut left = rect.min.x + 10.0;
        if let Some(icon) = self.icon {
            ui.painter().text(
                Pos2::new(rect.min.x + icon_x, rect.center().y),
                Align2::LEFT_CENTER,
                icon,
                FontId::proportional(icon_size),
                p.text_secondary,
            );
            left = rect.min.x + edit_left;
        }
        let clear = self.enabled && self.clearable && !self.value.is_empty();
        let clear_side = input_mode::target(ui.ctx(), 20.0);
        let right_room = if clear {
            (clear_side + 8.0).max(if filled { 28.0 } else { 30.0 })
        } else if filled {
            8.0
        } else {
            10.0
        };
        let edit_rect = Rect::from_min_max(
            Pos2::new(left, rect.min.y),
            Pos2::new(rect.max.x - right_room, rect.max.y),
        );
        // `place`, not `put`: the field's own space is already taken, and what follows it in a
        // row starts after its box, not after its text.
        let field = ui.place(
            edit_rect,
            egui::TextEdit::singleline(self.value)
                .id_salt(self.id)
                .hint_text(self.hint)
                .password(self.password)
                .interactive(self.enabled)
                .char_limit(self.char_limit)
                .text_color_opt((!self.enabled).then_some(p.text_secondary))
                .frame(Frame::NONE)
                .margin(egui::Margin::ZERO)
                .min_size(edit_rect.size())
                .align(Align2::LEFT_CENTER)
                .font(theme::regular(font_size))
                .desired_width(edit_rect.width()),
        );
        keyboard::set(&field, self.kind);
        if self.autofocus && came_on_screen(ui.ctx(), field.id) {
            field.request_focus();
        }
        if self.submits && entered(ui, &field) {
            let pass = ui.ctx().cumulative_pass_nr();
            ui.ctx().data_mut(|d| d.insert_temp(submitted_id(), pass));
        }
        // Also while it is scrolled out of view, when egui says nothing about it.
        let name = if self.name.is_empty() {
            self.hint
        } else {
            self.name
        };
        if !name.is_empty() {
            ui.ctx()
                .accesskit_node_builder(field.id, |node| node.set_label(name));
        }
        let corner = if filled {
            radius::CONTROL
        } else {
            radius::SMALL
        };
        focus_ring_box(ui, &field, rect, CornerRadius::same(corner));
        if clear {
            let x_center = rect.max.x
                - if clear_side > 20.0 {
                    clear_side / 2.0
                } else {
                    16.0
                };
            let x_rect = Rect::from_center_size(
                Pos2::new(x_center, rect.center().y),
                vec2(clear_side, clear_side),
            );
            let response = ui
                .interact(
                    x_rect,
                    ui.scope_id().with((self.id, "clear")),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(t("chats.clear"));
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, t("chats.clear")));
            crate::components::focus_ring(ui, &response, x_rect, radius::SMALL, p.primary);
            ui.painter().text(
                x_rect.center(),
                Align2::CENTER_CENTER,
                icons::X,
                FontId::proportional(size::ICON_SMALL),
                if response.hovered() {
                    p.text
                } else {
                    p.text_secondary
                },
            );
            if response.clicked() {
                self.value.clear();
            }
        }
        field
    }
}

/// Whether Enter ended the typing in `field`.
pub(crate) fn entered(ui: &Ui, field: &Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

fn submitted_id() -> egui::Id {
    egui::Id::unique("zalor-field-submitted")
}

/// Whether a field that [`TextField::submits`] was entered in this pass; asked only once.
pub(super) fn take_submit(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.remove_temp::<u64>(submitted_id())) == Some(pass)
}

/// True in the first pass of a run of passes that draw `id`.
fn came_on_screen(ctx: &egui::Context, id: egui::Id) -> bool {
    let pass = ctx.cumulative_pass_nr();
    let key = id.with("zalor-drawn");
    let last = ctx.data_mut(|d| {
        let last = d.get_temp::<u64>(key);
        d.insert_temp(key, pass);
        last
    });
    last.is_none_or(|last| last + 1 < pass)
}

/// The ring around a field's box while `field`, the text edit in it, has the keyboard.
pub(super) fn focus_ring_box(ui: &Ui, field: &Response, rect: Rect, corner: CornerRadius) {
    let p = theme::palette(ui);
    crate::components::focus_ring(ui, field, rect, corner, p.primary);
}

fn paint_background(ui: &Ui, rect: Rect, filled: bool) {
    let p = theme::palette(ui);
    let dark = ui.visuals().dark_mode;
    if filled {
        let fill = if dark { p.input_bg } else { LIGHT_FILL };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius::CONTROL), fill);
    } else {
        ui.painter().rect(
            rect,
            CornerRadius::same(radius::SMALL),
            p.surface,
            egui::Stroke::new(1.0, if dark { p.divider } else { LIGHT_FILL }),
            egui::StrokeKind::Inside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_field_asks_for_the_search_keyboard() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let (mut name, mut query) = (String::new(), String::new());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let plain = TextField::new("name", &mut name).show(ui);
            let search = TextField::search("q", &mut query).show(ui);
            assert_eq!(keyboard::of(ui.ctx(), plain.id), Kind::Text);
            assert_eq!(keyboard::of(ui.ctx(), search.id), Kind::Search);
        });
        output.textures_delta.clear();
    }
}
