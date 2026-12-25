//! What earlier versions saved on this computer without noting whose it is: no account sees or
//! uses it. The signed-in account is asked once, in one question, about what it could take back;
//! only masked details are shown. Settings > Data & storage keeps it in reach: take it back after
//! all, or delete it.

use egui::{Context, RichText, Ui};

use crate::account_prefs::AccountPrefs;
use crate::attach::store::SavedAccount;
use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog, Footer};
use crate::components::section;
use crate::i18n::{t, tf};
use crate::{modal, theme};

/// What waits for an owner, as far as it may be shown.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Ownerless {
    /// Bank name and last digits of each saved bank account.
    banks: Vec<String>,
    favorites: usize,
    callers: usize,
    exceptions: usize,
    mutes: usize,
    translate: usize,
    /// Imported messages (claimed on their own card, under Export & sync).
    history: bool,
}

/// The bank and at most the last four digits, never more than half of the number.
fn masked(account: &SavedAccount) -> String {
    let digits: Vec<char> = account.account_number.chars().collect();
    let shown = (digits.len() / 2).min(4);
    let tail: String = digits[digits.len() - shown..].iter().collect();
    format!("{} \u{2022}\u{2022}{tail}", account.bank_name)
}

impl Ownerless {
    pub(crate) fn of(prefs: Option<&AccountPrefs>, banks: &[SavedAccount], history: bool) -> Self {
        let mut found = Self {
            banks: banks.iter().map(masked).collect(),
            history,
            ..Self::default()
        };
        if let Some(prefs) = prefs {
            found.favorites = prefs.favorites.len();
            found.callers = prefs.muted_callers.len();
            found.exceptions = prefs.mute_exceptions.len();
            found.mutes = prefs.mutes.len();
            found.translate = prefs.translate_allowed.len();
        }
        found
    }

    /// Whether there is something the signed-in account could say is its own.
    pub(crate) fn askable(&self) -> bool {
        !self.banks.is_empty() || self.favorites + self.callers + self.exceptions > 0
    }

    pub(crate) fn any(&self) -> bool {
        self.askable() || self.mutes + self.translate > 0 || self.history
    }

    /// Changes when more, or less, can be claimed: an account that said no is then asked again.
    /// Counts only.
    pub(crate) fn mark(&self) -> String {
        format!(
            "{}.{}.{}.{}",
            self.banks.len(),
            self.favorites,
            self.callers,
            self.exceptions
        )
    }

    /// One line per kind; `all` adds what nobody can claim here.
    fn lines(&self, all: bool) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.banks.is_empty() {
            lines.push(tf("ownerless.banks", &[("list", &self.banks.join(", "))]));
        }
        let mut count = |n: usize, key| {
            if n > 0 {
                lines.push(tf(key, &[("n", &n.to_string())]));
            }
        };
        count(self.favorites, "ownerless.favorites");
        count(self.callers, "ownerless.callers");
        count(self.exceptions, "ownerless.exceptions");
        if all {
            count(self.mutes, "ownerless.mutes");
            count(self.translate, "ownerless.translate");
            if self.history {
                lines.push(t("ownerless.history").to_owned());
            }
        }
        lines
    }
}

fn list(ui: &mut Ui, lines: &[String]) {
    for line in lines {
        ui.add(egui::Label::new(line).wrap());
    }
}

fn hint(ui: &mut Ui, text: &str) {
    let color = theme::palette(ui).text_secondary;
    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Mine,
    NotMine,
    /// Closed without answering: asked again at the next start.
    Later,
}

