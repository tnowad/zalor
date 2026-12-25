//! "Go to date": a day to scroll a chat to.

use egui::Context;
use zalor_model::Timestamp;

use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::search_filter_ui::{day_start, parse_date};

/// What the dialog asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateChoice {
    Close,
    /// Scroll to the first message from this time on.
    Go(Timestamp),
}

#[derive(Default)]
pub struct DateJump {
    text: String,
    error: Option<&'static str>,
}

impl DateJump {
    /// This device has nothing to show for the day.
    pub fn nothing_found(&mut self) {
        self.error = Some("chat.date_none");
    }

    pub fn show(&mut self, ctx: &Context) -> Option<DateChoice> {
        let (choice, ()) =
            ConfirmDialog::new("zalor-date-jump", t("chat.date_go"), t("chat.date_show"))
                .enabled(!self.text.trim().is_empty())
                .show(ctx, |ui| {
                    let field = TextField::new("date-jump", &mut self.text)
                        .autofocus()
                        .submits()
                        .hint(t("chat.date_go_hint"))
                        .kind(crate::keyboard::Kind::Date)
                        .show(ui);
                    if field.changed() {
                        self.error = None;
                    }
                    if let Some(error) = self.error {
                        crate::components::note::error(ui, t(error));
                    }
                });
        match choice {
            Some(Choice::Cancel) => return Some(DateChoice::Close),
            Some(Choice::Confirm) => {}
            None => return None,
        }
        let at = parse_date(&self.text).and_then(day_start);
        if at.is_none() {
            self.error = Some("search.bad_date");
        }
        at.map(DateChoice::Go)
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_date_jump_fits() {
        let mut jump = DateJump::default();
        fits_a_finger("zalor-date-jump", |ui| {
            jump.show(ui.ctx());
        });
    }
}
