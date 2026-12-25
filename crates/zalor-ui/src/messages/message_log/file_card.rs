//! The card of a file or voice message.

use super::LogAction;
use crate::i18n::t;
use crate::i18n::tf;
use crate::icons;
use crate::input_mode;
use crate::log_extras as extras;
use crate::message_parts as parts;
use crate::theme;
use crate::tokens::text;
use crate::tokens::{radius, size};
use egui::Align2;
use egui::Color32;
use egui::CornerRadius;
use egui::FontId;
use egui::Pos2;
use egui::Rect;
use egui::Sense;
use egui::Stroke;
use egui::Ui;
use egui::Vec2;
use egui::vec2;
use zalor_model::AttachmentKind;
use zalor_model::ConvId;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::State;

/// The gradient `(top, bottom)` of a file-type tile, by extension: audio light blue, video
/// purple, documents and archives in their own hue, anything else blue.
pub(super) fn file_tile_colors(ext: &str) -> (Color32, Color32) {
    let (top, bottom) = match ext {
        "mp3" | "aac" | "m4a" | "wav" | "ogg" => ((0x1a, 0xa7, 0xea), (0x5e, 0xcf, 0xf6)),
        "mp4" | "mov" | "mkv" | "webm" | "avi" => ((0x8d, 0x5f, 0xf2), (0x6a, 0x3d, 0xe0)),
        "pdf" => ((0xf0, 0x5a, 0x5a), (0xd9, 0x2e, 0x2e)),
        "doc" | "docx" => ((0x4a, 0x86, 0xf5), (0x2a, 0x5f, 0xe0)),
        "xls" | "xlsx" | "csv" => ((0x3a, 0xc0, 0x6c), (0x1c, 0x9a, 0x4c)),
        "ppt" | "pptx" => ((0xf5, 0x84, 0x4a), (0xe8, 0x5f, 0x1c)),
        "zip" | "rar" | "7z" | "gz" => ((0x9a, 0x78, 0x6a), (0x75, 0x52, 0x46)),
        _ => ((0x4d, 0x8f, 0xff), (0x1f, 0x6b, 0xf0)),
    };
    let c = |(r, g, b)| Color32::from_rgb(r, g, b);
    (c(top), c(bottom))
}

/// "☁ In cloud" after a file's size on the My Cloud chat. `max_x` is where the save button
/// begins: the words are left out when they do not fit before it, the icon too.
pub(super) fn paint_in_cloud(painter: &egui::Painter, detail: Rect, max_x: f32, color: Color32) {
    let icon = painter.layout_no_wrap(
        extras::icons::CLOUD_CHECK.to_owned(),
        FontId::proportional(size::ICON),
        color,
    );
    let words = painter.layout_no_wrap(
        t("parts.in_cloud").to_owned(),
        theme::regular(text::SMALL),
        color,
    );
    let mut x = detail.max.x + 8.0;
    for part in [icon, words] {
        let width = part.size().x;
        if x + width > max_x {
            return;
        }
        let at = Pos2::new(x, detail.center().y - part.size().y / 2.0);
        painter.galley(at, part, color);
        x += width + 4.0;
    }
}

/// A mouse drags a file that was downloaded to another app (Android).
fn drag_out(ui: &Ui, state: &State, conv: &ConvId, url: &str, card: Rect) {
    if let Some(platform) = crate::platform::get().filter(|p| p.drags_out())
        && !state.sharing_blocked(conv)
        && let Some(path) = state.downloaded_path(url)
        && crate::platform::outward::drag_started(ui, card)
    {
        platform.drag_out(crate::platform::outward::Dragged::File(path.into()));
    }
}

