//! Cards and the titles above and inside them.

use egui::{Align, CornerRadius, Frame, Layout, Margin, RichText, Ui};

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

/// The least room the words of a [`setting`] keep beside its control.
const SETTING_TEXT: f32 = 160.0;

/// A settings line: `label` and `hint` (both wrap) with a control at the right, or under them
/// where the line is too narrow for both. `control_width` is about what the control takes.
pub fn setting<T>(
    ui: &mut Ui,
    label: &str,
    hint: Option<&str>,
    control_width: f32,
    control: impl FnOnce(&mut Ui) -> T,
) -> T {
    let p = theme::palette(ui);
    let words = |ui: &mut Ui| {
        ui.add(egui::Label::new(RichText::new(label).color(p.text)).wrap());
        if let Some(hint) = hint {
            let hint = RichText::new(hint)
                .font(theme::regular(text::CAPTION))
                .color(p.text_secondary);
            ui.add(egui::Label::new(hint).wrap());
        }
    };
    let width = ui.available_width();
    if width - control_width - space::L < SETTING_TEXT {
        words(ui);
        return ui.horizontal_wrapped(control).inner;
    }
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(width - control_width - space::L);
            words(ui);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control)
            .inner
    })
    .inner
}

/// A surface card of rows with its title above (settings pages). It takes the width that is
/// left.
pub fn card<T>(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui) -> T) -> T {
    let p = theme::palette(ui);
    let heading = ui.label(
        RichText::new(title)
            .font(theme::semibold(text::SUBTITLE))
            .color(p.text),
    );
    crate::settings_search::scroll_here(ui.ctx(), title, &heading);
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
