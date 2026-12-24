//! Block sharing in the views ([`zalor_model::sharing`]): the info panel's row. The menus and
//! viewers ask [`State::sharing_blocked`] themselves.

use egui::{Align2, Pos2, Sense, Ui, vec2};
use zalor_model::{ConvId, State};

use crate::i18n::t;
use crate::theme;

/// "Block sharing / Block sharing is on in this conversation", shown only while it is on; the
/// hover text says what that stops (`STR_BLOCK_SHARING_STATUS_TIP`).
pub fn info_row(ui: &mut Ui, state: &State, conv: &ConvId) {
    if !state.sharing_blocked(conv) {
        return;
    }
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
    for (dy, text, size, color) in [
        (-9.0, "sharing.title", 14.0, p.text),
        (11.0, "sharing.on", 12.0, p.text_secondary),
    ] {
        ui.painter().text(
            Pos2::new(rect.min.x + 16.0, rect.center().y + dy),
            Align2::LEFT_CENTER,
            t(text),
            theme::regular(size),
            color,
        );
    }
    response.on_hover_text(t("sharing.tip"));
}
