//! The parts of a message bubble beyond plain text (docs/re/message-types.md): formatted text,
//! reply quotes, photo albums, video posters, voice and file cards, and the cards of links,
//! contacts, locations, polls and to-dos. `message_log` measures rows with the `*_layout`
//! functions here (before any picture loads) and paints them with the `paint_*` ones.

// Album cells and rows are counted in single digits; their `f32` conversions are exact.
#![allow(clippy::cast_precision_loss)]

use crate::i18n::{t, tf};
use crate::tokens::overlay;
use crate::tokens::{radius, size, text};
use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Sense, TextFormat, Ui,
    Vec2, vec2,
};
use zalor_model::{
    Attachment, AttachmentKind, Message, MessageBody, ReplyQuote, State, Timestamp, format_duration,
};

use crate::image_viewer::{self, Origin, ViewerItem};
use crate::message_log::LogAction;
use crate::theme::{self, Palette};
use crate::time_fmt;
use crate::{avatar, icons, media};

/// Height of a reply quote block inside a bubble (8 px padding around a 13 px title and line,
/// each on a 19.5 px line, 4 px apart), and its gap to the text.
pub(crate) const QUOTE_HEIGHT: f32 = 59.0;
pub(crate) const QUOTE_GAP: f32 = 4.0;
/// Gap between album cells.
const ALBUM_GAP: f32 = 2.0;
const ALBUM_MAX_WIDTH: f32 = 360.0;
const CARD_WIDTH: f32 = 300.0;
const TILE: f32 = 40.0;
const PLAY: f32 = 52.0;

// ---- formatted text ----------------------------------------------------------------------------

