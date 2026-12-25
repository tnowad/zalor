//! The format bar ("Định dạng tin nhắn"), in the official order (docs/re/rich-text.md §2):
//! bold, italic, underline, strikethrough | colour, size, clear | bullets, numbering, indent,
//! outdent | undo, redo.

use crate::i18n::t;
use crate::tokens::space;
use std::ops::Range;

use egui::{Color32, Ui, vec2};

use super::draft::{
    COLORS, Draft, ListKind, SIZE_DEFAULT, SIZE_LARGE, SIZE_SMALL, SIZE_XLARGE, Toggle,
};
use super::icons;
use crate::components::icon_button::IconButton;
use crate::components::menu_body;
use crate::components::radio::Radio;
use crate::input_mode;

const BUTTON: f32 = 28.0;
const SWATCH: f32 = 24.0;

/// The official sizes, largest first, as the size menu lists them.
pub const SIZES: [(u8, &str); 4] = [
    (SIZE_XLARGE, "composer.fmt_xl"),
    (SIZE_LARGE, "composer.fmt_l"),
    (SIZE_DEFAULT, "composer.fmt_m"),
    (SIZE_SMALL, "composer.fmt_s"),
];

/// Draws the bar for `sel` (characters) of `draft`. Returns whether the draft changed (the
/// composer then gives the input its focus back).
pub fn bar(ui: &mut Ui, draft: &mut Draft, sel: &Range<usize>) -> bool {
    let mut changed = false;
    // Under a finger the buttons are 44 points: one row that scrolls, so the bar does not take
    // the message log's room.
    if input_mode::is_touch(ui.ctx()) {
        let scrolled = egui::ScrollArea::horizontal()
            .id_salt("zalor-format-bar")
            .show(ui, |ui| {
                ui.horizontal(|ui| changed = buttons(ui, draft, sel));
            });
        crate::components::scroll::finger_scroll(ui, &scrolled);
    } else {
        ui.horizontal_wrapped(|ui| changed = buttons(ui, draft, sel));
    }
    changed
}

/// [`bar`] with every button in view, on as many lines as it takes: for a window of its own.
pub fn bar_wrapped(ui: &mut Ui, draft: &mut Draft, sel: &Range<usize>) -> bool {
    ui.horizontal_wrapped(|ui| buttons(ui, draft, sel)).inner
}

