//! A centred spinner, for content that is on its way.

use egui::{RichText, Ui};

use crate::theme;
use crate::tokens::{space, text};

/// A spinner with an optional line under it. For work a button started, use the dialog footer's
/// `busy` instead.
pub fn show(ui: &mut Ui, message: Option<&str>) {
    spaced(ui, message, space::XXL);
}

/// [`show`] inside a section of a panel, which has little room.
pub fn compact(ui: &mut Ui, message: Option<&str>) {
    spaced(ui, message, space::S);
}

fn spaced(ui: &mut Ui, message: Option<&str>, around: f32) {
    let p = theme::palette(ui);
    ui.add_space(around);
    ui.vertical_centered(|ui| {
        // A spinner redraws the whole window for as long as it turns.
        if crate::look::reduced_motion(ui.ctx()) {
            ui.label(RichText::new("\u{2026}").color(p.text_secondary));
        } else {
            ui.spinner();
        }
        if let Some(message) = message {
            ui.add_space(space::M);
            ui.label(
                RichText::new(message)
                    .font(theme::regular(text::BODY))
                    .color(p.text_secondary),
            );
        }
    });
    ui.add_space(around);
}