/// The one question to the signed-in account.
pub(crate) fn ask(ctx: &Context, found: &Ownerless) -> Option<Answer> {
    let (choice, closed) = modal::show(
        ctx,
        "zalor-ownerless",
        t("ownerless.title"),
        420.0,
        true,
        |ui| {
            crate::components::dialog::body(ui, |ui| {
                hint(ui, t("ownerless.hint"));
                list(ui, &found.lines(false));
                ui.add(egui::Label::new(t("ownerless.question")).wrap());
                hint(ui, t("ownerless.later"));
            });
            let choice = Footer::new(t("ownerless.mine"))
                .cancel_label(t("ownerless.not_mine"))
                .show(ui);
            ui.add_space(crate::tokens::space::L);
            choice
        },
    );
    match choice {
        Some(Choice::Confirm) => Some(Answer::Mine),
        Some(Choice::Cancel) => Some(Answer::NotMine),
        None => closed.then_some(Answer::Later),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Claim,
    Delete,
}

/// The card of the Data & storage page.
#[derive(Default)]
pub(crate) struct Card {
    /// Set by the window before the page is drawn.
    pub found: Ownerless,
    /// The question that is up.
    asking: Option<Request>,
    /// What the user confirmed, for the window to carry out.
    pub request: Option<Request>,
}

pub(crate) fn card(ui: &mut Ui, card: &mut Card) {
    if !card.found.any() {
        card.asking = None;
        return;
    }
    section::card(ui, t("ownerless.title"), |ui| {
        hint(ui, t("ownerless.hint"));
        list(ui, &card.found.lines(true));
        if card.found.mutes + card.found.translate > 0 {
            hint(ui, t("ownerless.not_added"));
        }
        ui.horizontal_wrapped(|ui| {
            if card.found.askable() && Button::secondary(t("ownerless.mine")).show(ui).clicked() {
                card.asking = Some(Request::Claim);
            }
            if Button::danger(t("ownerless.delete")).show(ui).clicked() {
                card.asking = Some(Request::Delete);
            }
        });
    });
    let Some(request) = card.asking else {
        return;
    };
    let dialog = match request {
        Request::Claim => ConfirmDialog::new(
            "zalor-ownerless-claim",
            t("ownerless.title"),
            t("ownerless.mine"),
        ),
        Request::Delete => ConfirmDialog::new(
            "zalor-ownerless-delete",
            t("ownerless.title"),
            t("ownerless.delete"),
        )
        .danger(),
    };
    let lines = card.found.lines(request == Request::Delete);
    let (choice, ()) = dialog.show(ui.ctx(), |ui| {
        list(ui, &lines);
        let text = match request {
            Request::Claim => t("ownerless.claim_confirm"),
            Request::Delete => t("ownerless.delete_confirm"),
        };
        ui.add(egui::Label::new(text).wrap());
    });
    match choice {
        Some(Choice::Confirm) => {
            card.asking = None;
            card.request = Some(request);
        }
        Some(Choice::Cancel) => card.asking = None,
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Lang, with_lang};
    use crate::responsive_tests::fits_a_finger;

    fn bank(number: &str) -> SavedAccount {
        SavedAccount {
            bank_name: "Vietcombank".into(),
            account_number: number.into(),
            holder: "NGUYEN VAN A".into(),
            ..SavedAccount::default()
        }
    }

    fn everything() -> Ownerless {
        let mut prefs = AccountPrefs::default();
        prefs.favorites.insert("u:secret".into());
        prefs.muted_callers.insert("u:secret".into());
        prefs.translate_allowed.insert("u:secret".into());
        prefs.mutes.mute("u:secret", 1);
        Ownerless::of(Some(&prefs), &[bank("0123456789"), bank("77")], true)
    }

    #[test]
    fn only_masked_details_are_shown() {
        let found = everything();
        let text = found.lines(true).join("\n");
        assert!(text.contains("Vietcombank \u{2022}\u{2022}6789"), "{text}");
        assert!(text.contains("Vietcombank \u{2022}\u{2022}7"), "{text}");
        for hidden in ["012345", "456789", "77", "NGUYEN", "secret"] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
        assert!(found.askable() && found.any());
        assert_ne!(found.mark(), Ownerless::default().mark());
        // Mutes and consent alone are nothing to ask about, but can be deleted.
        let mut prefs = AccountPrefs::default();
        prefs.mutes.mute("u:a", 1);
        let only = Ownerless::of(Some(&prefs), &[], false);
        assert!(!only.askable() && only.any());
    }

    #[test]
    fn the_question_and_the_card_work_under_a_finger_at_every_size() {
        for lang in [Lang::En, Lang::Vi] {
            with_lang(lang, || {
                let found = everything();
                fits_a_finger("ownerless question", |ui| {
                    assert_eq!(ask(ui.ctx(), &found), None);
                });
                for (what, asking) in [
                    ("ownerless card", None),
                    ("ownerless claim", Some(Request::Claim)),
                    ("ownerless delete", Some(Request::Delete)),
                ] {
                    let mut state = Card {
                        found: everything(),
                        asking,
                        request: None,
                    };
                    // The settings page it is drawn in scrolls.
                    fits_a_finger(what, |ui| {
                        // Behind a question nothing scrolls: start at the card's end.
                        let area = egui::ScrollArea::vertical().stick_to_bottom(asking.is_some());
                        area.show(ui, |ui| card(ui, &mut state));
                    });
                    assert_eq!(state.request, None);
                }
            });
        }
    }
}
