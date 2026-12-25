//! Pictures and stickers.

use super::LogAction;
use super::text::pointed_at;
use crate::icons;
use crate::media;
use crate::message_parts as parts;
use crate::theme;
use crate::tokens::{space, text};
use egui::Align2;
use egui::Color32;
use egui::CornerRadius;
use egui::FontId;
use egui::Rect;
use egui::Ui;
use zalor_model::AttachmentKind;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::State;

/// The caption of a photo or video body.
pub(super) fn picture_caption(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Attachment(a) => a.caption(),
        _ => None,
    }
}

/// The picture a picture body shows inline.
pub(super) fn media_url(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Attachment(a) => a.preview_url(),
        MessageBody::Sticker(s) => s.url.as_deref(),
        _ => None,
    }
}

/// An image, GIF or sticker: the picture once loaded, a placeholder until then. A click on a
/// photo opens the image viewer.
pub(super) fn paint_picture(
    ui: &Ui,
    state: &State,
    m: &Message,
    rect: Rect,
    radius: CornerRadius,
    response: &egui::Response,
) -> Option<LogAction> {
    if let MessageBody::Sticker(s) = &m.body {
        return paint_sticker(ui, state, m, s, rect, response);
    }
    let p = theme::palette(ui);
    let url = media_url(&m.body);
    if let Some(url) = url
        && state.is_expired(url)
    {
        crate::expired_ui::picture(ui, rect, radius, response);
        return None;
    }
    // A GIF plays at once and for good, with no click action (`gif_anim`); the still (the
    // thumbnail) shows until the file is loaded and decoded.
    let animated = match &m.body {
        MessageBody::Attachment(a) if matches!(a.kind, AttachmentKind::Gif { .. }) => {
            a.url.as_deref().filter(|u| {
                // Asks for the file; the animation appears once decoded.
                let _ = media::texture(ui, state, u);
                crate::gif_anim::paint(ui, u, rect, radius, false)
            })
        }
        _ => None,
    };
    if animated.is_some() {
        return None;
    }
    // A picture from elsewhere waits for a press, which loads it and does not open anything.
    if let Some(u) = url
        && media::held_tile(ui, u, rect, radius.nw)
    {
        return None;
    }
    if let Some(texture) = url.and_then(|u| media::texture(ui, state, u)) {
        egui::Image::new(&texture)
            .corner_radius(radius)
            .paint_at(ui, rect);
    } else {
        // Stickers load on the log's background; pictures get a placeholder card.
        let fill = if matches!(m.body, MessageBody::Sticker(_)) {
            Color32::TRANSPARENT
        } else {
            p.surface
        };
        ui.painter().rect_filled(rect, radius, fill);
        let failed = url.is_some_and(|u| media::failed(ui.ctx(), state, u));
        let icon = if failed {
            icons::WARNING_CIRCLE
        } else if matches!(m.body, MessageBody::Sticker(_)) {
            icons::STICKER
        } else {
            icons::IMAGE
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            icon,
            crate::theme::regular(text::HERO),
            p.text_secondary,
        );
        // Why a picture too large to decode is not shown.
        if let Some((w, h)) = url.and_then(|u| media::oversized(ui.ctx(), u)) {
            ui.painter().text(
                rect.center_bottom() - egui::vec2(0.0, space::M),
                Align2::CENTER_BOTTOM,
                format!("{w} \u{d7} {h}"),
                crate::theme::regular(text::CAPTION),
                p.text_secondary,
            );
        }
        // A big picture on its way shows how much has come.
        if let Some(transfer) = url.and_then(|u| state.transfer(u)) {
            crate::transfer_ui::ring(ui, rect.center(), 24.0, Some(transfer), p.primary);
        }
    }
    if let MessageBody::Attachment(a) = &m.body
        && !matches!(a.kind, AttachmentKind::Gif { .. })
        && a.viewer_url().is_some()
        && response.hovered()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            parts::open_viewer(ui, state, a);
        }
    }
    None
}

/// A sticker: 130 px, no bubble. It plays its sprite five rounds when it shows and again when the
/// pointer enters it (`StickerMessage`, compact-app-pc.js @3112000); a click opens its pack.
pub(super) fn paint_sticker(
    ui: &Ui,
    state: &State,
    m: &Message,
    s: &zalor_model::Sticker,
    rect: Rect,
    response: &egui::Response,
) -> Option<LogAction> {
    // The detail (sprite sheet, frame count) is asked for once; until it is known the picture
    // of the message itself shows.
    let mut info = zalor_model::StickerInfo {
        id: s.id,
        cate_id: s.category,
        url: s.url.clone(),
        ..zalor_model::StickerInfo::default()
    };
    if let Some(detail) = crate::sticker_view::want_detail(ui.ctx(), state, s.category, s.id) {
        info = zalor_model::StickerInfo {
            url: info.url.or(detail.url.clone()),
            ..detail
        };
    }
    let over = pointed_at(response).is_some_and(|p| rect.contains(p));
    let key = egui::Id::unique("zalor-message-sticker").with(m.uid);
    crate::sticker_view::paint(
        ui,
        state,
        rect,
        &info,
        key,
        crate::sticker_view::Play::Auto,
        over,
    );
    if over && s.category != 0 {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            return Some(LogAction::ShowStickerPack(s.category));
        }
    }
    None
}
