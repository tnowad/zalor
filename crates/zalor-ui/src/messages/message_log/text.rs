//! Body text: layout jobs, links and search highlights.

use super::layout::RowLayout;
use super::metrics::BODY_LINE;
use super::metrics::BODY_SIZE;
use super::{highlight_id, seek_id};
use crate::i18n::t;
use crate::icons;
use crate::log_extras as extras;
use crate::log_extras::Highlight;
use crate::theme;
use crate::theme::Palette;
use crate::tokens::radius;
use egui::Color32;
use egui::FontId;
use egui::Galley;
use egui::Pos2;
use egui::Rect;
use egui::Stroke;
use egui::TextFormat;
use egui::Ui;
use egui::text::LayoutJob;
use egui::vec2;
use std::ops::Range;
use std::sync::Arc;
use zalor_model::MessageBody;
use zalor_model::e2ee::{GROUP_UNREADABLE_TEXT, UNREADABLE_TEXT};

/// The other side changed the chat's theme: shown as a system line.
pub(super) fn is_theme_change(body: &MessageBody) -> bool {
    matches!(body, MessageBody::Unsupported { msg_type } if msg_type == "chat.sync.theme")
}

/// The text of a [`Visual::Text`] body, and whether it is a muted (italic, grey) line.
pub(super) fn body_text(body: &MessageBody) -> (String, bool) {
    match body {
        // What this computer could not decrypt is kept as the app's sentence.
        MessageBody::Text(t) if t == UNREADABLE_TEXT || t == GROUP_UNREADABLE_TEXT => {
            (crate::system_line::localize(t), true)
        }
        MessageBody::Text(t) => (t.clone(), false),
        MessageBody::RichText(r) => (r.text.clone(), false),
        MessageBody::Call(c) => (
            format!("{} {}", icons::PHONE, crate::call_text::describe(c)),
            false,
        ),
        MessageBody::Recalled => (t("recall.placeholder").to_owned(), true),
        MessageBody::Unsupported { msg_type } if msg_type == "chat.vanish" => {
            (t("vanish.deleted").to_owned(), true)
        }
        MessageBody::Unsupported { msg_type } => {
            let known = match msg_type.as_str() {
                "chat.video.memo" => "msg.video_memo",
                "chat.video.live.msg" => "msg.live_video",
                "chat.livelocation" => "msg.live_location",
                _ => return (zalor_model::unsupported_text(msg_type), true),
            };
            (t(known).to_owned(), true)
        }
        other => (crate::system_line::localize(&other.preview_text()), false),
    }
}

/// Byte ranges of the links in `text`: `http://`, `https://` and `www.` up to whitespace, without
/// trailing punctuation.
pub(crate) fn find_links(text: &str) -> Vec<Range<usize>> {
    // Most messages have no link: skip the per-word scan for them.
    let marker = text.contains("://")
        || text
            .as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"www."));
    if !marker {
        return Vec::new();
    }
    let mut links = Vec::new();
    let mut start = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let trimmed = word.trim_end();
        let lower = trimmed.to_ascii_lowercase();
        let offset = ["https://", "http://", "www."]
            .iter()
            .filter_map(|scheme| lower.find(scheme))
            .min();
        if let Some(offset) = offset
            && (offset == 0 || !trimmed.as_bytes()[offset - 1].is_ascii_alphanumeric())
        {
            let link = trimmed[offset..]
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"', '>']);
            let bare = ["https://", "http://", "www."]
                .iter()
                .any(|s| link.eq_ignore_ascii_case(s));
            if !bare {
                links.push(start + offset..start + offset + link.len());
            }
        }
        start += word.len();
    }
    links
}

/// The URL to open for a link found by [`find_links`].
pub(crate) fn link_url(link: &str) -> String {
    if link
        .get(..4)
        .is_some_and(|w| w.eq_ignore_ascii_case("www."))
    {
        format!("https://{link}")
    } else {
        link.to_owned()
    }
}

pub(super) fn text_format(font: FontId, color: Color32) -> TextFormat {
    TextFormat {
        font_id: font,
        color,
        ..Default::default()
    }
}

/// Applies the "Text size in conversations" setting: every section's font and line height.
pub(super) fn scale_text(job: &mut LayoutJob, scale: f32) {
    if (scale - 1.0).abs() < f32::EPSILON && (crate::theme::text_scale() - 1.0).abs() < 0.001 {
        return;
    }
    for section in &mut job.sections {
        let f = &mut section.format;
        // The fonts came from `theme`, which already did the system's part; line heights
        // are plain numbers.
        f.font_id.size *= scale / crate::theme::text_scale();
        f.line_height = f.line_height.map(|h| h * scale);
    }
}

