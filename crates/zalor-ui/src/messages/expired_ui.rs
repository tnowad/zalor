//! Content the server no longer has (`State::is_expired`): a placeholder that says so, in place
//! of the photo, video, file or voice message (PC `STR_PHOTO_UNAVAILABLE`, `STR_VIDEO_EXPIRED`,
//! `STR_FILE_EXPIRED`, `STR_VOICE_EXPIRED_ALL`).

use crate::tokens::{radius, size, text};
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Ui, vec2};
use zalor_model::{Attachment, AttachmentKind};

use crate::i18n::t;
use crate::{icons, theme};

/// An icon over one line, centred in `rect`; hovering explains what happened.
fn placeholder(ui: &Ui, rect: Rect, radius: CornerRadius, key: &'static str, response: &Response) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, p.surface);
    painter.text(
        rect.center() - vec2(0.0, 12.0),
        Align2::CENTER_CENTER,
        icons::WARNING_CIRCLE,
        crate::theme::regular(text::HERO),
        p.text_secondary,
    );
    let mut job = egui::text::LayoutJob::simple(
        t(key).to_owned(),
        theme::regular(text::SMALL),
        p.text_secondary,
        rect.width() - 16.0,
    );
    job.halign = egui::Align::Center;
    let line = painter.layout_job(job);
    painter.galley(
        Pos2::new(rect.center().x, rect.center().y + 10.0),
        line,
        Color32::PLACEHOLDER,
    );
    if response.hovered() && ui.rect_contains_pointer(rect) {
        response.clone().on_hover_text(t("expired.tip"));
    }
}

pub(crate) fn picture(ui: &Ui, rect: Rect, radius: CornerRadius, response: &Response) {
    placeholder(ui, rect, radius, "expired.photo", response);
}

pub(crate) fn video(ui: &Ui, rect: Rect, response: &Response) {
    placeholder(
        ui,
        rect,
        CornerRadius::same(radius::CONTROL),
        "expired.video",
        response,
    );
}

/// A file or voice card: a grey tile, the file's name and the line saying it is gone. It has no
/// download button and a click does nothing.
pub(crate) fn file_card(ui: &Ui, a: &Attachment, rect: Rect, tile: Rect, response: &Response) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    painter.rect_filled(tile, CornerRadius::same(radius::CONTROL), p.divider);
    painter.text(
        tile.center(),
        Align2::CENTER_CENTER,
        icons::WARNING_CIRCLE,
        FontId::proportional(size::ICON_LARGE),
        p.text_secondary,
    );
    let x = tile.max.x + 8.0;
    let voice = a.kind == AttachmentKind::Voice;
    if !voice {
        let mut name =
            crate::emoji_art::single_line(a.title(), theme::semibold(text::BODY), p.text);
        name.wrap = egui::text::TextWrapping::truncate_at_width((rect.max.x - x).max(20.0));
        let name = painter.layout_job(name);
        crate::emoji_art::paint_galley(painter, Pos2::new(x, rect.min.y + 2.0), &name, p.text);
    }
    painter.text(
        Pos2::new(x, rect.max.y - 4.0),
        Align2::LEFT_BOTTOM,
        t(if voice {
            "expired.voice"
        } else {
            "expired.file"
        }),
        theme::regular(text::SMALL),
        p.text_secondary,
    );
    if response.hovered() && ui.rect_contains_pointer(rect) {
        response.clone().on_hover_text(t("expired.tip"));
    }
}