/// A secondary, italic line (recalled and unsupported messages).
pub(crate) fn muted_job(text: &str, p: &Palette, max_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.append(
        text,
        0.0,
        TextFormat {
            font_id: theme::regular(text::BODY),
            color: p.text_secondary,
            italics: true,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width;
    job
}

// ---- reply quote -------------------------------------------------------------------------------

pub(crate) fn quote_of(body: &MessageBody) -> Option<&ReplyQuote> {
    match body {
        MessageBody::RichText(r) => r.quote.as_ref(),
        _ => None,
    }
}

/// The quote block: a 3 px accent bar, the quoted sender and one line of the quoted text, and a
/// thumbnail of quoted media, on the quote tint of an own (`own`) or another's bubble. A click
/// scrolls nowhere yet; it is informative.
pub(crate) fn paint_quote(ui: &Ui, state: &State, quote: &ReplyQuote, rect: Rect, own: bool) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    let fill = if own { p.quote_own } else { p.quote_other };
    painter.rect_filled(
        rect,
        CornerRadius {
            nw: 0,
            sw: 0,
            ne: 3,
            se: 3,
        },
        fill,
    );
    painter.rect_filled(
        Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
        CornerRadius {
            nw: 2,
            sw: 2,
            ne: 0,
            se: 0,
        },
        p.primary,
    );
    let mut text_left = rect.min.x + 11.0;
    if let Some(url) = &quote.thumb_url {
        let side = 40.0_f32.min(rect.height() - 16.0);
        let thumb = Rect::from_min_size(
            Pos2::new(text_left, rect.center().y - side / 2.0),
            Vec2::splat(side),
        );
        if let Some(texture) = media::texture(ui, state, url) {
            egui::Image::new(&texture)
                .corner_radius(radius::HAIR)
                .paint_at(ui, thumb);
        } else {
            painter.rect_filled(thumb, CornerRadius::same(radius::HAIR), p.divider);
        }
        text_left = thumb.max.x + 8.0;
    }
    let width = (rect.max.x - text_left - 8.0).max(10.0);
    let name = quote
        .sender
        .as_ref()
        .map_or(t("common.reply"), |s| state.display_name(s));
    let line = |text: &str, font: FontId, color: Color32| {
        let mut job = LayoutJob::default();
        let format = TextFormat {
            font_id: font,
            color,
            line_height: Some(19.5),
            ..Default::default()
        };
        crate::emoji_art::append_text(&mut job, text, 0.0, &format);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        painter.layout_job(job)
    };
    let name = if quote.msg.as_ref().is_some_and(|m| state.is_unencrypted(m)) {
        format!("{} \u{b7} {name}", t("e2ee.plain_mark"))
    } else {
        name.to_owned()
    };
    let header = line(&name, theme::semibold(text::SMALL), p.text);
    let body = line(
        quote.text.lines().next().unwrap_or_default(),
        theme::regular(text::SMALL),
        p.text_secondary,
    );
    let header_at = Pos2::new(text_left, rect.min.y + 8.0);
    let body_at = Pos2::new(text_left, rect.max.y - 8.0 - body.size().y);
    painter.galley(header_at, header.clone(), Color32::PLACEHOLDER);
    crate::emoji_art::paint(painter, &header, header_at, p.text);
    painter.galley(body_at, body.clone(), Color32::PLACEHOLDER);
    crate::emoji_art::paint(painter, &body, body_at, p.text_secondary);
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
pub(crate) fn paint_cover(ui: &Ui, texture: &egui::TextureHandle, rect: Rect, radius: f32) {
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

pub(crate) fn placeholder(ui: &Ui, rect: Rect, icon: &str, radius: u8) {
    let p = theme::palette(ui);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius), p.input_bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        crate::theme::regular(text::HERO),
        p.text_secondary,
    );
}

/// The conversation's pictures for the viewer, and the index of `url` among them.
pub(crate) fn viewer_items(state: &State, url: &str) -> (Vec<ViewerItem>, usize) {
    let mut items = Vec::new();
    if let Some(conv) = state.active() {
        for pic in state.viewer_pictures(conv) {
            let ext = if pic.gif { "gif" } else { "jpg" };
            items.push(ViewerItem {
                name: file_name_of(&pic.url, ext),
                thumb_url: pic.thumb_url,
                origin: Some(Origin {
                    conv: conv.clone(),
                    uid: pic.uid,
                    msg: pic.msg,
                    sender: state.display_name(&pic.sender).to_owned(),
                    time: crate::time_fmt::local_naive(pic.ts)
                        .map(|t| crate::locale_fmt::clock_date(&t))
                        .unwrap_or_default(),
                }),
                url: pic.url,
            });
        }
    }
    let index = items.iter().position(|i| i.url == url);
    if index.is_none() {
        items.push(ViewerItem {
            url: url.to_owned(),
            name: file_name_of(url, "jpg"),
            thumb_url: url.to_owned(),
            origin: None,
        });
    }
    let index = index.unwrap_or(items.len() - 1);
    (items, index)
}

/// The last path segment of `url`, or `image.<ext>`.
pub(crate) fn file_name_of(url: &str, ext: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let last = path.rsplit('/').next().unwrap_or_default();
    if last.contains('.') && last.len() <= 80 {
        last.to_owned()
    } else {
        format!("image.{ext}")
    }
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
        crate::components::named(&response, || {
            format!("{} {}", crate::i18n::t("common.photo"), i + 1)
        });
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
            .layout_no_wrap(text.to_owned(), theme::semibold(text::CAPTION), overlay::FG);
    let rect = Rect::from_min_size(
        anchor - vec2(galley.size().x + 12.0 + 6.0, galley.size().y + 4.0 + 6.0),
        galley.size() + vec2(12.0, 4.0),
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius::CARD), overlay::SHADE);
    ui.painter()
        .galley(rect.min + vec2(6.0, 2.0), galley, Color32::PLACEHOLDER);
}