#[allow(clippy::too_many_lines)] // the bar, button by button, in the official order
fn buttons(ui: &mut Ui, draft: &mut Draft, sel: &Range<usize>) -> bool {
    let mut changed = false;
    ui.spacing_mut().item_spacing = vec2(space::XXS, space::XXS);
    {
        for (what, icon, hint) in [
            (Toggle::Bold, icons::TEXT_B, t("composer.fmt_bold")),
            (Toggle::Italic, icons::TEXT_ITALIC, t("composer.fmt_italic")),
            (
                Toggle::Underline,
                icons::TEXT_UNDERLINE,
                t("composer.fmt_underline"),
            ),
            (
                Toggle::Strike,
                icons::TEXT_STRIKETHROUGH,
                t("composer.fmt_strike"),
            ),
        ] {
            let on = draft.is_on(sel.clone(), what);
            if IconButton::new(icon, hint)
                .size(BUTTON)
                .active(on)
                .show(ui)
                .clicked()
            {
                draft.toggle(sel.clone(), what);
                changed = true;
            }
        }
        separator(ui);
        let current = draft.style_at(sel);
        let color_button = IconButton::new(icons::TEXT_A_UNDERLINE, t("composer.fmt_colour"))
            .size(BUTTON)
            .active(current.color.is_some())
            .show(ui);
        egui::Popup::menu(&color_button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                // Four swatches a line under a finger: all of them in one would not fit a phone.
                if input_mode::is_touch(ui.ctx()) {
                    ui.set_max_width(4.0 * (input_mode::target(ui.ctx(), SWATCH) + 4.0));
                }
                ui.horizontal_wrapped(|ui| {
                    for (rgb, name) in COLORS {
                        if swatch(ui, Some(rgb), t(name), current.color == Some(rgb)).clicked() {
                            draft.set_color(sel.clone(), Some(rgb));
                            changed = true;
                        }
                    }
                    if swatch(ui, None, t("composer.fmt_black"), current.color.is_none()).clicked()
                    {
                        draft.set_color(sel.clone(), None);
                        changed = true;
                    }
                });
            });
        let size_button = IconButton::new(icons::TEXT_T, t("composer.fmt_size"))
            .size(BUTTON)
            .active(current.size.is_some())
            .show(ui);
        egui::Popup::menu(&size_button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                menu_body(ui, |ui| {
                    let now = current.size.unwrap_or(SIZE_DEFAULT);
                    for (px, name) in SIZES {
                        let id = egui::Id::unique(("zalor-format-size", px));
                        let choice = Radio::new(id, now == px, t(name)).text_size(f32::from(px));
                        if choice.show(ui).clicked() {
                            draft.set_size(sel.clone(), px);
                            changed = true;
                        }
                    }
                });
            });
        if IconButton::new(icons::ERASER, t("composer.fmt_clear"))
            .size(BUTTON)
            .show(ui)
            .clicked()
        {
            draft.clear_format(sel.clone());
            changed = true;
        }
        separator(ui);
        let list = draft.list_of(sel);
        for (kind, icon, hint) in [
            (
                ListKind::Bullet,
                icons::LIST_BULLETS,
                t("composer.fmt_bullets"),
            ),
            (
                ListKind::Numbered,
                icons::LIST_NUMBERS,
                t("composer.fmt_numbers"),
            ),
        ] {
            if IconButton::new(icon, hint)
                .size(BUTTON)
                .active(list == Some(kind))
                .show(ui)
                .clicked()
            {
                draft.toggle_list(sel, kind);
                changed = true;
            }
        }
        if IconButton::new(icons::TEXT_INDENT, t("composer.fmt_indent"))
            .size(BUTTON)
            .show(ui)
            .clicked()
        {
            draft.indent(sel, 1);
            changed = true;
        }
        if IconButton::new(icons::TEXT_OUTDENT, t("composer.fmt_outdent"))
            .size(BUTTON)
            .show(ui)
            .clicked()
        {
            draft.indent(sel, -1);
            changed = true;
        }
        separator(ui);
        if IconButton::new(icons::ARROW_U_UP_LEFT, t("composer.fmt_undo"))
            .size(BUTTON)
            .enabled(draft.can_undo())
            .show(ui)
            .clicked()
        {
            changed |= draft.undo();
        }
        if IconButton::new(icons::ARROW_U_UP_RIGHT, t("composer.fmt_redo"))
            .size(BUTTON)
            .enabled(draft.can_redo())
            .show(ui)
            .clicked()
        {
            changed |= draft.redo();
        }
    }
    changed
}

fn separator(ui: &mut Ui) {
    let p = crate::theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(
        vec2(9.0, input_mode::target(ui.ctx(), BUTTON)),
        egui::Sense::hover(),
    );
    ui.painter().vline(
        rect.center().x,
        rect.y_range().shrink(6.0),
        egui::Stroke::new(1.0, p.divider),
    );
}

/// The default text colour (PC `#050a19`).
const BLACK: Color32 = Color32::from_rgb(0x05, 0x0a, 0x19);

fn swatch(ui: &mut Ui, rgb: Option<u32>, name: &str, selected: bool) -> egui::Response {
    let side = input_mode::target(ui.ctx(), SWATCH);
    let (rect, r) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
    let color = rgb.map_or(BLACK, |c| {
        let [_, r, g, b] = c.to_be_bytes();
        Color32::from_rgb(r, g, b)
    });
    ui.painter().circle_filled(rect.center(), 9.0, color);
    if selected || r.hovered() {
        ui.painter().circle_stroke(
            rect.center(),
            11.0,
            egui::Stroke::new(1.5, crate::theme::palette(ui).primary),
        );
    }
    r.on_hover_text(name)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menus_of_the_format_bar_fit() {
        let menus = crate::menu_check::menus_fit("format bar", 2, || {
            let mut draft = Draft::default();
            move |ui: &mut Ui| {
                bar(ui, &mut draft, &(0..0));
            }
        });
        crate::menu_check::assert_opens(&menus, "Extra large");
        crate::menu_check::assert_opens(&menus, "Yellow");
    }
}
