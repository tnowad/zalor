//! The card for data that names no owner: kept on this computer, shown to nobody, until the user
//! says it is the signed-in account's.

use egui::{RichText, Ui};

use crate::components::button::Button;
use crate::components::section::card as section_card;
use crate::i18n::t;
use crate::theme;
use crate::tokens::text;

/// What the card says.
#[derive(Clone, Copy)]
pub(crate) struct Words<'a> {
    pub title: &'a str,
    pub hint: &'a str,
    /// Asked before the data is taken.
    pub confirm: &'a str,
}

/// Returns true when the user has confirmed. `asking` holds that the question is up.
pub(crate) fn card(ui: &mut Ui, asking: &mut bool, enabled: bool, words: Words<'_>) -> bool {
    let p = theme::palette(ui);
    let mut taken = false;
    section_card(ui, words.title, |ui| {
        ui.add(
            egui::Label::new(
                RichText::new(words.hint)
                    .font(theme::regular(text::CAPTION))
                    .color(p.text_secondary),
            )
            .wrap(),
        );
        if *asking {
            ui.label(RichText::new(words.confirm).color(p.warn));
            ui.horizontal_wrapped(|ui| {
                if Button::primary(t("backup.unowned_yes"))
                    .enabled(enabled)
                    .show(ui)
                    .clicked()
                {
                    *asking = false;
                    taken = true;
                }
                if Button::secondary(t("common.cancel")).show(ui).clicked() {
                    *asking = false;
                }
            });
        } else if Button::secondary(t("backup.unowned_add"))
            .enabled(enabled)
            .show(ui)
            .clicked()
        {
            *asking = true;
        }
    });
    taken
}
