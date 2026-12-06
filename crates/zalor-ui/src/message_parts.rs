//! The parts of a message bubble beyond plain text (docs/re/message-types.md): formatted text,
//! reply quotes, photo albums, video posters, voice and file cards, and the cards of links,
//! contacts, locations, polls and to-dos. `message_log` measures rows with the `*_layout`
//! functions here (before any picture loads) and paints them with the `paint_*` ones.

// Album cells and rows are counted in single digits; their `f32` conversions are exact.
#![allow(clippy::cast_precision_loss)]

use std::ops::Range;
use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Sense, Stroke, TextFormat,
    Ui, Vec2, vec2,
};
use zalor_model::{
    Attachment, AttachmentKind, Message, MessageBody, Quote, State, TextSpan, TextStyle,
    format_duration,
};

use crate::image_viewer::{self, ViewerItem};
use crate::message_log::{LogAction, find_links, human_size, link_url};
use crate::theme::{self, Palette};
use crate::{avatar, icons, media};

/// Height of a reply quote block inside a bubble, and its gap to the text.
pub(crate) const QUOTE_HEIGHT: f32 = 44.0;
pub(crate) const QUOTE_GAP: f32 = 6.0;
/// Gap between album cells.
const ALBUM_GAP: f32 = 2.0;
const ALBUM_MAX_WIDTH: f32 = 360.0;
const CARD_WIDTH: f32 = 300.0;
const TILE: f32 = 40.0;
const PLAY: f32 = 52.0;

// ---- formatted text ----------------------------------------------------------------------------

fn base_format(p: &Palette) -> TextFormat {
    TextFormat {
        font_id: theme::regular(15.0),
        color: p.text,
        ..Default::default()
    }
}

fn apply_style(f: &mut TextFormat, style: &TextStyle, p: &Palette) {
    match style {
        TextStyle::Bold => f.font_id = theme::semibold(f.font_id.size),
        TextStyle::Italic => f.italics = true,
        TextStyle::Underline => f.underline = Stroke::new(1.0, f.color),
        TextStyle::Strike => f.strikethrough = Stroke::new(1.0, f.color),
        TextStyle::Color(rgb) => {
            f.color = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, *rgb as u8);
        }
        TextStyle::Size(size) => {
            // Zalo's classes: 13 small, 18 big; the log's base is 15.
            let size = f32::from(*size).clamp(11.0, 24.0) + 2.0;
            f.font_id.size = size;
        }
        TextStyle::Mention(_) => {
            f.color = p.primary;
            f.font_id = theme::semibold(f.font_id.size);
        }
    }
}

/// `text` as a layout job with its styles and mentions, and links in the accent colour and
/// underlined. Returns the job and the links' character ranges with their URLs.
pub(crate) fn rich_job(
    text: &str,
    spans: &[TextSpan],
    p: &Palette,
    max_width: f32,
) -> (LayoutJob, Vec<(Range<usize>, String)>) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let base = base_format(p);
    let mut formats = vec![base; chars.len()];
    for span in spans {
        let end = (span.start + span.len).min(formats.len());
        for f in formats.iter_mut().take(end).skip(span.start) {
            apply_style(f, &span.style, p);
        }
    }
    let mut links = Vec::new();
    for range in find_links(text) {
        let first = chars.partition_point(|(b, _)| *b < range.start);
        let last = chars.partition_point(|(b, _)| *b < range.end);
        for f in &mut formats[first..last] {
            f.color = p.primary;
            f.underline = Stroke::new(1.0, p.primary);
        }
        links.push((first..last, link_url(&text[range])));
    }
    let mut job = LayoutJob::default();
    let mut run_start = 0;
    for i in 1..=chars.len() {
        if i == chars.len() || formats[i] != formats[run_start] {
            let from = chars[run_start].0;
            let to = chars.get(i).map_or(text.len(), |(b, _)| *b);
            job.append(&text[from..to], 0.0, formats[run_start].clone());
            run_start = i;
        }
    }
    job.wrap.max_width = max_width;
    (job, links)
}

