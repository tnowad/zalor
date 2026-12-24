//! Shared building blocks of the screens; docs/ui-components.md says which to use when.
//! Sizes come from [`crate::tokens`], colours from [`crate::theme::Palette`], and every
//! interactive one grows to a 44 pt target in touch mode ([`crate::input_mode`]).

#![allow(dead_code, reason = "screens move to the components one by one")]

pub mod badge;
pub mod button;
pub mod checkbox;
pub mod dialog;
pub mod dropdown;
pub mod empty_state;
pub mod icon_button;
pub mod list_row;
pub mod loading;
pub mod radio;
pub mod section;
pub mod switch;
pub mod tabs;
pub mod text_field;
pub mod toast;

/// Makes egui's own widgets in `ui` (menu entries, checkboxes, combo boxes, chips) at least a
/// finger target tall in touch mode, where there is no component for them.
pub(crate) fn finger_sized(ui: &mut egui::Ui) {
    let height = crate::input_mode::target(ui.ctx(), ui.spacing().interact_size.y);
    ui.spacing_mut().interact_size.y = height;
}

/// The keyboard-focus outline of a hand-painted control (egui's own widgets draw theirs).
pub(crate) fn focus_ring(
    ui: &egui::Ui,
    response: &egui::Response,
    rect: egui::Rect,
    corner: impl Into<egui::CornerRadius>,
    color: egui::Color32,
) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            corner,
            egui::Stroke::new(2.0, color),
            egui::StrokeKind::Inside,
        );
    }
}

#[cfg(test)]
mod tests;
