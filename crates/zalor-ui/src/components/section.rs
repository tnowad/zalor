//! Cards and the titles above and inside them.

use egui::{CornerRadius, Frame, Margin, RichText, Ui};

use crate::theme;
use crate::tokens::{radius, space, text};

/// A title inside a card or above a list: "Requests received (2)".
pub fn title(ui: &mut Ui, title: &str) {
    let p = theme::palette(ui);
    ui.add_space(space::M);
    ui.label(
        RichText::new(title)
            .font(theme::semibold(text::BODY))
            .color(p.text),
    );
}

/// A title with actions at the right.
pub fn header<T>(ui: &mut Ui, title: &str, actions: impl FnOnce(&mut Ui) -> T) -> T {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // The actions first: a long title is cut short of them.
            let inner = actions(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .font(theme::semibold(text::SUBTITLE))
                            .color(p.text),
                    )
                    .truncate(),
                );
            });
            inner
        })
        .inner
    })
    .inner
}

/// A surface card of rows with its title above (settings pages). It takes the width that is
/// left.
pub fn card<T>(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui) -> T) -> T {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(title)
            .font(theme::semibold(text::SUBTITLE))
            .color(p.text),
    );
    ui.add_space(5.0);
    let inner = Frame::new()
        .fill(p.surface)
        .corner_radius(CornerRadius::same(radius::CONTROL))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner;
    ui.add_space(space::M);
    inner
}

/// The card a page's list sits in: fills the room that is left.
pub fn page_card<T>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> T) -> T {
    let p = theme::palette(ui);
    Frame::new()
        .fill(p.surface)
        .corner_radius(CornerRadius::same(radius::CARD))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(ui.available_height());
            body(ui)
        })
        .inner
}