/// A secondary, italic line (recalled and unsupported messages).
pub(crate) fn muted_job(text: &str, p: &Palette, max_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.append(
        text,
        0.0,
        TextFormat {
            font_id: theme::regular(14.0),
            color: p.text_secondary,
            italics: true,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width;
    job
}

// ---- reply quote -------------------------------------------------------------------------------

pub(crate) fn quote_of(body: &MessageBody) -> Option<&Quote> {
    match body {
        MessageBody::Rich(r) => r.quote.as_ref(),
        _ => None,
    }
}

/// The quote block: an accent bar, the quoted sender and one line of the quoted text, and a
/// thumbnail of quoted media. A click scrolls nowhere yet; it is informative.
pub(crate) fn paint_quote(ui: &Ui, state: &State, quote: &Quote, rect: Rect) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), p.input_bg);
    painter.rect_filled(
        Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
        CornerRadius::same(2),
        p.primary,
    );
    let mut text_left = rect.min.x + 10.0;
    if let Some(url) = &quote.thumb_url {
        let thumb =
            Rect::from_min_size(rect.min + vec2(8.0, 4.0), Vec2::splat(rect.height() - 8.0));
        if let Some(texture) = media::texture(ui, state, url) {
            egui::Image::new(&texture)
                .corner_radius(3.0)
                .paint_at(ui, thumb);
        } else {
            painter.rect_filled(thumb, CornerRadius::same(3), p.divider);
        }
        text_left = thumb.max.x + 8.0;
    }
    let width = (rect.max.x - text_left - 6.0).max(10.0);
    let name = quote
        .sender
        .as_ref()
        .map_or("Reply", |s| state.display_name(s));
    let line = |text: String, font: FontId, color: Color32| {
        let mut job = LayoutJob::simple_singleline(text, font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        painter.layout_job(job)
    };
    let header = line(
        format!("{} {name}", icons::ARROW_BEND_UP_LEFT),
        theme::semibold(12.0),
        p.text_secondary,
    );
    let body = line(
        quote.text.lines().next().unwrap_or_default().to_owned(),
        theme::regular(13.0),
        p.text,
    );
    painter.galley(
        Pos2::new(text_left, rect.min.y + 4.0),
        header,
        Color32::PLACEHOLDER,
    );
    painter.galley(
        Pos2::new(text_left, rect.max.y - 4.0 - body.size().y),
        body,
        Color32::PLACEHOLDER,
    );
}

// ---- albums ------------------------------------------------------------------------------------

/// Columns and cell side of an album of `count` photos `width` wide.
pub(crate) fn album_grid(count: usize, width: f32) -> (usize, f32) {
    let cols = match count {
        0 | 1 => 1,
        2 | 4 => 2,
        _ => 3,
    };
    let cell = ((width - ALBUM_GAP * (cols - 1) as f32) / cols as f32).floor();
    (cols, cell)
}

/// The size of an album grid of `count` photos in a bubble up to `max_width` wide.
pub(crate) fn album_size(count: usize, max_width: f32) -> Vec2 {
    let width = max_width.min(ALBUM_MAX_WIDTH);
    let (cols, cell) = album_grid(count, width);
    let rows = count.div_ceil(cols);
    vec2(
        cell * cols as f32 + ALBUM_GAP * (cols - 1) as f32,
        cell * rows as f32 + ALBUM_GAP * rows.saturating_sub(1) as f32,
    )
}

/// The attachment of a photo, GIF or video message.
pub(crate) fn picture_attachment(m: &Message) -> Option<&Attachment> {
    match &m.body {
        MessageBody::Attachment(a) if a.kind.picture_size().is_some() => Some(a),
        _ => None,
    }
}

/// The album a message belongs to, if it is a photo of one.
pub(crate) fn album_id(m: &Message) -> Option<&str> {
    match &m.body {
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Image { .. },
            album: Some(album),
            ..
        }) => Some(&album.id),
        _ => None,
    }
}

