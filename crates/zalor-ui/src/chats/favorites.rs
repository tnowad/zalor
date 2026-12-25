//! The quick contacts strip above the chat list (Zalo Android's speed-dial grid,
//! `str_contact_menu_mark_speed_dial`): conversations marked in their row menu, one click away.
//! Kept on this computer in [`crate::AppPrefs::favorites`].

use crate::tokens::{space, text};
use std::collections::BTreeSet;

use egui::{Align2, Pos2, ScrollArea, Sense, Ui, vec2};
use zalor_model::{ConvId, Conversation, State};

use crate::components::scroll::finger_scroll;
use crate::{special_chat, theme};

const CELL: f32 = 60.0;
const AVATAR: f32 = 40.0;

/// The marked conversations that are in the list, by name. Hidden chats are left out.
pub(crate) fn listed<'a>(state: &'a State, marked: &BTreeSet<String>) -> Vec<&'a Conversation> {
    let mut out: Vec<&Conversation> = marked
        .iter()
        .map(|id| ConvId::new(id.clone()))
        .filter(|id| !state.is_hidden(id))
        .filter_map(|id| state.conversation(&id))
        .collect();
    out.sort_by_cached_key(|c| (zalor_model::text::sort_key(&c.name), c.id.clone()));
    out
}

/// Draws the strip when something is marked. Returns the conversation clicked.
pub(crate) fn show(ui: &mut Ui, state: &State, marked: &BTreeSet<String>) -> Option<ConvId> {
    let shown = listed(state, marked);
    if shown.is_empty() {
        return None;
    }
    let p = theme::palette(ui);
    let mut picked = None;
    let scrolled = ScrollArea::horizontal()
        .id_salt("zalor-favorites")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(space::L);
                for c in shown {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(CELL, AVATAR + 24.0), Sense::click());
                    crate::components::named(&response, || c.name.clone());
                    let response = response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(&c.name);
                    special_chat::avatar(
                        ui,
                        state,
                        c,
                        Pos2::new(rect.center().x, rect.min.y + 2.0 + AVATAR / 2.0),
                        AVATAR,
                    );
                    // The first word that fits under the picture.
                    let name = c.name.split_whitespace().next_back().unwrap_or_default();
                    ui.painter().with_clip_rect(rect).text(
                        Pos2::new(rect.center().x, rect.max.y - 10.0),
                        Align2::CENTER_CENTER,
                        name,
                        theme::regular(text::CAPTION),
                        p.text_secondary,
                    );
                    if response.clicked() {
                        picked = Some(c.id.clone());
                    }
                }
            });
        });
    finger_scroll(ui, &scrolled);
    ui.add_space(space::S);
    picked
}
