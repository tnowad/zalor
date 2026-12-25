//! A link from outside the app (another app, a web page, a command line) that would make zalor
//! ask Zalo about someone: it says so first and waits for a yes. A group link needs no question
//! here, as its dialog only fills the field and looks up when told to.

use std::collections::VecDeque;

use egui::Context;

use crate::components::dialog::{Choice, ConfirmDialog};
use crate::i18n::{t, tf};

/// The most questions held; further links are dropped.
const MAX: usize = 4;

/// The numbers and usernames that links asked to look up, first come first asked.
#[derive(Default)]
pub(super) struct LinkAsk(VecDeque<String>);

impl LinkAsk {
    pub(super) fn push(&mut self, who: String) {
        if self.0.len() < MAX && !self.0.contains(&who) {
            self.0.push_back(who);
        }
    }

    /// Draws the question about the first one; returns it once confirmed.
    pub(super) fn show(&mut self, ctx: &Context) -> Option<String> {
        let who = self.0.front()?;
        let (choice, ()) =
            ConfirmDialog::new("zalor-link-ask", t("linkask.title"), t("linkask.confirm"))
                .width(360.0)
                .show(ctx, |ui| {
                    ui.label(tf("linkask.body", &[("who", who)]));
                });
        match choice? {
            Choice::Confirm => self.0.pop_front(),
            Choice::Cancel => {
                self.0.pop_front();
                None
            }
        }
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_link_question_fits() {
        let mut ask = LinkAsk::default();
        ask.push("a.site.with.a.rather.long.name.example".into());
        fits_a_finger("zalor-link-ask", |ui| {
            ask.show(ui.ctx());
        });
    }
}