/// Draws `texture` cropped to fill `rect` (centre crop, like a grid thumbnail).
fn paint_cover(ui: &Ui, texture: &egui::TextureHandle, rect: Rect, radius: f32) {
    let size = texture.size_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return;
    }
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let shown = vec2(
        rect.width() / (size.x * scale),
        rect.height() / (size.y * scale),
    );
    let uv = Rect::from_center_size(Pos2::new(0.5, 0.5), shown);
    egui::Image::new(texture)
        .uv(uv)
        .corner_radius(radius)
        .paint_at(ui, rect);
}

fn placeholder(ui: &Ui, rect: Rect, icon: &str, radius: u8) {
    let p = theme::palette(ui);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius), p.input_bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(28.0),
        p.text_secondary,
    );
}

/// The conversation's pictures for the viewer, and the index of `url` among them.
pub(crate) fn viewer_items(state: &State, url: &str) -> (Vec<ViewerItem>, usize) {
    let mut items = Vec::new();
    if let Some(window) = state.active().and_then(|c| state.messages(c)) {
        for m in window.iter() {
            if let MessageBody::Attachment(a) = &m.body
                && matches!(
                    a.kind,
                    AttachmentKind::Image { .. } | AttachmentKind::Gif { .. }
                )
                && let Some(full) = a.viewer_url()
            {
                items.push(ViewerItem {
                    url: full.to_owned(),
                    name: picture_name(a, full),
                });
            }
        }
    }
    let index = items.iter().position(|i| i.url == url);
    if index.is_none() {
        items.push(ViewerItem {
            url: url.to_owned(),
            name: file_name_of(url, "jpg"),
        });
    }
    let index = index.unwrap_or(items.len() - 1);
    (items, index)
}

/// The last path segment of `url`, or `image.<ext>`.
fn file_name_of(url: &str, ext: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let last = path.rsplit('/').next().unwrap_or_default();
    if last.contains('.') && last.len() <= 80 {
        last.to_owned()
    } else {
        format!("image.{ext}")
    }
}

fn picture_name(a: &Attachment, url: &str) -> String {
    let ext = if matches!(a.kind, AttachmentKind::Gif { .. }) {
        "gif"
    } else {
        "jpg"
    };
    file_name_of(url, ext)
}

/// Opens the viewer on the picture of `a`.
pub(crate) fn open_viewer(ui: &Ui, state: &State, a: &Attachment) {
    if let Some(url) = a.viewer_url() {
        let (items, index) = viewer_items(state, url);
        image_viewer::open(ui.ctx(), items, index);
    }
}

/// An album grid: each photo cropped to a square cell; a click opens the viewer on it.
pub(crate) fn paint_album(ui: &Ui, state: &State, group: &[&Message], rect: Rect, uid: u64) {
    let (cols, cell) = album_grid(group.len(), rect.width());
    for (i, m) in group.iter().enumerate() {
        let Some(a) = picture_attachment(m) else {
            continue;
        };
        let (row, col) = (i / cols, i % cols);
        let cell_rect = Rect::from_min_size(
            rect.min
                + vec2(
                    col as f32 * (cell + ALBUM_GAP),
                    row as f32 * (cell + ALBUM_GAP),
                ),
            Vec2::splat(cell),
        );
        match a.preview_url().and_then(|u| media::texture(ui, state, u)) {
            Some(texture) => paint_cover(ui, &texture, cell_rect, 4.0),
            None => placeholder(ui, cell_rect, icons::IMAGE, 4),
        }
        let response = ui
            .interact(
                cell_rect,
                ui.scope_id().with(("album", uid, i)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            open_viewer(ui, state, a);
        }
    }
}

// ---- videos ------------------------------------------------------------------------------------

/// A duration as a pill on the picture's corner.
fn duration_pill(ui: &Ui, anchor: Pos2, text: &str) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), theme::semibold(12.0), Color32::WHITE);
    let rect = Rect::from_min_size(
        anchor - vec2(galley.size().x + 12.0 + 6.0, galley.size().y + 4.0 + 6.0),
        galley.size() + vec2(12.0, 4.0),
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::same(8), Color32::from_black_alpha(150));
    ui.painter()
        .galley(rect.min + vec2(6.0, 2.0), galley, Color32::PLACEHOLDER);
}

