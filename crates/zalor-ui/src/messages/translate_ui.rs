//! "Translate" on a message: the consent question (asked once per conversation, as the PC does)
//! and the translation with its language choice and copy button. The PC shows the translation
//! under the bubble; here it is a dialog.

use crate::components::button::Button;
use crate::components::{loading, tabs};
use crate::tokens::text;
use crate::tokens::{pad, space};
use egui::{Context, RichText, Ui};
use zalor_model::ConvId;
use zalor_model::translate::{TransLang, Translation, TranslationStatus};

use crate::app_prefs::AppPrefs;
use crate::components::scroll::finger_scroll;
use crate::i18n::t;
use crate::model::ModelCore;
use crate::{modal, theme};

fn lang_key(lang: TransLang) -> &'static str {
    match lang {
        TransLang::Vi => "translate.lang_vi",
        TransLang::En => "translate.lang_en",
        TransLang::ZhHans => "translate.lang_zh",
        TransLang::Ko => "translate.lang_ko",
    }
}

/// The message waiting for the consent answer.
#[derive(Default)]
pub struct TranslateUi {
    asking: Option<(ConvId, String)>,
}

enum Choice {
    Allow,
    Translate(Option<TransLang>),
    Close,
}

impl TranslateUi {
    pub fn open(&mut self, core: &mut ModelCore, conv: &ConvId, uid: u64, prefs: &AppPrefs) {
        let Some(text) = core
            .state()
            .messages(conv)
            .and_then(|w| w.by_uid(uid))
            .and_then(|m| m.body.text())
            .map(str::to_owned)
        else {
            return;
        };
        if prefs.translate_allowed.contains(conv.as_str()) {
            let command = core.state_mut().translate(conv, &text, None);
            core.dispatch_all(command);
        } else {
            self.asking = Some((conv.clone(), text));
        }
    }

    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore, prefs: &mut AppPrefs) {
        if let Some((conv, text)) = self.asking.clone() {
            let (choice, closed) = modal::show(
                ctx,
                "zalor-translate-consent",
                t("translate.consent_title"),
                380.0,
                true,
                consent,
            );
            match choice {
                Some(Choice::Allow) => {
                    std::sync::Arc::make_mut(&mut prefs.translate_allowed)
                        .insert(conv.as_str().to_owned());
                    let command = core.state_mut().translate(&conv, &text, None);
                    core.dispatch_all(command);
                    self.asking = None;
                }
                Some(_) => self.asking = None,
                None if closed => self.asking = None,
                None => {}
            }
            return;
        }
        let Some(translation) = core.state().translation().cloned() else {
            return;
        };
        let (choice, closed) = modal::show(
            ctx,
            "zalor-translation",
            t("translate.title"),
            440.0,
            true,
            |ui| body(ui, &translation),
        );
        if let Some(Choice::Translate(target)) = choice {
            let command =
                core.state_mut()
                    .translate(&translation.conv, &translation.original, target);
            core.dispatch_all(command);
        } else if closed || matches!(choice, Some(Choice::Close)) {
            core.state_mut().close_translation();
        }
    }
}

fn consent(ui: &mut Ui) -> Option<Choice> {
    let mut choice = None;
    egui::Frame::new()
        .inner_margin(egui::Margin::same(pad::XL))
        .show(ui, |ui| {
            ui.label(t("translate.consent_desc"));
            ui.add_space(space::L);
            ui.horizontal(|ui| {
                if Button::primary(t("translate.allow")).show(ui).clicked() {
                    choice = Some(Choice::Allow);
                }
                if Button::secondary(t("translate.cancel")).show(ui).clicked() {
                    choice = Some(Choice::Close);
                }
            });
        });
    choice
}

fn body(ui: &mut Ui, translation: &Translation) -> Option<Choice> {
    let mut choice = None;
    egui::Frame::new()
        .inner_margin(egui::Margin::same(pad::XL))
        .show(ui, |ui| {
            let p = theme::palette(ui);
            let scrolled = egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    match &translation.status {
                        TranslationStatus::Translating => {
                            loading::compact(ui, Some(t("translate.translating")));
                        }
                        TranslationStatus::Done(text) => {
                            ui.add(egui::Label::new(text).wrap());
                        }
                        TranslationStatus::Failed(_) => {
                            crate::components::note::error(ui, t("translate.failed"));
                        }
                    }
                    // The translation comes first: a long original would push it out of view.
                    ui.separator();
                    ui.label(RichText::new(&translation.original).color(p.text_secondary));
                });
            finger_scroll(ui, &scrolled);
            if matches!(translation.status, TranslationStatus::Done(_)) {
                ui.label(
                    RichText::new(t("translate.by"))
                        .size(crate::theme::scaled(text::CAPTION))
                        .color(p.text_secondary),
                );
            }
            ui.add_space(space::M);
            let targets = TransLang::targets(translation.source);
            if targets.len() > 1 {
                ui.label(t("translate.to"));
                let choices: Vec<_> = targets.iter().map(|&l| (l, t(lang_key(l)))).collect();
                let mut target = translation.target;
                if tabs::show_wrapped(ui, "translate-to", &choices, &mut target) {
                    choice = Some(Choice::Translate(Some(target)));
                }
            }
            ui.horizontal(|ui| match &translation.status {
                TranslationStatus::Done(text) => {
                    if Button::secondary(t("translate.copy")).show(ui).clicked() {
                        ui.ctx().copy_text(text.clone());
                    }
                }
                TranslationStatus::Failed(_) => {
                    if Button::secondary(t("translate.retry")).show(ui).clicked() {
                        choice = Some(Choice::Translate(Some(translation.target)));
                    }
                }
                TranslationStatus::Translating => {}
            });
        });
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_translation_dialog_fits_a_finger() {
        crate::responsive_tests::fits_a_finger("translation consent", |ui| {
            consent(ui);
        });
        for status in [
            TranslationStatus::Done("Xin chào".into()),
            TranslationStatus::Failed(String::new()),
        ] {
            let translation = Translation {
                req: 1,
                conv: ConvId::new("a"),
                original: "Hello there".into(),
                source: TransLang::En,
                target: TransLang::Vi,
                status,
            };
            crate::responsive_tests::fits_a_finger("translation", |ui| {
                body(ui, &translation);
            });
        }
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_translation_question_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut prefs = AppPrefs::default();
        let mut translate = TranslateUi {
            asking: Some((zalor_model::ConvId::new("u:2"), "xin chào".into())),
        };
        fits_a_finger("zalor-translate-consent", |ui| {
            translate.show(ui.ctx(), &mut core, &mut prefs);
        });
    }
}

#[cfg(test)]
mod translation_screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_translation_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        core.apply(zalor_model::ClientEvent::E2eeListed {
            peers: true,
            groups: true,
        });
        let command = core.state_mut().translate(
            &zalor_model::ConvId::new("g:1"),
            "Một đoạn văn đủ dài để phải xuống dòng khi được dịch ra",
            None,
        );
        core.dispatch_all(command);
        let mut prefs = AppPrefs::default();
        let mut translate = TranslateUi::default();
        fits_a_finger("zalor-translation", |ui| {
            translate.show(ui.ctx(), &mut core, &mut prefs);
        });
    }
}
