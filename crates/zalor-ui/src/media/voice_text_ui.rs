//! "Voice to text" on a voice message: the button at the card's top right, and the text (or
//! its progress) under the card.

use crate::tokens::{radius, text};
use std::sync::Arc;

use egui::{Align2, Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Sense, Ui, vec2};
use zalor_model::{AttachmentKind, ConvId, Message, MessageBody, State, VoiceText};

use crate::i18n::t;
use crate::input_mode;
use crate::message_log::LogAction;
use crate::theme::{self, Palette};
use crate::tokens::size;

pub(crate) const GAP: f32 = 6.0;
const BUTTON: f32 = 22.0;

fn voice_url(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Attachment(a) if a.kind == AttachmentKind::Voice => a.url.as_deref(),
        _ => None,
    }
}

/// The lines under the card of `body`, `width` wide; `None` before anything was asked.
pub(crate) fn layout(
    painter: &Painter,
    p: &Palette,
    state: &State,
    body: &MessageBody,
    width: f32,
) -> Option<Arc<Galley>> {
    let (text, color) = match state.voice_text(voice_url(body)?)? {
        VoiceText::Pending => (t("voice_text.loading").to_owned(), p.text_secondary),
        VoiceText::Done { text, truncated } => (
            format!("{text}{}", if *truncated { "…" } else { "" }),
            p.text,
        ),
        VoiceText::Failed { retry: true } => (t("voice_text.retry").to_owned(), p.text_secondary),
        VoiceText::Failed { retry: false } => (t("voice_text.failed").to_owned(), p.text_secondary),
    };
    let width = width.min(crate::message_log::FILE_CARD_WIDTH);
    Some(painter.layout(text, theme::regular(text::BODY), color, width))
}

/// Whether the voice card of `body` in `conv` shows the "to text" button. Not where the chat
/// is, or may be, end-to-end encrypted.
pub(crate) fn offers_button(state: &State, conv: &ConvId, body: &MessageBody) -> bool {
    voice_url(body).is_some_and(|url| {
        state.may_look_up(conv)
            && !state.is_expired(url)
            && !matches!(
                state.voice_text(url),
                Some(
                    VoiceText::Pending
                        | VoiceText::Done { .. }
                        | VoiceText::Failed { retry: false }
                )
            )
    })
}

/// Draws the button and the text of `m`'s voice card at `card`; `height` is the card's with
/// the text under it. Nothing for other messages.
pub(crate) fn paint(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    card: Rect,
    height: f32,
) -> Vec<LogAction> {
    let Some(url) = voice_url(&m.body) else {
        return Vec::new();
    };
    if state.is_expired(url) {
        return Vec::new();
    }
    let p = theme::palette(ui);
    if height > card.height()
        && let Some(g) = layout(ui.painter(), p, state, &m.body, card.width())
    {
        ui.painter().galley(
            Pos2::new(card.min.x, card.max.y + GAP),
            g,
            Color32::PLACEHOLDER,
        );
    }
    // "Convert voice messages to text automatically": received ones, once, as they are shown.
    if crate::chat_prefs::get(ui.ctx()).auto_voice_text
        && state.voice_text(url).is_none()
        && state.may_look_up(conv)
        && state.account().is_some_and(|a| a.user_id != m.sender)
    {
        return vec![LogAction::VoiceToText(url.to_owned())];
    }
    if !offers_button(state, conv, &m.body) {
        return Vec::new();
    }
    // For a finger the button is 44 pt at the card's right, in place of the save button (which
    // the long-press menu also has): the card is too low for both.
    let (button, target) = if input_mode::is_touch(ui.ctx()) {
        let target = Rect::from_min_max(
            Pos2::new(card.max.x - size::TOUCH_TARGET, card.min.y),
            Pos2::new(card.max.x, card.min.y + size::TOUCH_TARGET),
        );
        (
            Rect::from_center_size(target.center(), vec2(BUTTON, BUTTON)),
            target,
        )
    } else {
        let button = Rect::from_min_size(
            Pos2::new(card.max.x - BUTTON, card.min.y),
            vec2(BUTTON, BUTTON),
        );
        (button, button)
    };
    let response = ui
        .interact(
            target,
            ui.scope_id().with(("voice-text", m.uid)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("voice_text.convert"));
    crate::components::named(&response, || t("voice_text.convert").to_owned());
    if response.hovered() {
        ui.painter()
            .rect_filled(button, CornerRadius::same(radius::CONTROL), p.row_hover);
    }
    ui.painter().text(
        button.center(),
        Align2::CENTER_CENTER,
        crate::icons::TEXT_AA,
        FontId::proportional(size::ICON),
        p.text_secondary,
    );
    if response.clicked() {
        vec![LogAction::VoiceToText(url.to_owned())]
    } else {
        Vec::new()
    }
}
