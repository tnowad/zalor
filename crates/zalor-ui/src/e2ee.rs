//! The end-to-end encryption marks of a conversation (`docs/re/e2ee.md`): a lock after the
//! name in the header, and a notice under it when this computer cannot read or send yet.

use egui::{Pos2, Rect, Sense, Ui, vec2};
use zalor_model::{ConvId, E2eeStatus, State};

use crate::{icons, theme};

const READY_HINT: &str = "End-to-end encrypted. Messages are encrypted on this computer and \
     on your contact's devices; Zalo's servers cannot read them.";

/// Paints the lock at `left` (the end of the name), vertically centred on `center_y`, with its
/// hover text. Returns the width used (0 when the chat is not encrypted).
pub(crate) fn header_lock(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    left: f32,
    center_y: f32,
) -> f32 {
    let Some(status) = state.e2ee(conv) else {
        return 0.0;
    };
    let p = theme::palette(ui);
    let color = if status.is_ready() {
        p.text_secondary
    } else {
        p.warn
    };
    let galley = ui
        .painter()
        .layout_no_wrap(icons::LOCK.to_owned(), theme::regular(15.0), color);
    let pos = Pos2::new(left + 6.0, center_y - galley.size().y / 2.0);
    let rect = Rect::from_min_size(pos, galley.size());
    ui.painter().galley(pos, galley, color);
    let hint = match status {
        E2eeStatus::Ready => READY_HINT,
        E2eeStatus::NotReady(text) => text.as_str(),
    };
    ui.interact(rect, ui.scope_id().with("e2ee-lock"), Sense::hover())
        .on_hover_text(hint);
    rect.width() + 6.0
}

/// The notice strip for a chat this computer cannot take part in yet.
pub(crate) fn notice(ui: &mut Ui, state: &State, conv: &ConvId) {
    let Some(text) = state.e2ee(conv).and_then(E2eeStatus::notice) else {
        return;
    };
    let text = text.to_owned();
    egui::Panel::top("zalor-e2ee-notice").show(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            ui.label(egui::RichText::new(icons::LOCK).color(theme::palette(ui).warn));
            ui.weak(text);
        });
        ui.add_space(4.0);
    });
}
