//! One entry of a popup or context menu: an icon, the words, and the error colour for what takes
//! something away. Draw them inside [`super::menu_body`].

use egui::{AtomExt as _, Response, RichText, Ui};

use crate::theme;

/// An entry `label` with `icon` in front of it.
pub(crate) fn entry(ui: &mut Ui, icon: &str, label: &str) -> Response {
    show(ui, icon, label, false)
}

/// [`entry`] for what deletes, leaves, removes or reports: drawn in the error colour. Put these
/// last, after a separator.
pub(crate) fn danger(ui: &mut Ui, icon: &str, label: &str) -> Response {
    show(ui, icon, label, true)
}

fn show(ui: &mut Ui, icon: &str, label: &str, danger: bool) -> Response {
    let colored = |words: &str| {
        let words = RichText::new(words);
        if danger {
            words.color(theme::palette(ui).error)
        } else {
            words
        }
    };
    // The words are what takes a second line where the menu wraps, not the icon.
    let response = ui.button((colored(icon), colored(label).atom_shrink(true)));
    // The icon is a glyph: a screen reader is told the words alone.
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), label));
    response
}

/// An entry that opens `body` beside it.
pub(crate) fn submenu(ui: &mut Ui, icon: &str, label: &str, body: impl FnOnce(&mut Ui)) {
    let response = ui.menu_button((icon, label), body).response;
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), label));
}

/// [`entry`] that may be off: `why` says so on hover.
pub(crate) fn entry_if(ui: &mut Ui, allowed: bool, icon: &str, label: &str, why: &str) -> Response {
    ui.add_enabled_ui(allowed, |ui| entry(ui, icon, label))
        .inner
        .on_disabled_hover_text(why)
}

/// [`entry`] for something that is on or off; `on` marks it.
pub(crate) fn toggle(ui: &mut Ui, on: bool, icon: &str, label: &str) -> Response {
    let button = egui::Button::new((RichText::new(icon), RichText::new(label).atom_shrink(true)))
        .selected(on);
    let response = ui.add(button);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, response.enabled(), on, label)
    });
    response
}
