//! A centred spinner, for content that is on its way.

use egui::{RichText, Ui};

use crate::theme;
use crate::tokens::{space, text};

/// A spinner with an optional line under it. For work a button started, use the dialog footer's
/// `busy` instead.
pub fn show(ui: &mut Ui, message: Option<&str>) {
    let p = theme::palette(ui);
    ui.add_space(space::XXL);
    ui.vertical_centered(|ui| {
        ui.spinner();
        if let Some(message) = message {
            ui.add_space(space::M);
            ui.label(
                RichText::new(message)
                    .font(theme::regular(text::BODY))
                    .color(p.text_secondary),
            );
        }
    });
    ui.add_space(space::XXL);
}