/// A video: the poster, a play button and the duration. A click downloads the video and opens
/// it in the system's player.
pub(crate) fn paint_video(
    ui: &Ui,
    state: &State,
    m: &Message,
    rect: Rect,
    response: &egui::Response,
) -> Vec<LogAction> {
    let MessageBody::Attachment(a) = &m.body else {
        return Vec::new();
    };
    match a.preview_url().and_then(|u| media::texture(ui, state, u)) {
        Some(texture) => paint_cover(ui, &texture, rect, 6.0),
        None => {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), Color32::from_gray(40));
        }
    }
    let downloading = a.url.as_deref().is_some_and(|u| state.is_downloading(u));
    let center = rect.center();
    ui.painter()
        .circle_filled(center, PLAY / 2.0, Color32::from_black_alpha(140));
    if downloading {
        egui::Spinner::new()
            .color(Color32::WHITE)
            .paint_at(ui, Rect::from_center_size(center, Vec2::splat(24.0)));
    } else {
        ui.painter().text(
            center + vec2(2.0, 0.0),
            Align2::CENTER_CENTER,
            icons::PLAY,
            FontId::proportional(24.0),
            Color32::WHITE,
        );
    }
    if a.duration_ms > 0 {
        duration_pill(ui, rect.max, &format_duration(a.duration_ms / 1000));
    }
    let mut actions = Vec::new();
    if let Some(url) = &a.url
        && response.hovered()
        && ui.rect_contains_pointer(rect)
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

/// The secondary line of a file or voice card.
pub(crate) fn file_detail(a: &Attachment) -> String {
    match a.kind {
        AttachmentKind::Voice if a.duration_ms > 0 => {
            format!("Voice message · {}", format_duration(a.duration_ms / 1000))
        }
        AttachmentKind::Voice => "Voice message".to_owned(),
        AttachmentKind::Video { .. } => format!("{} · Video", human_size(a.size)),
        _ if a.size > 0 => human_size(a.size),
        _ => "File".to_owned(),
    }
}

// ---- cards -------------------------------------------------------------------------------------