/// A video: the poster, a play button and the duration. A click plays it in the app (the menu
/// has "Open in system player").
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
    // A video whose own download said it is gone; a lost poster alone does not.
    if a.url.as_deref().is_some_and(|u| state.is_expired(u)) {
        crate::expired_ui::video(ui, rect, response);
        return Vec::new();
    }
    match a.preview_url().and_then(|u| media::texture(ui, state, u)) {
        Some(texture) => paint_cover(ui, &texture, rect, 6.0),
        None => {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(radius::CONTROL), overlay::TILE);
        }
    }
    let moving = a
        .url
        .as_deref()
        .and_then(|u| crate::media::autoplay::tile(ui, u, a.size, rect));
    if let Some(texture) = moving {
        egui::Image::new((texture, rect.size()))
            .corner_radius(CornerRadius::same(radius::CONTROL))
            .paint_at(ui, rect);
    } else {
        let downloading = a.url.as_deref().is_some_and(|u| state.is_downloading(u));
        let center = rect.center();
        ui.painter()
            .circle_filled(center, PLAY / 2.0, overlay::SHADE);
        if downloading {
            let transfer = a.url.as_deref().and_then(|u| state.transfer(u));
            crate::transfer_ui::ring(ui, center, 13.0, transfer, overlay::FG);
        } else {
            ui.painter().text(
                center + vec2(2.0, 0.0),
                Align2::CENTER_CENTER,
                icons::PLAY,
                FontId::proportional(size::ICON_LARGE),
                overlay::FG,
            );
        }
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
            actions.push(LogAction::PlayVideo {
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
        AttachmentKind::Voice if a.duration_ms > 0 => tf(
            "parts.voice_dur",
            &[("t", &format_duration(a.duration_ms / 1000))],
        ),
        AttachmentKind::Voice => t("parts.voice_message").to_owned(),
        AttachmentKind::Video { .. } => tf(
            "parts.video_size",
            &[("size", &crate::locale_fmt::size(a.size))],
        ),
        _ if a.folder && a.size > 0 => {
            format!(
                "{} · {}",
                t("parts.folder"),
                crate::locale_fmt::size(a.size)
            )
        }
        _ if a.folder => t("parts.folder").to_owned(),
        _ if a.size > 0 => crate::locale_fmt::size(a.size),
        _ => t("parts.file").to_owned(),
    }
}

/// "Expires today / in 2 days / on 07/01/2027" for a file sent at `sent`, `None` once that
/// day has passed (`zalor_model::retention`).
pub(crate) fn expiry_note(sent: Timestamp, size: u64, now: Timestamp) -> Option<String> {
    let at = zalor_model::retention::expires_at(sent, size);
    if now >= at {
        return None;
    }
    let (day, today) = (time_fmt::local_date(at)?, time_fmt::local_date(now)?);
    Some(match (day - today).num_days() {
        ..=0 => t("parts.expires_today").to_owned(),
        1 => t("parts.expires_in_day").to_owned(),
        n @ 2..=3 => tf("parts.expires_in_days", &[("n", &n.to_string())]),
        _ => tf(
            "parts.expires_on",
            &[("date", &crate::locale_fmt::date(&day))],
        ),
    })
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
    /// A template message, drawn by [`crate::template_card`] instead of the parts above.
    pub template: Option<crate::template_card::TemplateLayout>,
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
    let mut job = LayoutJob::default();
    let format = TextFormat {
        font_id: font,
        color,
        ..Default::default()
    };
    crate::emoji_art::append_text(&mut job, text.trim(), 0.0, &format);
    job.wrap.max_width = width;
    job.wrap.max_rows = rows;
    Some(painter.layout_job(job))
}

/// How wide a card is in a bubble whose content may be `max_width` wide.
pub(crate) fn card_width(max_width: f32) -> f32 {
    max_width.clamp(160.0, CARD_WIDTH)
}

/// The card of `body`, `None` for bodies that are not cards.
#[expect(clippy::too_many_lines, reason = "one arm per card type")]
pub(crate) fn card_layout(
    painter: &Painter,
    p: &Palette,
    body: &MessageBody,
    max_width: f32,
    // Who sent it, for the cards that say so.
    sharer: &str,
) -> Option<CardLayout> {
    if let MessageBody::Template(t) = body {
        let l = crate::template_card::layout(painter, p, t, crate::template_card::width(max_width));
        return Some(CardLayout {
            size: l.size,
            banner: None,
            lead: None,
            title: None,
            body: None,
            footer: None,
            target: None,
            template: Some(l),
        });
    }
    // "Vote on your phone" wraps on a narrow card instead of being cut.
    let footer_rows = if matches!(body, MessageBody::Poll(_)) {
        2
    } else {
        1
    };
    // A place has a line for each of its facts, and they wrap on a narrow card.
    let body_rows = if matches!(body, MessageBody::Location(_)) {
        8
    } else {
        4
    };
    let width = card_width(max_width);
    let text_width = |lead: bool| if lead { width - TILE - 12.0 } else { width };
    let (banner, lead, title, text, footer, target) = match body {
        MessageBody::Link(l) => {
            let banner = l.thumb_url.clone().map(|u| (u, (width * 0.52).round()));
            let footer = if l.sticker_pack.is_some() {
                t("parts.sticker_set").to_owned()
            } else if l.site.is_empty() {
                l.url.clone()
            } else {
                l.site.clone()
            };
            let title = if l.title.is_empty() {
                l.url.clone()
            } else {
                l.title.clone()
            };
            // A sticker set card opens the pack, not a page.
            let target = (!l.url.is_empty() && l.sticker_pack.is_none()).then(|| l.url.clone());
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
            t("parts.contact_card").to_owned(),
            None,
        ),
        MessageBody::Location(l) => {
            let (body, footer) = crate::place_ui::card_text(l, sharer);
            (
                l.picture_url().map(|u| (u, (width * 0.52).round())),
                Some(Lead::Icon(icons::MAP_PIN, p.error)),
                crate::place_ui::title(l),
                body,
                footer,
                // A click opens the place's own dialog, not a browser (see `place_ui`).
                None,
            )
        }
        MessageBody::Poll(poll) if poll.event.is_none() => (
            None,
            Some(Lead::Icon(icons::CHART_BAR, p.teal)),
            t("parts.poll").to_owned(),
            poll.question.clone(),
            t("parts.vote_phone").to_owned(),
            None,
        ),
        MessageBody::BankAccount(b) => (
            None,
            Some(Lead::Icon(icons::BANK, p.teal)),
            if b.bank_name.is_empty() {
                t("parts.bank_account").to_owned()
            } else {
                b.bank_name.clone()
            },
            [b.account_number.as_str(), b.holder.as_str()]
                .iter()
                .filter(|s| !s.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(" · "),
            t("parts.bank_account").to_owned(),
            None,
        ),
        MessageBody::Task(card) => {
            let task = &card.task;
            let status = match task.status {
                zalor_model::TodoStatus::Waiting => t("todo.status.open"),
                zalor_model::TodoStatus::InProcess => t("todo.status.accepted"),
                zalor_model::TodoStatus::Done => t("todo.status.done"),
            };
            let mut lines = vec![status.to_owned()];
            if let Some(due) = task.due
                && let Some(at) = crate::time_fmt::local_naive(zalor_model::Timestamp(due))
            {
                let when = crate::locale_fmt::date_clock(&at);
                lines[0] = format!("{status} · {}", tf("todo.card.due", &[("when", &when)]));
            }
            let named: Vec<&str> = card
                .names
                .iter()
                .map(String::as_str)
                .filter(|n| !n.is_empty())
                .collect();
            if !named.is_empty() {
                lines.push(tf("todo.card.assignee", &[("names", &named.join(", "))]));
            }
            let caption = match card.action.trim_start_matches("todo.") {
                "create" => t("todo.card.created"),
                "delete" => t("todo.card.deleted"),
                "remind" | "ding" | "ding_ack" | "repeat" | "daily_remind" => {
                    t("todo.card.reminded")
                }
                _ => t("todo.card.updated"),
            };
            (
                None,
                Some(Lead::Icon(
                    icons::LIST_CHECKS,
                    if card.is_delete() {
                        p.text_secondary
                    } else {
                        p.positive
                    },
                )),
                task.content.clone(),
                lines.join("\n"),
                caption.to_owned(),
                None,
            )
        }
        MessageBody::Todo(task) => (
            None,
            Some(Lead::Icon(icons::LIST_CHECKS, p.positive)),
            t("preview.todo").to_owned(),
            task.clone(),
            String::new(),
            None,
        ),
        _ => return None,
    };
    let has_lead = lead.is_some();
    let tw = text_width(has_lead);
    let title = wrapped(painter, &title, theme::semibold(text::BODY), p.text, tw, 2);
    let body = wrapped(
        painter,
        &text,
        theme::regular(text::SMALL),
        p.text_secondary,
        tw,
        body_rows,
    );
    let footer = wrapped(
        painter,
        &footer,
        theme::regular(text::CAPTION),
        p.text_secondary,
        tw,
        footer_rows,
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
        template: None,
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
    if let Some(t) = &card.template {
        crate::template_card::paint(ui, state, t, rect, response);
        return;
    }
    let p = theme::palette(ui);
    let painter = ui.painter();
    let mut y = rect.min.y;
    if let Some((url, h)) = &card.banner {
        let banner = Rect::from_min_size(rect.min, vec2(rect.width(), *h));
        match media::texture(ui, state, url) {
            Some(texture) => paint_cover(ui, &texture, banner, 6.0),
            None if media::held_tile(ui, url, banner, 6) => {}
            None => {
                let pin = matches!(card.lead, Some(Lead::Icon(icon, _)) if icon == icons::MAP_PIN);
                let icon = if pin { icons::MAP_PIN } else { icons::LINK };
                placeholder(ui, banner, icon, 6);
            }
        }
        y = banner.max.y + 8.0;
    }
    let mut x = rect.min.x;
    if let Some(lead) = &card.lead {
        let tile = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(TILE));
        match lead {
            Lead::Icon(icon, color) => {
                painter.rect_filled(tile, CornerRadius::same(radius::CARD), *color);
                painter.text(
                    tile.center(),
                    Align2::CENTER_CENTER,
                    *icon,
                    crate::theme::regular(text::LARGE),
                    overlay::FG,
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
        crate::emoji_art::paint(painter, g, Pos2::new(x, y), p.text);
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
}

// ---- notices -----------------------------------------------------------------------------------

/// The width a system line wraps at in a log `width` wide.
pub(crate) fn notice_wrap_width(width: f32) -> f32 {
    (width * 0.9 - 20.0).max(120.0)
}

/// A system line: 13 px, grey, centred, on 19.5 px lines; the `bold` byte ranges (names) are
/// semibold.
pub(crate) fn notice_galley(
    painter: &Painter,
    p: &Palette,
    text: &str,
    width: f32,
    bold: &[std::ops::Range<usize>],
) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    let mut at = 0;
    let part = |job: &mut LayoutJob, range: std::ops::Range<usize>, font: FontId| {
        if range.is_empty() {
            return;
        }
        crate::emoji_art::append_text(
            job,
            &text[range],
            0.0,
            &egui::TextFormat {
                font_id: font,
                color: p.text_secondary,
                line_height: Some(19.5),
                ..egui::TextFormat::default()
            },
        );
    };
    for range in bold {
        if range.start < at || range.end > text.len() {
            continue;
        }
        part(&mut job, at..range.start, theme::regular(text::SMALL));
        part(&mut job, range.clone(), theme::semibold(text::SMALL));
        at = range.end;
    }
    part(&mut job, at..text.len(), theme::regular(text::SMALL));
    job.wrap.max_width = notice_wrap_width(width);
    job.halign = egui::Align::Center;
    painter.layout_job(job)
}

/// The words of a system line or a poll notice, in the app's language.
pub(crate) fn notice_text(body: &MessageBody) -> Option<std::borrow::Cow<'_, str>> {
    let kept = match body {
        MessageBody::Notice(t) => t,
        MessageBody::Poll(p) => p.event.as_deref()?,
        _ => return None,
    };
    Some(crate::system_line::resolve(kept))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn expiry_counts_calendar_days_and_stops_once_past() {
        let sent = Timestamp(1_800_000_000_000);
        let after = |days: i64| {
            Timestamp(
                sent.millis()
                    .saturating_add(days.saturating_mul(86_400_000)),
            )
        };
        let note = |now| expiry_note(sent, 10, now);
        assert_eq!(note(after(12)), Some("Expires in 2 days".to_owned()));
        assert_eq!(note(after(13)), Some("Expires in 1 day".to_owned()));
        assert!(note(sent).is_some_and(|s| s.starts_with("Expires on ")));
        assert_eq!(note(after(14)), None);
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
        assert_eq!(file_detail(&file), "2.05 KB");
        assert_eq!(file_name_of("https://p.test/a/b.jpg?x", "jpg"), "b.jpg");
        assert_eq!(file_name_of("https://p.test/a/b", "gif"), "image.gif");
    }
}
