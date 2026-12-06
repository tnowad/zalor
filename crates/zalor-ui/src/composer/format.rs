//! The format bar ("Định dạng tin nhắn"), in the official order (docs/re/rich-text.md §2):
//! bold, italic, underline, strikethrough | colour, size, clear | bullets, numbering, indent,
//! outdent | undo, redo.

use crate::i18n::t;
use std::ops::Range;

use egui::{Color32, Ui, vec2};

use super::draft::{
    COLORS, Draft, ListKind, SIZE_DEFAULT, SIZE_LARGE, SIZE_SMALL, SIZE_XLARGE, Toggle,
};
use super::icons;
use crate::widgets::icon_button;

const BUTTON: f32 = 28.0;

/// The official sizes, largest first, as the size menu lists them.
pub const SIZES: [(u8, &str); 4] = [
    (SIZE_XLARGE, "composer.fmt_xl"),
    (SIZE_LARGE, "composer.fmt_l"),
    (SIZE_DEFAULT, "composer.fmt_m"),
    (SIZE_SMALL, "composer.fmt_s"),
];

/// Draws the bar for `sel` (characters) of `draft`. Returns whether the draft changed (the
/// composer then gives the input its focus back).
#[allow(clippy::too_many_lines)] // the bar, button by button, in the official order
pub fn bar(ui: &mut Ui, draft: &mut Draft, sel: &Range<usize>) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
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
            if icon_button(ui, icon, BUTTON, hint, true, on).clicked() {
                draft.toggle(sel.clone(), what);
                changed = true;
            }
        }
        separator(ui);
        let current = draft.style_at(sel);
        let color_button = icon_button(
            ui,
            icons::TEXT_A_UNDERLINE,
            BUTTON,
            t("composer.fmt_colour"),
            true,
            current.color.is_some(),
        );
        egui::Popup::menu(&color_button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                ui.horizontal(|ui| {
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
        let size_button = icon_button(
            ui,
            icons::TEXT_T,
            BUTTON,
            t("composer.fmt_size"),
            true,
            current.size.is_some(),
        );
        egui::Popup::menu(&size_button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                let now = current.size.unwrap_or(SIZE_DEFAULT);
                for (px, name) in SIZES {
                    let text = egui::RichText::new(t(name)).size(f32::from(px));
                    if ui.selectable_label(now == px, text).clicked() {
                        draft.set_size(sel.clone(), px);
                        changed = true;
                    }
                }
            });
        if icon_button(
            ui,
            icons::ERASER,
            BUTTON,
            t("composer.fmt_clear"),
            true,
            false,
        )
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
            if icon_button(ui, icon, BUTTON, hint, true, list == Some(kind)).clicked() {
                draft.toggle_list(sel, kind);
                changed = true;
            }
        }
        if icon_button(
            ui,
            icons::TEXT_INDENT,
            BUTTON,
            t("composer.fmt_indent"),
            true,
            false,
        )
        .clicked()
        {
            draft.indent(sel, 1);
            changed = true;
        }
        if icon_button(
            ui,
            icons::TEXT_OUTDENT,
            BUTTON,
            t("composer.fmt_outdent"),
            true,
            false,
        )
        .clicked()
        {
            draft.indent(sel, -1);
            changed = true;
        }
        separator(ui);
        if icon_button(
            ui,
            icons::ARROW_U_UP_LEFT,
            BUTTON,
            t("composer.fmt_undo"),
            draft.can_undo(),
            false,
        )
        .clicked()
        {
            changed |= draft.undo();
        }
        if icon_button(
            ui,
            icons::ARROW_U_UP_RIGHT,
            BUTTON,
            t("composer.fmt_redo"),
            draft.can_redo(),
            false,
        )
        .clicked()
        {
            changed |= draft.redo();
        }
    });
    changed
}

fn separator(ui: &mut Ui) {
    let p = crate::theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, BUTTON), egui::Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range().shrink(6.0),
        egui::Stroke::new(1.0, p.divider),
    );
}

/// The default text colour (PC `#050a19`).
const BLACK: Color32 = Color32::from_rgb(0x05, 0x0a, 0x19);

fn swatch(ui: &mut Ui, rgb: Option<u32>, name: &str, selected: bool) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::click());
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
