//! Help's "What can zalor do?": the features by what somebody wants to do, searched in either
//! language, each opened by its button.

use egui::{Id, Ui};
use zalor_model::search::Query;

use crate::components::button::Button;
use crate::components::note;
use crate::components::section::card;
use crate::components::text_field::{FieldStyle, TextField};
use crate::dialogs::Page;
use crate::i18n::{Lang, t, with_lang};
use crate::palette::Pick;
use crate::rail::Section;
use crate::shortcuts::Action;
use crate::tokens::space;

/// What it is (the button), where it is and what it does, and where the button goes.
pub(crate) const FEATURES: &[(&str, &str, Pick)] = &[
    (
        "words.f_find",
        "words.f_find_how",
        Pick::Action(Action::CommandPalette),
    ),
    (
        "words.f_friends",
        "words.f_friends_how",
        Pick::Section(Section::Contacts),
    ),
    (
        "words.f_group",
        "words.f_group_how",
        Pick::Action(Action::NewGroup),
    ),
    (
        "words.f_send",
        "words.f_send_how",
        Pick::Section(Section::Messages),
    ),
    (
        "words.f_organise",
        "words.f_organise_how",
        Pick::Action(Action::OpenFilters),
    ),
    (
        "words.f_catch_up",
        "words.f_catch_up_how",
        Pick::Action(Action::CatchUp),
    ),
    (
        "words.f_todo",
        "words.f_todo_how",
        Pick::Section(Section::Todo),
    ),
    (
        "words.f_starred",
        "words.f_starred_how",
        Pick::Section(Section::Starred),
    ),
    (
        "words.f_cloud",
        "words.f_cloud_how",
        Pick::Section(Section::Cloud),
    ),
    (
        "words.f_gallery",
        "words.f_gallery_how",
        Pick::Section(Section::Gallery),
    ),
    (
        "words.f_calls",
        "words.f_calls_how",
        Pick::Settings(Page::Calls),
    ),
    (
        "words.f_look",
        "words.f_look_how",
        Pick::Settings(Page::General),
    ),
    (
        "words.f_notify",
        "words.f_notify_how",
        Pick::Settings(Page::Notifications),
    ),
    (
        "words.f_privacy",
        "words.f_privacy_how",
        Pick::Settings(Page::Privacy),
    ),
    (
        "words.f_history",
        "words.f_history_how",
        Pick::Settings(Page::Storage),
    ),
    (
        "words.f_backup",
        "words.f_backup_how",
        Pick::Settings(Page::Sync),
    ),
    (
        "words.f_move",
        "words.f_move_how",
        Pick::Settings(Page::Sync),
    ),
    (
        "words.f_keys",
        "words.f_keys_how",
        Pick::Settings(Page::Shortcuts),
    ),
];

fn open_id() -> Id {
    Id::unique("zalor-feature-open")
}

/// The feature whose button was pressed, taken by the app.
pub(crate) fn take(ctx: &egui::Context) -> Option<Pick> {
    ctx.data_mut(|d| {
        let pick = d.get_temp::<Pick>(open_id());
        d.remove::<Pick>(open_id());
        pick
    })
}

/// The features that have every word of `raw` in either language (accents ignored).
fn found(raw: &str) -> Vec<&'static (&'static str, &'static str, Pick)> {
    let query = Query::new(raw);
    FEATURES
        .iter()
        .filter(|(title, how, _)| {
            query.as_ref().is_none_or(|q| {
                Lang::ALL.into_iter().any(|lang| {
                    with_lang(lang, || {
                        q.score(&format!("{} {}", t(title), t(how))).is_some()
                    })
                })
            })
        })
        .collect()
}

pub(crate) fn show(ui: &mut Ui, query: &mut String) {
    card(ui, t("words.features"), |ui| list(ui, query));
}

fn list(ui: &mut Ui, query: &mut String) {
    TextField::new("zalor-features-search", query)
        .hint(t("words.features_search"))
        .style(FieldStyle::Filled)
        .width(ui.available_width())
        .show(ui);
    let list = found(query);
    if list.is_empty() {
        note::muted(ui, t("common.no_matches"));
    }
    for (title, how, pick) in list {
        ui.add_space(space::M);
        if Button::secondary(t(title)).show(ui).clicked() {
            ui.ctx()
                .data_mut(|d| d.insert_temp(open_id(), pick.clone()));
            ui.ctx().request_repaint();
        }
        note::muted(ui, t(how));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn every_feature_has_its_words() {
        for (title, how, _) in FEATURES {
            assert!(t(title) != *title && t(how) != *how, "{title} {how}");
        }
    }

    #[test]
    fn a_line_that_names_a_settings_page_names_the_right_one() {
        for lang in Lang::ALL {
            with_lang(lang, || {
                for (title, how, pick) in FEATURES {
                    let Pick::Settings(page) = pick else {
                        continue;
                    };
                    let (_, key) = crate::palette::PAGES
                        .iter()
                        .find(|(p, _)| p == page)
                        .expect("a page with a name");
                    let path = format!("{}, {}.", t("rail.settings"), t(key));
                    assert!(t(how).starts_with(&path), "{title}: {}", t(how));
                }
            });
        }
    }

    #[test]
    fn found_in_either_language_without_accents() {
        for (lang, raw) in [(Lang::En, "sao luu"), (Lang::Vi, "backup")] {
            let hits = with_lang(lang, || found(raw));
            assert!(
                hits.iter().any(|(title, ..)| *title == "words.f_backup"),
                "{raw}"
            );
        }
        assert!(found("zzzzqqq").is_empty());
    }

    #[test]
    fn the_list_fits() {
        let mut query = String::new();
        fits_a_finger("zalor-features", |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| show(ui, &mut query));
        });
    }
}
