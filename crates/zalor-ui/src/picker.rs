//! A checklist of people or chats for the message dialogs (forward, add members): rows with a
//! check circle, an avatar and a name, in a scrolling list with a search field above.

use egui::{Align2, Pos2, ScrollArea, Sense, Stroke, Ui, vec2};
use zalor_model::{ConvId, State, UserId};

use crate::avatar::Avatar;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::theme;

/// Who a row draws the avatar of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickAvatar {
    User(UserId),
    Chat(ConvId),
}

/// One row of the list: what it picks (`key`), what it shows.
#[derive(Clone, PartialEq, Eq)]
pub struct PickRow {
    pub key: String,
    pub name: String,
    pub avatar: PickAvatar,
    /// A second line (a group's member count, "You").
    pub detail: String,
}

zalo_redact::redacted_debug!(
    struct PickRow {}
);

const ROW_HEIGHT: f32 = 48.0;

/// The search field above a list.
pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 0))
        .show(ui, |ui| {
            TextField::search(hint, text).hint(hint).show(ui);
        });
}

/// The height of a dialog's list: what the body has beyond the `below` it keeps for what
/// follows the list, within a few rows and `most`.
pub fn list_height(ui: &Ui, below: f32, most: f32) -> f32 {
    (ui.available_height() - below).clamp(3.0 * ROW_HEIGHT, most)
}

/// Toggles `key` in `picked`.
pub fn toggle(picked: &mut Vec<String>, key: &str) {
    if let Some(at) = picked.iter().position(|k| k == key) {
        picked.remove(at);
    } else {
        picked.push(key.to_owned());
    }
}

/// Draws `rows` as a checklist and toggles the keys in `picked` on a click. Returns whether
/// the selection changed.
pub fn list(
    ui: &mut Ui,
    state: &State,
    rows: &[PickRow],
    picked: &mut Vec<String>,
    salt: &str,
    max_height: f32,
) -> bool {
    let p = theme::palette(ui);
    let mut clicked = None;
    ScrollArea::vertical()
        .id_salt(salt)
        .max_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if rows.is_empty() {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| ui.weak(t("newgroup.nobody_found")));
            }
            for row in rows {
                let on = picked.contains(&row.key);
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect, 6.0, p.row_hover);
                }
                let circle = Pos2::new(rect.min.x + 28.0, rect.center().y);
                ui.painter().circle_stroke(
                    circle,
                    8.0,
                    Stroke::new(1.5, if on { p.primary } else { p.divider }),
                );
                if on {
                    ui.painter().circle_filled(circle, 5.0, p.primary);
                }
                let center = Pos2::new(rect.min.x + 64.0, rect.center().y);
                match &row.avatar {
                    PickAvatar::User(user) => {
                        Avatar::user(state, user).paint(ui, state, center, 36.0);
                    }
                    PickAvatar::Chat(id) => {
                        if let Some(c) = state.conversation(id) {
                            Avatar::conversation(c).paint(ui, state, center, 36.0);
                        }
                    }
                }
                let text_x = rect.min.x + 92.0;
                if row.detail.is_empty() {
                    ui.painter().text(
                        Pos2::new(text_x, rect.center().y),
                        Align2::LEFT_CENTER,
                        &row.name,
                        theme::regular(14.0),
                        p.text,
                    );
                } else {
                    ui.painter().text(
                        Pos2::new(text_x, rect.center().y - 8.0),
                        Align2::LEFT_CENTER,
                        &row.name,
                        theme::regular(14.0),
                        p.text,
                    );
                    ui.painter().text(
                        Pos2::new(text_x, rect.center().y + 9.0),
                        Align2::LEFT_CENTER,
                        &row.detail,
                        theme::regular(12.0),
                        p.text_secondary,
                    );
                }
                if response.clicked() {
                    clicked = Some(row.key.clone());
                }
            }
        });
    if let Some(key) = clicked {
        toggle(picked, &key);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_adds_and_removes_in_order() {
        let mut picked = Vec::new();
        toggle(&mut picked, "a");
        toggle(&mut picked, "b");
        toggle(&mut picked, "a");
        assert_eq!(picked, ["b"]);
    }
}