/// What leads a card: an icon tile or a person's avatar.
#[derive(Clone, Debug)]
pub(crate) enum Lead {
    Icon(&'static str, Color32),
    Avatar { name: String, url: Option<String> },
}

/// A measured card (link preview, contact, location, poll, to-do).
pub(crate) struct CardLayout {
    pub size: Vec2,
    /// A picture across the top (link previews): URL and height.
    pub banner: Option<(String, f32)>,
    pub lead: Option<Lead>,
    pub title: Option<Arc<Galley>>,
    pub body: Option<Arc<Galley>>,
    pub footer: Option<Arc<Galley>>,
    /// Opened in the browser on click.
    pub target: Option<String>,
}

fn wrapped(
    painter: &Painter,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    rows: usize,
) -> Option<Arc<Galley>> {
    if text.trim().is_empty() {
        return None;
    }
    let mut job = LayoutJob::simple(text.trim().to_owned(), font, color, width);
    job.wrap.max_rows = rows;
    Some(painter.layout_job(job))
}

/// The card of `body`, `None` for bodies that are not cards.
#[expect(clippy::too_many_lines, reason = "one arm per card type")]
pub(crate) fn card_layout(
    painter: &Painter,
    p: &Palette,
    body: &MessageBody,
    max_width: f32,
) -> Option<CardLayout> {
    let width = max_width.clamp(160.0, CARD_WIDTH);
    let text_width = |lead: bool| if lead { width - TILE - 12.0 } else { width };
    let (banner, lead, title, text, footer, target) = match body {
        MessageBody::Link(l) => {
            let banner = l.thumb_url.clone().map(|u| (u, (width * 0.52).round()));
            let footer = if l.site.is_empty() {
                l.url.clone()
            } else {
                l.site.clone()
            };
            let title = if l.title.is_empty() {
                l.url.clone()
            } else {
                l.title.clone()
            };
            let target = (!l.url.is_empty()).then(|| l.url.clone());
            (banner, None, title, l.description.clone(), footer, target)
        }
        MessageBody::Contact(c) => (
            None,
            Some(Lead::Avatar {
                name: c.name.clone(),
                url: c.avatar_url.clone(),
            }),
            c.name.clone(),
            c.detail.clone(),
            "Contact card".to_owned(),
            None,
        ),
        MessageBody::Location(l) => (
            None,
            Some(Lead::Icon(
                icons::MAP_PIN,
                Color32::from_rgb(0xdc, 0x26, 0x26),
            )),
            if l.label.is_empty() {
                "Location".to_owned()
            } else {
                l.label.clone()
            },
            if l.lat.is_empty() {
                String::new()
            } else {
                format!("{}, {}", l.lat, l.lng)
            },
            "Open map".to_owned(),
            (!l.lat.is_empty()).then(|| l.map_url()),
        ),
        MessageBody::Poll(poll) if poll.event.is_none() => (
            None,
            Some(Lead::Icon(icons::CHART_BAR, p.teal)),
            "Poll".to_owned(),
            poll.question.clone(),
            "Vote on your phone".to_owned(),
            None,
        ),
        MessageBody::Todo(t) => (
            None,
            Some(Lead::Icon(
                icons::LIST_CHECKS,
                Color32::from_rgb(0x16, 0xa3, 0x4a),
            )),
            "To-do".to_owned(),
            t.clone(),
            String::new(),
            None,
        ),
        _ => return None,
    };
    let has_lead = lead.is_some();
    let tw = text_width(has_lead);
    let title = wrapped(painter, &title, theme::semibold(14.0), p.text, tw, 2);
    let body = wrapped(
        painter,
        &text,
        theme::regular(13.0),
        p.text_secondary,
        tw,
        4,
    );
    let footer = wrapped(
        painter,
        &footer,
        theme::regular(12.0),
        p.text_secondary,
        tw,
        1,
    );
    let mut text_h = 0.0;
    for g in [&title, &body, &footer].into_iter().flatten() {
        text_h += g.size().y + 2.0;
    }
    let mut height = if has_lead { text_h.max(TILE) } else { text_h };
    if let Some((_, h)) = &banner {
        height += h + 8.0;
    }
    Some(CardLayout {
        size: vec2(width, height.max(TILE)),
        banner,
        lead,
        title,
        body,
        footer,
        target,
    })
}

/// Paints a card measured by [`card_layout`] into `rect`.
pub(crate) fn paint_card(
    ui: &Ui,
    state: &State,
    card: &CardLayout,
    rect: Rect,
    response: &egui::Response,
) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    let mut y = rect.min.y;
    if let Some((url, h)) = &card.banner {
        let banner = Rect::from_min_size(rect.min, vec2(rect.width(), *h));
        match media::texture(ui, state, url) {
            Some(texture) => paint_cover(ui, &texture, banner, 6.0),
            None => placeholder(ui, banner, icons::LINK, 6),
        }
        y = banner.max.y + 8.0;
    }
    let mut x = rect.min.x;
    if let Some(lead) = &card.lead {
        let tile = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(TILE));
        match lead {
            Lead::Icon(icon, color) => {
                painter.rect_filled(tile, CornerRadius::same(8), *color);
                painter.text(
                    tile.center(),
                    Align2::CENTER_CENTER,
                    *icon,
                    FontId::proportional(22.0),
                    Color32::WHITE,
                );
            }
            Lead::Avatar { name, url } => {
                avatar::show(ui, state, tile.center(), TILE, (name, name), url.as_deref());
            }
        }
        x = tile.max.x + 12.0;
    }
    for g in [&card.title, &card.body, &card.footer]
        .into_iter()
        .flatten()
    {
        painter.galley(Pos2::new(x, y), g.clone(), Color32::PLACEHOLDER);
        y += g.size().y + 2.0;
    }
    if let Some(url) = &card.target
        && response.hovered()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }
    let _ = p;
}