/// A file or voice-message card: type tile, name, size or duration, and a save button. A click
/// on the card downloads the file and opens it with the system's app (a voice message plays in
/// the default player).
#[expect(
    clippy::too_many_lines,
    reason = "one card: tile, name, detail and two click targets"
)]
pub(super) fn paint_file_card(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    rect: Rect,
    response: &egui::Response,
    cloud: bool,
) -> Vec<LogAction> {
    let mut actions = Vec::new();
    let MessageBody::Attachment(a) = &m.body else {
        return actions;
    };
    let p = theme::palette(ui);
    let painter = ui.painter();
    let voice = a.kind == AttachmentKind::Voice;
    let ext = a
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| e.len() <= 4 && !a.folder)
        .unwrap_or_default();
    // A 38×48 file-type tile, as tall as the card.
    let tile = Rect::from_min_size(rect.min, vec2(38.0, rect.height()));
    if let Some(url) = &a.url
        && state.is_expired(url)
        && state.downloaded_path(url).is_none()
    {
        crate::expired_ui::file_card(ui, a, rect, tile, response);
        return actions;
    }
    let voice_look = a
        .url
        .as_deref()
        .filter(|_| voice)
        .map_or(crate::voice::Look::Idle, |u| crate::voice::look(ui, u));
    let downloading = voice_look == crate::voice::Look::Loading
        || a.url.as_deref().is_some_and(|u| state.is_downloading(u));
    // The original client's picture of the file type stands for tile and label; not under the
    // progress ring, which is white.
    let pictured =
        !voice && !downloading && crate::zalo_icons::paint_file(painter, tile, &ext, a.folder);
    if voice {
        painter.circle_filled(tile.center(), tile.width() / 2.0, p.primary_fill);
    } else if !pictured {
        extras::paint_file_tile(painter, tile, file_tile_colors(&ext));
    }
    let progress = a.url.as_deref().and_then(|u| state.transfer(u));
    if downloading {
        crate::transfer_ui::ring(
            ui,
            tile.center(),
            11.0,
            progress,
            crate::tokens::overlay::FG,
        );
    } else if !pictured {
        let (label, font) = if voice {
            let icon = if voice_look == crate::voice::Look::Playing {
                extras::icons::PAUSE
            } else {
                icons::PLAY
            };
            (icon.to_owned(), FontId::proportional(size::ICON))
        } else if a.folder {
            (icons::FOLDER.to_owned(), FontId::proportional(size::ICON))
        } else if ext.is_empty() {
            (icons::FILE.to_owned(), FontId::proportional(size::ICON))
        } else {
            (
                ext.to_uppercase(),
                theme::regular(if ext.len() > 3 {
                    text::BADGE
                } else {
                    text::SMALL
                }),
            )
        };
        painter.text(
            tile.center(),
            Align2::CENTER_CENTER,
            label,
            font,
            crate::tokens::overlay::FG,
        );
    }
    let text_left = tile.max.x + 8.0;
    let text_width = (rect.max.x - 32.0 - text_left).max(20.0);
    if voice {
        actions.extend(crate::voice::paint(
            ui,
            rect,
            tile,
            // For a finger, clear of the 44 pt button at the card's right.
            rect.max.x - input_mode::target(ui.ctx(), 28.0) - 4.0,
            m.uid,
            // Kept for the desktop's media controls, which a hidden chat stays out of.
            if state.active().is_some_and(|c| state.is_hidden(c)) {
                ""
            } else {
                state.display_name(&m.sender)
            },
            a,
        ));
    } else {
        let mut name =
            crate::emoji_art::single_line(a.title(), theme::semibold(text::BODY), p.text);
        name.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        let name = painter.layout_job(name);
        crate::emoji_art::paint_galley(
            painter,
            Pos2::new(text_left, rect.min.y + 2.0),
            &name,
            p.text,
        );
        // "Downloading 45% · 1.20 MB / 2.66 MB" while it comes, "Cancelled" after a cancel.
        let line = a
            .url
            .as_deref()
            .and_then(|u| crate::transfer_ui::status_line(state, u))
            .unwrap_or_else(|| {
                let detail = parts::file_detail(a);
                // PC `STR_FILE_DOWNLOAD_SUCCESS_STATUS`, for what was saved or opened.
                match &a.url {
                    Some(u) if state.downloaded_path(u).is_some() => {
                        format!("{detail} · {}", t("parts.on_device"))
                    }
                    Some(_) if !cloud && !a.folder => {
                        match parts::expiry_note(m.ts, a.size, crate::time_fmt::now()) {
                            // A narrow card keeps the date and drops the size.
                            Some(note) => {
                                let both = format!("{detail} · {note}");
                                let font = theme::regular(text::SMALL);
                                let wide = painter
                                    .layout_no_wrap(both.clone(), font, p.text_secondary)
                                    .size()
                                    .x;
                                if wide > text_width { note } else { both }
                            }
                            None => detail,
                        }
                    }
                    _ => detail,
                }
            });
        let job = |size: f32| {
            egui::text::LayoutJob::simple_singleline(
                line.clone(),
                theme::regular(size),
                p.text_secondary,
            )
        };
        // A line a little too long for a narrow card is set smaller before it is cut.
        let fits = painter.layout_job(job(13.0)).size().x <= text_width;
        let mut job = job(if fits { 13.0 } else { 11.0 });
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        let line = painter.layout_job(job);
        let detail =
            Align2::LEFT_BOTTOM.anchor_size(Pos2::new(text_left, rect.max.y - 4.0), line.size());
        painter.galley(detail.min, line, p.text_secondary);
        if cloud {
            paint_in_cloud(painter, detail, text_left + text_width, p.text_secondary);
        } else if a
            .url
            .as_deref()
            .is_some_and(|u| state.downloaded_path(u).is_none())
            && response.hovered()
            && ui.rect_contains_pointer(detail)
        {
            let days = zalor_model::retention::keep_days(a.size).to_string();
            response
                .clone()
                .on_hover_text(tf("parts.expiry_tip", &[("days", &days)]));
        }
    }
    let Some(url) = &a.url else {
        return actions;
    };
    drag_out(ui, state, conv, url, rect);
    if voice
        && input_mode::is_touch(ui.ctx())
        && crate::voice_text_ui::offers_button(state, conv, &m.body)
    {
        return actions;
    }
    // A 24 px framed button at the card's bottom-right corner.
    let button = Rect::from_min_max(rect.max - Vec2::splat(24.0), rect.max);
    // While the file downloads the button cancels it, as on the PC.
    let running = !voice && state.is_downloading(url);
    // For a finger, 44 pt from the same corner: up and left, clear of what hangs under the bubble.
    let side = input_mode::target(ui.ctx(), button.width());
    let target = Rect::from_min_max(rect.max - Vec2::splat(side), rect.max);
    let save = ui
        .interact(target, ui.scope_id().with(("save", m.uid)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if running {
            t("transfer.cancel")
        } else {
            t("common.save_downloads")
        });
    crate::components::named(&save, || {
        let what = t(if running {
            "transfer.cancel"
        } else {
            "common.save_downloads"
        });
        what.to_owned()
    });
    painter.rect(
        button,
        CornerRadius::same(radius::CONTROL),
        if save.hovered() {
            p.row_hover
        } else {
            p.surface
        },
        Stroke::new(1.0, p.divider),
        egui::StrokeKind::Inside,
    );
    painter.text(
        button.center(),
        Align2::CENTER_CENTER,
        if running {
            icons::X
        } else {
            icons::DOWNLOAD_SIMPLE
        },
        FontId::proportional(if running {
            size::ICON
        } else {
            size::ICON_LARGE
        }),
        if save.hovered() { p.primary } else { p.text },
    );
    if save.clicked() && running {
        actions.push(LogAction::CancelDownload { url: url.clone() });
    } else if save.clicked() {
        actions.push(LogAction::SaveFile {
            url: url.clone(),
            name: a.name.clone(),
        });
    } else if !voice
        && response.hovered()
        && ui.rect_contains_pointer(rect)
        && !ui.rect_contains_pointer(target)
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            actions.push(LogAction::OpenFile {
                url: url.clone(),
                name: a.name.clone(),
            });
        }
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a narrow card the words are dropped, never painted under the save button.
    #[test]
    fn the_cloud_line_stays_clear_of_the_button() {
        for room in [0.0, 30.0, 70.0, 400.0] {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            crate::theme::apply(&ctx);
            let detail = Rect::from_min_size(Pos2::new(10.0, 10.0), egui::vec2(40.0, 14.0));
            let max_x = detail.max.x + room;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::i18n::with_lang(crate::i18n::Lang::Vi, || {
                    paint_in_cloud(ui.painter(), detail, max_x, Color32::WHITE);
                });
            });
            out.textures_delta.clear();
            let painted: Vec<f32> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.pos.x + t.galley.size().x),
                    _ => None,
                })
                .collect();
            assert!(
                painted.iter().all(|end| *end <= max_x),
                "{room}: {painted:?}"
            );
            assert_eq!(painted.len() == 2, room >= 400.0, "{room}: {painted:?}");
        }
    }
}
