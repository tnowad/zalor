//! The "Recent searches" list under the focused, empty search box (the original's recent-search
//! panel): a row opens the conversation, the cross takes it off the list.

use crate::components::scroll::finger_scroll;
use egui::{ScrollArea, Ui};
use zalor_model::{ConvId, State};

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::i18n::t;
use crate::tokens::{space, text};
use crate::{icons, special_chat, theme};

const AVATAR: f32 = 36.0;

/// What a click in the list asked for.
pub enum Pick {
    Open(ConvId),
    Remove(ConvId),
    /// Search this keyword again.
    Search(String),
    /// Take a saved search off.
    Unsave(String),
    Pause(bool),
    ClearAll,
}

/// The listed conversations the model knows, newest first.
pub fn known(state: &State) -> impl Iterator<Item = &zalor_model::Conversation> {
    state
        .recent_searches()
        .iter()
        .filter(|id| !state.is_hidden(id))
        .filter_map(|id| state.conversation(id))
}

pub fn show(ui: &mut Ui, state: &State) -> Option<Pick> {
    let mut pick = None;
    ui.horizontal(|ui| {
        ui.add_space(space::XL);
        ui.label(egui::RichText::new(t("search.recent")).font(theme::semibold(text::BODY)));
    });
    let history = state.search_words();
    ui.horizontal_wrapped(|ui| {
        ui.add_space(space::XL);
        let pause = if history.paused {
            "search.resume_history"
        } else {
            "search.pause_history"
        };
        if Button::text(t(pause)).show(ui).clicked() {
            pick = Some(Pick::Pause(!history.paused));
        }
        if Button::text(t("search.clear_history")).show(ui).clicked() {
            pick = Some(Pick::ClearAll);
        }
    });
    if history.paused {
        ui.horizontal(|ui| {
            ui.add_space(space::XL);
            crate::components::note::muted(ui, t("search.history_paused"));
        });
    }
    if !history.saved.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(space::XL);
            ui.label(egui::RichText::new(t("find.saved")).font(theme::semibold(text::BODY)));
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_space(space::XL);
            for saved in &history.saved {
                if Button::secondary(saved).show(ui).clicked() {
                    pick = Some(Pick::Search(saved.clone()));
                }
                if IconButton::new(icons::X, t("find.remove_saved"))
                    .size(24.0)
                    .show(ui)
                    .clicked()
                {
                    pick = Some(Pick::Unsave(saved.clone()));
                }
            }
        });
    }
    if !history.words.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(space::XL);
            for word in &history.words {
                if Button::secondary(word).show(ui).clicked() {
                    pick = Some(Pick::Search(word.clone()));
                }
            }
        });
    }
    ui.add_space(space::S);
    let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for c in known(state) {
            let id = ui.scope_id().with(("recent", &c.id));
            let mut remove = false;
            let row = ListRow::new(id, &c.name)
                .avatar_sized(AVATAR, &|ui, center| {
                    special_chat::avatar(ui, state, c, center, AVATAR);
                })
                .show_with(ui, |ui| {
                    remove = IconButton::new(icons::X, t("common.remove"))
                        .size(24.0)
                        .show(ui)
                        .clicked();
                });
            if remove {
                pick = Some(Pick::Remove(c.id.clone()));
            } else if row.clicked() {
                pick = Some(Pick::Open(c.id.clone()));
            }
        }
    });
    finger_scroll(ui, &scrolled);
    pick
}
