//! A checklist of people or chats for the message dialogs (forward, add members): rows with a
//! check circle, an avatar and a name, in a scrolling list with a search field above.

use crate::components::scroll::finger_scroll;
use crate::tokens::pad;
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Color32, FontId, Frame, Margin, Pos2, Role, ScrollArea, Sense, Stroke, Ui, WidgetInfo, vec2,
};
use zalor_model::{ConvId, State, UserId};

use crate::avatar::Avatar;
use crate::components::empty_state::EmptyState;
use crate::components::focus_ring;
use crate::components::text_field::{FieldStyle, TextField};
use crate::i18n::t;
use crate::theme;
use crate::tokens::{radius, size, text};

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

/// The search field above a list. `hint` also tells the fields of a screen apart.
pub fn search_field(ui: &mut Ui, value: &mut String, hint: &str) {
    // Inset at the sides only: the dialogs space what is above and below themselves.
    Frame::new()
        .inner_margin(Margin::symmetric(pad::XL, 0))
        .show(ui, |ui| {
            TextField::search(hint, value)
                .hint(hint)
                .style(FieldStyle::Filled)
                .show(ui);
        });
}

/// The height of a dialog's list: what the body has beyond the `below` it keeps for what
/// follows the list, within a few rows and `most`.
pub fn list_height(ui: &Ui, below: f32, most: f32) -> f32 {
    (ui.available_height() - below).clamp(3.0 * size::ROW, most)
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
    // In a short window the list gives the dialog's buttons room.
    // A name over a detail takes what they are tall with the text of now.
    let (above, below) = ui.fonts_mut(|f| {
        (
            f.row_height(&theme::regular(text::BODY)),
            f.row_height(&theme::regular(text::CAPTION)),
        )
    });
    let row_height = size::ROW.max(above + below + 6.0);
    // How far from the middle the two lines sit: 8 and 9 points at the usual size.
    let (up, down) = ((below / 2.0).max(8.0), (above / 2.0).max(9.0));
    let room = ui.ctx().content_rect().height() - 260.0;
    let scrolled = ScrollArea::vertical()
        .id_salt(salt)
        .max_height(max_height.min(room.max(2.0 * row_height)))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if rows.is_empty() {
                EmptyState::new(t("newgroup.nobody_found")).show(ui);
            }
            for row in rows {
                let on = picked.contains(&row.key);
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, &row.name));
                if response.hovered() {
                    ui.painter().rect_filled(rect, radius::CONTROL, p.row_hover);
                }
                focus_ring(ui, &response, rect, radius::CONTROL, p.primary);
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
                let width = rect.max.x - text_x - 8.0;
                let line = |y: f32, value: &str, font: FontId, color: Color32| {
                    let mut job = LayoutJob::simple_singleline(value.to_owned(), font, color);
                    job.wrap = TextWrapping::truncate_at_width(width.max(20.0));
                    let galley = ui.painter().layout_job(job);
                    let at = Pos2::new(text_x, y - galley.size().y / 2.0);
                    ui.painter().galley(at, galley, color);
                };
                let mid = rect.center().y;
                let name = theme::regular(text::BODY);
                if row.detail.is_empty() {
                    line(mid, &row.name, name, p.text);
                } else {
                    line(mid - up, &row.name, name, p.text);
                    let small = theme::regular(text::CAPTION);
                    line(mid + down, &row.detail, small, p.text_secondary);
                }
                if response.clicked() {
                    clicked = Some(row.key.clone());
                }
            }
        });
    finger_scroll(ui, &scrolled);
    if let Some(key) = clicked {
        toggle(picked, &key);
        true
    } else {
        false
    }
}

/// Chats suggested at once.
const SUGGESTED: usize = 5;

/// Moves the rows of the chats the account writes to most to the top, marked as suggested
/// ([`State::suggested_chats`]); `chat` is the chat a row stands for.
pub(crate) fn suggest_first(
    state: &State,
    rows: &mut Vec<PickRow>,
    chat: impl Fn(&PickRow) -> Option<ConvId>,
) {
    let now = crate::time_fmt::now();
    let suggested = state.suggested_chats(now, SUGGESTED);
    let mut top = 0;
    for conv in &suggested {
        let found = rows[top..]
            .iter()
            .position(|r| chat(r).as_ref() == Some(conv));
        if let Some(at) = found {
            let mut row = rows.remove(top + at);
            let tag = t("catchup.suggested");
            row.detail = if row.detail.is_empty() {
                tag.to_owned()
            } else {
                format!("{tag} · {}", row.detail)
            };
            rows.insert(top, row);
            top += 1;
        }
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