/// The body as a layout job (15 px on 22 px lines), with links in the accent colour. Returns the job and
/// the links' character ranges.
pub(super) fn body_job(
    text: &str,
    p: &Palette,
    max_width: f32,
) -> (LayoutJob, Vec<(Range<usize>, String)>) {
    let normal = TextFormat {
        line_height: Some(BODY_LINE),
        ..text_format(theme::regular(BODY_SIZE), p.text)
    };
    // Links in the accent colour; the reference underlines them only on hover.
    let link = TextFormat {
        color: p.primary,
        ..normal.clone()
    };
    let mut job = LayoutJob::default();
    let mut links = Vec::new();
    let mut at = 0;
    for range in find_links(text) {
        crate::emoji_art::append_text(&mut job, &text[at..range.start], 0.0, &normal);
        // Counted in the laid-out text: an emoticon takes more characters than its spelling.
        let chars_before = job.text.chars().count();
        job.append(&text[range.clone()], 0.0, link.clone());
        let chars = text[range.clone()].chars().count();
        links.push((
            chars_before..chars_before + chars,
            link_url(&text[range.clone()]),
        ));
        at = range.end;
    }
    crate::emoji_art::append_text(&mut job, &text[at..], 0.0, &normal);
    job.wrap.max_width = max_width;
    (job, links)
}

/// Font size at which a sprite is 40 points (sprites are 1.25 times the font: 40 px, `.emoji-sizer.larger`).
pub(super) const BIG_EMOJI_FONT: f32 = 32.0;

/// The layout of a message that is only emoji (Unicode or emoticons) and whitespace, drawn large;
/// `None` for any other body.
pub(super) fn big_emoji_job(body: &MessageBody, p: &Palette, max_width: f32) -> Option<LayoutJob> {
    let text = match body {
        MessageBody::Text(t) => t.as_str(),
        MessageBody::RichText(r) => r.text.as_str(),
        _ => return None,
    };
    crate::emoji_art::only_emoji(text)?;
    let format = TextFormat {
        line_height: Some(BIG_EMOJI_FONT * BODY_LINE / BODY_SIZE),
        ..text_format(theme::regular(BIG_EMOJI_FONT), p.text)
    };
    let mut job = LayoutJob::default();
    crate::emoji_art::append_text(&mut job, text.trim(), 0.0, &format);
    job.wrap.max_width = max_width;
    Some(job)
}

/// Gives every section of `job` the reference's line height for its size (CSS `line-height`:
/// egui centres the glyphs in it, like CSS half-leading), and drops the underline of links,
/// which the reference only shows on hover.
pub(super) fn css_lines(job: &mut LayoutJob, p: &Palette) {
    for section in &mut job.sections {
        let f = &mut section.format;
        f.line_height = Some(f.font_id.size * BODY_LINE / BODY_SIZE);
        if f.color == p.primary && f.underline.color == p.primary {
            f.underline = Stroke::NONE;
        }
    }
}

/// A one-line label with a CSS line height.
pub(super) fn line_job(text: &str, font: FontId, color: Color32, line: f32) -> LayoutJob {
    let mut job = crate::emoji_art::single_line(text, font, color);
    for section in &mut job.sections {
        section.format.line_height = Some(line);
    }
    job
}

/// Where the pointer is over the widget, or was when it clicked: the lift of a finger takes
/// the pointer away in the same frame as the click.
pub(super) fn pointed_at(response: &egui::Response) -> Option<Pos2> {
    response.hover_pos().or_else(|| {
        response
            .clicked()
            .then(|| response.interact_pointer_pos())
            .flatten()
    })
}

/// Links in a text body: pointer cursor on hover, open on click.
pub(super) fn open_links(ui: &Ui, layout: &RowLayout, body_pos: Pos2, response: &egui::Response) {
    // Enter on a message with one link opens it; with more there is no telling which.
    if let [(_, url)] = layout.links.as_slice()
        && response.has_focus()
        && response.clicked()
        && response.interact_pointer_pos().is_none()
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    if !layout.links.is_empty()
        && let Some(pointer) = pointed_at(response)
        && Rect::from_min_size(body_pos, layout.body.size()).contains(pointer)
    {
        let index = layout.body.cursor_from_pos(pointer - body_pos).index.0;
        if let Some((_, url)) = layout.links.iter().find(|(r, _)| r.contains(&index)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if response.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }
}

/// Brings the match at `rect` into view if the search has just moved to its message: a long
/// one is jumped to by its top, and the match may be far below.
fn seek(ui: &Ui, rect: Rect, uid: u64) {
    if ui.data(|d| d.get_temp::<Option<u64>>(seek_id())) != Some(Some(uid)) {
        return;
    }
    ui.data_mut(|d| d.insert_temp(seek_id(), None::<u64>));
    if !ui.clip_rect().contains_rect(rect) {
        let now = egui::style::ScrollAnimation::none();
        ui.scroll_to_rect_animation(rect, Some(egui::Align::Center), now);
        ui.ctx().request_repaint();
    }
}

/// Paints the open search's matches behind the text of `galley` drawn at `pos`.
pub(super) fn paint_highlight(ui: &Ui, galley: &Galley, pos: Pos2, uid: u64) {
    let Some(Some(highlight)) = ui.data(|d| d.get_temp::<Option<Arc<Highlight>>>(highlight_id()))
    else {
        return;
    };
    if highlight.query.trim().is_empty() {
        return;
    }
    let color = extras::highlight_colors(ui, highlight.current == Some(uid));
    let rects = extras::highlight_rects(galley, &highlight.query);
    if let Some(first) = rects.first() {
        seek(ui, first.translate(pos.to_vec2()), uid);
    }
    for rect in rects {
        ui.painter().rect_filled(
            rect.translate(pos.to_vec2()).expand2(vec2(1.0, 0.0)),
            radius::HAIR,
            color,
        );
    }
}
