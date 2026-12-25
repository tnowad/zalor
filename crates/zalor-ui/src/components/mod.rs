//! Shared building blocks of the screens; docs/ui-components.md says which to use when.
//! Sizes come from [`crate::tokens`], colours from [`crate::theme::Palette`], and every
//! interactive one grows to a 44 pt target in touch mode ([`crate::input_mode`]).

pub mod badge;
pub mod button;
pub mod checkbox;
pub mod claim;
pub mod dialog;
pub mod dropdown;
pub mod empty_state;
pub mod icon_button;
pub mod list_row;
pub mod loading;
pub mod radio;
pub mod scroll;
pub mod section;
pub mod switch;
pub mod tabs;
pub mod text_area;
pub mod text_field;
pub mod toast;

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

/// egui's own buttons, menu items and checkboxes in `ui` grow to a finger target in touch mode.
pub(crate) fn touch_rows(ui: &mut egui::Ui) {
    let height = crate::input_mode::target(ui.ctx(), ui.spacing().interact_size.y);
    ui.spacing_mut().interact_size.y = height;
}

/// The body of a popup or context menu: finger-sized items, scrolling in a window shorter than
/// the list.
pub(crate) fn menu_body<T>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> T) -> T {
    touch_rows(ui);
    let room = ui.ctx().content_rect().height() - 2.0 * crate::tokens::space::XL;
    // A popup starts with room for 400 points only, whatever the window has.
    ui.set_max_height(room);
    let scrolled = egui::ScrollArea::vertical()
        .max_height(room)
        .show(ui, |ui| {
            touch_rows(ui);
            body(ui)
        });
    scroll::finger_scroll(ui, &scrolled);
    scrolled.inner
}

/// A widget at `rect` inside room a painted layout already set aside: the cursor stays put.
pub(crate) fn place(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    widget: impl egui::Widget,
) -> egui::Response {
    ui.new_child(egui::UiBuilder::new().max_rect(rect))
        .add(widget)
}

#[cfg(test)]
pub(crate) mod main_actions;
#[cfg(test)]
mod tests;
