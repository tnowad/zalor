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
#[cfg(any(test, debug_assertions))]
pub(crate) mod gallery;
pub mod icon_button;
pub mod list_row;
pub mod loading;
pub mod menu;
pub mod note;
pub mod radio;
pub(crate) mod row_swipe;
pub mod scroll;
pub mod section;
pub mod switch;
pub mod tabs;
pub mod text_area;
pub mod text_field;
pub mod toast;
pub mod when_field;

/// Names a hand-painted button for screen readers. `name` is only asked for when one listens.
pub(crate) fn named(response: &egui::Response, name: impl Fn() -> String) {
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), name()));
}

/// [`named`] for one of several that can be chosen or ticked.
pub(crate) fn named_choice(response: &egui::Response, chosen: bool, name: impl Fn() -> String) {
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, response.enabled(), chosen, name())
    });
}

/// Puts words that are painted by hand into the accessibility tree, at `rect`. Not a stop for
/// the keyboard.
pub(crate) fn say(ui: &egui::Ui, id: egui::Id, rect: egui::Rect, words: impl Fn() -> String) {
    let response = ui.interact(rect, id, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, words()));
}

/// Scrolls to what the keyboard moved to, with some of what comes before and after it, so that
/// an arrow has somewhere to go on to (lists draw only what is in view).
pub(crate) fn reveal(ui: &egui::Ui, response: &egui::Response) {
    let around = response.rect.height().min(72.0);
    // At once: the message log holds its place every frame, which would undo a glide.
    ui.scroll_to_rect_animation(
        response.rect.expand2(egui::vec2(0.0, around)),
        None,
        egui::style::ScrollAnimation::none(),
    );
}

/// The keyboard-focus outline of a hand-painted control (egui's own widgets draw theirs).
pub(crate) fn focus_ring(
    ui: &egui::Ui,
    response: &egui::Response,
    rect: egui::Rect,
    corner: impl Into<egui::CornerRadius>,
    color: egui::Color32,
) {
    // Reached from the keyboard below or above what is in view: brought into it.
    if crate::focus_keys::arrived(ui.ctx(), response.id) {
        reveal(ui, response);
    }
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
    // Enlarged words in a narrow window: an entry takes two lines before it is cut off.
    let width = ui.ctx().content_rect().width() - 2.0 * crate::tokens::space::XL;
    if crate::theme::text_scale() > 1.3 && width < 480.0 {
        ui.set_max_width(width);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
    }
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
