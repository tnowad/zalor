//! The "Recent searches" list under the focused, empty search box (the original's recent-search
//! panel): a row opens the conversation, the cross takes it off the list.

use egui::{Align2, CornerRadius, Pos2, Rect, ScrollArea, Sense, Ui, vec2};
use zalor_model::{ConvId, State};

use crate::i18n::t;
use crate::{icons, special_chat, theme};

const ROW: f32 = 52.0;

/// What a click in the list asked for.
pub enum Pick {
    Open(ConvId),
    Remove(ConvId),
    /// Search this keyword again.
    Search(String),
    Pause(bool),
    ClearAll,
}

/// The listed conversations the model knows, newest first.
pub fn known(state: &State) -> impl Iterator<Item = &zalor_model::Conversation> {
    state
        .recent_searches()
        .iter()
        .filter_map(|id| state.conversation(id))
}

pub fn show(ui: &mut Ui, state: &State) -> Option<Pick> {
    let p = theme::palette(ui);
    let mut pick = None;
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.label(egui::RichText::new(t("search.recent")).font(theme::semibold(14.0)));
    });
    let history = state.search_words();
    ui.horizontal_wrapped(|ui| {
        ui.add_space(16.0);
        let pause = if history.paused {
            "search.resume_history"
        } else {
            "search.pause_history"
        };
        if ui.small_button(t(pause)).clicked() {
            pick = Some(Pick::Pause(!history.paused));
        }
        if ui.small_button(t("search.clear_history")).clicked() {
            pick = Some(Pick::ClearAll);
        }
    });
    if history.paused {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.weak(t("search.history_paused"));
        });
    }
    if !history.words.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(16.0);
            for word in &history.words {
                if ui.button(word).clicked() {
                    pick = Some(Pick::Search(word.clone()));
                }
            }
        });
    }
    ui.add_space(6.0);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for c in known(state) {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
            let cross = Rect::from_center_size(
                Pos2::new(rect.max.x - 28.0, rect.center().y),
                vec2(24.0, 24.0),
            );
            let remove = ui.interact(cross, ui.scope_id().with(("recent", &c.id)), Sense::click());
            if response.hovered() || remove.hovered() {
                ui.painter().rect_filled(
                    rect.shrink2(vec2(8.0, 1.0)),
                    CornerRadius::same(8),
                    p.row_hover,
                );
            }
            special_chat::avatar(
                ui,
                state,
                c,
                Pos2::new(rect.min.x + 34.0, rect.center().y),
                36.0,
            );
            ui.painter()
                .with_clip_rect(rect.with_max_x(cross.min.x - 4.0))
                .text(
                    Pos2::new(rect.min.x + 62.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    &c.name,
                    theme::regular(15.0),
                    p.text,
                );
            ui.painter().text(
                cross.center(),
                Align2::CENTER_CENTER,
                icons::X,
                egui::FontId::proportional(14.0),
                p.text_secondary,
            );
            if remove.clicked() {
                pick = Some(Pick::Remove(c.id.clone()));
            } else if response.clicked() {
                pick = Some(Pick::Open(c.id.clone()));
            }
        }
    });
    pick
}