// ---- notices -----------------------------------------------------------------------------------

/// A system line, centred and grey.
pub(crate) fn notice_galley(painter: &Painter, p: &Palette, text: &str, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple(
        text.to_owned(),
        theme::regular(13.0),
        p.text_secondary,
        (width * 0.8).max(120.0),
    );
    job.halign = egui::Align::Center;
    painter.layout_job(job)
}

pub(crate) fn notice_text(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Notice(t) => Some(t),
        MessageBody::Poll(p) => p.event.as_deref(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Album, UserId};

    #[test]
    fn album_grids() {
        assert_eq!(album_grid(1, 300.0), (1, 300.0));
        assert_eq!(album_grid(2, 302.0), (2, 150.0));
        assert_eq!(album_grid(4, 302.0).0, 2);
        assert_eq!(album_grid(5, 304.0), (3, 100.0));
        // Two rows of three.
        assert_eq!(album_size(6, 304.0), vec2(304.0, 202.0));
        // Never wider than the album maximum.
        assert!(album_size(3, 2000.0).x <= ALBUM_MAX_WIDTH);
    }

    #[test]
    fn rich_text_runs_follow_styles_mentions_and_links() {
        let text = "Chào @Lan, xem https://ví.dụ nhé";
        let spans = [
            TextSpan {
                start: 0,
                len: 4,
                style: TextStyle::Bold,
            },
            TextSpan {
                start: 5,
                len: 4,
                style: TextStyle::Mention(Some(UserId::new("7"))),
            },
        ];
        let (job, links) = rich_job(text, &spans, &theme::LIGHT, 300.0);
        assert_eq!(job.text, text);
        assert_eq!(links.len(), 1);
        let chars: Vec<char> = text.chars().collect();
        let linked: String = chars[links[0].0.clone()].iter().collect();
        assert_eq!(linked, "https://ví.dụ");
        // Bold "Chào", plain " ", mention "@Lan", plain ", xem ", link, plain " nhé".
        assert_eq!(job.sections.len(), 6);
        assert_eq!(job.sections[2].format.color, theme::LIGHT.primary);
        // Spans past the end are clamped.
        let (job, _) = rich_job(
            "ab",
            &[TextSpan {
                start: 1,
                len: 9,
                style: TextStyle::Italic,
            }],
            &theme::LIGHT,
            100.0,
        );
        assert!(job.sections.last().is_some_and(|s| s.format.italics));
    }

    #[test]
    fn file_details() {
        let voice = Attachment {
            kind: AttachmentKind::Voice,
            duration_ms: 65_000,
            ..Attachment::default()
        };
        assert_eq!(file_detail(&voice), "Voice message · 1:05");
        let file = Attachment {
            size: 2048,
            ..Attachment::default()
        };
        assert_eq!(file_detail(&file), "2048 B");
        let photo = Attachment {
            kind: AttachmentKind::Image {
                width: 1,
                height: 1,
            },
            album: Some(Album {
                id: "a".into(),
                index: 0,
                total: 2,
            }),
            ..Attachment::default()
        };
        assert_eq!(file_name_of("https://p.test/a/b.jpg?x", "jpg"), "b.jpg");
        assert_eq!(file_name_of("https://p.test/a/b", "gif"), "image.gif");
        assert_eq!(picture_name(&photo, "https://p.test/x"), "image.jpg");
    }
}
