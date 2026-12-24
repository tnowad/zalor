//! The confirmations of the selection mode's Recall and Delete (the original's
//! `ConfirmManagerV2` with `STR_RECALL_SELECTED_MSG` / `STR_DELTE_SELECTED_MSG`: a message, a
//! danger button and "No"), and the localized texts of the recall refusals.

use egui::{Align, Context, Layout, RichText, Ui};
use zalor_model::recall::{self, RecallRefusal};

use crate::i18n::{self, Lang, t, tf};
use crate::{modal, theme};

/// What the dialog is asking about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    /// Recall these rows for everyone.
    Recall(Vec<u64>),
    /// Delete these rows for this account only.
    DeleteForMe(Vec<u64>),
    /// Delete another member's message for everyone (group admin).
    DeleteForAll(u64),
}

/// How the user answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes(Confirm),
    No,
}

impl Confirm {
    fn texts(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Recall(_) => ("recall.confirm", "recall.menu", "recall.menu"),
            Self::DeleteForAll(_) => (
                "recall.delete_all_confirm",
                "recall.delete_all",
                "recall.delete_all",
            ),
            Self::DeleteForMe(_) => (
                "recall.delete_confirm",
                "recall.delete_me_only",
                "common.delete",
            ),
        }
    }

    /// Shows the dialog; `Some` once the user answered or closed it.
    pub fn show(&self, ctx: &Context) -> Option<Answer> {
        let (message, ok, title) = self.texts();
        let (picked, closed) =
            modal::show(ctx, "zalor-multi-confirm", t(title), 380.0, true, |ui| {
                Self::body(ui, message, ok)
            });
        match picked {
            Some(true) => Some(Answer::Yes(self.clone())),
            Some(false) => Some(Answer::No),
            None => closed.then_some(Answer::No),
        }
    }

    fn body(ui: &mut Ui, message: &'static str, ok: &'static str) -> Option<bool> {
        let p = theme::palette(ui);
        let mut picked = None;
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.add(egui::Label::new(t(message)).wrap());
        });
        ui.add_space(12.0);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 40.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.add_space(16.0);
                let button =
                    egui::Button::new(RichText::new(t(ok)).color(p.on_primary)).fill(p.badge);
                if ui.add(button).clicked() {
                    picked = Some(true);
                }
                if ui.button(t("recall.no")).clicked() {
                    picked = Some(false);
                }
            },
        );
        picked
    }
}

/// The text of a refused recall (`STR_RECALL_MSG_TOAST_EXPIRED_TIME`,
/// `STR_NOT_RECALL_MULTIPLE_MSG`), or `None` when the action is just unavailable.
pub fn refusal_text(refusal: RecallRefusal) -> Option<String> {
    match refusal {
        RecallRefusal::Expired => Some(tf(
            "recall.expired",
            &[(
                "t",
                &recall::window_text(recall::RECALL_MAX_MS / 1000, i18n::language() == Lang::Vi),
            )],
        )),
        RecallRefusal::TooMany => Some(tf(
            "recall.too_many",
            &[("n", &recall::MAX_PER_RECALL.to_string())],
        )),
        RecallRefusal::Unavailable => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::with_lang;

    #[test]
    fn refusals_read_in_both_languages() {
        with_lang(Lang::En, || {
            assert_eq!(
                refusal_text(RecallRefusal::Expired).unwrap(),
                "You cannot recall message after 24 hours"
            );
            assert_eq!(
                refusal_text(RecallRefusal::TooMany).unwrap(),
                "You cannot recall more than 50 items at a time"
            );
        });
        with_lang(Lang::Vi, || {
            assert_eq!(
                refusal_text(RecallRefusal::Expired).unwrap(),
                "Bạn chỉ có thể thu hồi tin nhắn trong vòng 24 giờ"
            );
        });
        assert!(refusal_text(RecallRefusal::Unavailable).is_none());
    }
}
