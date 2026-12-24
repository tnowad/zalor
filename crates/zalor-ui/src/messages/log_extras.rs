//! Pieces of the message log that sit beside its rows: the "new messages" divider, the sticky
//! day pill, the scroll-to-bottom button with its unread count, search highlights and the album
//! caption. The decisions are plain functions (tested without a window); the painters are small.

use chrono::NaiveDate;
use egui::{Align2, Color32, CornerRadius, Galley, Pos2, Rect, Sense, Ui, vec2};
use zalor_model::{Attachment, AttachmentKind, Message, MessageBody};

use crate::components::badge;
use crate::i18n::t;
use crate::input_mode;
use crate::theme;
use crate::tokens::text;

/// Icons of the message area's new buttons (Phosphor regular code points).
pub mod icons {
    pub const CARET_UP: &str = "\u{E13C}";
    pub const TRASH: &str = "\u{E4A6}";
    pub const PAUSE: &str = "\u{E39E}";
    pub const ARROW_BEND_UP_RIGHT: &str = "\u{E026}";
    pub const CLOUD_CHECK: &str = "\u{E1B0}";

    /// Every icon above, for the coverage test.
    #[cfg(test)]
    pub const ALL: &[(&str, &str)] = &[
        ("CARET_UP", CARET_UP),
        ("TRASH", TRASH),
        ("PAUSE", PAUSE),
        ("ARROW_BEND_UP_RIGHT", ARROW_BEND_UP_RIGHT),
        ("CLOUD_CHECK", CLOUD_CHECK),
    ];
}

// ---- the file card's tile ----------------------------------------------------------------------

/// The outline of a document tile: a rounded rectangle with its top-right corner folded
/// (`fold` is the fold's leg), as a clockwise convex polygon.
fn document_outline(rect: Rect, radius: f32, fold: f32) -> Vec<Pos2> {
    const STEPS: u8 = 5;
    let arc = |points: &mut Vec<Pos2>, center: Pos2, from: f32| {
        for i in 0..=STEPS {
            let angle = from + std::f32::consts::FRAC_PI_2 * f32::from(i) / f32::from(STEPS);
            points.push(center + vec2(angle.cos(), angle.sin()) * radius);
        }
    };
    let pi = std::f32::consts::PI;
    let mut points = Vec::new();
    arc(
        &mut points,
        Pos2::new(rect.min.x + radius, rect.min.y + radius),
        pi,
    );
    points.push(Pos2::new(rect.max.x - fold, rect.min.y));
    points.push(Pos2::new(rect.max.x, rect.min.y + fold));
    arc(
        &mut points,
        Pos2::new(rect.max.x - radius, rect.max.y - radius),
        0.0,
    );
    arc(
        &mut points,
        Pos2::new(rect.min.x + radius, rect.max.y - radius),
        pi / 2.0,
    );
    points
}

/// A file-type tile: a document with a folded top-right corner, filled with a soft vertical
/// gradient from `top` to `bottom`. Anti-aliased in the middle colour, with the gradient mesh
/// just inside its edge.
pub fn paint_file_tile(painter: &egui::Painter, rect: Rect, (top, bottom): (Color32, Color32)) {
    let fold = 12.0_f32.min(rect.width() / 2.0);
    let mid = top.lerp_to_gamma(bottom, 0.5);
    painter.add(egui::Shape::convex_polygon(
        document_outline(rect, 4.0, fold),
        mid,
        egui::Stroke::NONE,
    ));
    let inner = rect.shrink(0.75);
    let points = document_outline(inner, 3.25, fold);
    let mut mesh = egui::Mesh::default();
    let at =
        |y: f32| top.lerp_to_gamma(bottom, ((y - inner.min.y) / inner.height()).clamp(0.0, 1.0));
    let centre = inner.center();
    mesh.colored_vertex(centre, mid);
    for point in &points {
        mesh.colored_vertex(*point, at(point.y));
    }
    #[expect(clippy::cast_possible_truncation, reason = "a few dozen vertices")]
    let count = points.len() as u32;
    for i in 0..count {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % count);
    }
    painter.add(egui::Shape::mesh(mesh));
    // The folded flap: a lighter triangle under the cut corner.
    let flap = [
        Pos2::new(rect.max.x - fold, rect.min.y),
        Pos2::new(rect.max.x, rect.min.y + fold),
        Pos2::new(rect.max.x - fold, rect.min.y + fold),
    ];
    painter.add(egui::Shape::convex_polygon(
        flap.to_vec(),
        crate::tokens::overlay::FILL_HOVER,
        egui::Stroke::NONE,
    ));
}

// ---- the "new messages" divider ----------------------------------------------------------------

/// Room the divider takes above the first unread message.
pub const DIVIDER_HEIGHT: f32 = 36.0;

/// Draws the divider across `rect` (its full row slot): a line either side of a label.
pub fn paint_divider(ui: &Ui, rect: Rect) {
    let p = theme::palette(ui);
    let galley = ui.painter().layout_no_wrap(
        t("chat.new_messages").to_owned(),
        theme::regular(text::CAPTION),
        p.primary,
    );
    let center = rect.center();
    let half = galley.size().x / 2.0 + 10.0;
    let stroke = egui::Stroke::new(1.0, p.primary.gamma_multiply(0.45));
    ui.painter()
        .hline(rect.min.x + 16.0..=center.x - half, center.y, stroke);
    ui.painter()
        .hline(center.x + half..=rect.max.x - 16.0, center.y, stroke);
    let label = Rect::from_center_size(center, galley.size() + egui::vec2(12.0, 4.0));
    crate::chat_bg::backing(ui.ctx(), ui.painter(), label, 8);
    ui.painter()
        .galley(center - galley.size() / 2.0, galley, Color32::PLACEHOLDER);
}

// ---- the sticky day pill -----------------------------------------------------------------------

/// Gap kept between the sticky pill and the top of the log.
pub const STICKY_TOP: f32 = 8.0;
/// Gap kept between a pushed sticky pill and the next day's pill.
pub const STICKY_PUSH_GAP: f32 = 8.0;

/// Where a day's separator pill sits: the content `y` of its top and the day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DayPill {
    pub top: f32,
    pub date: NaiveDate,
}

/// The sticky day pill for a log scrolled to `scroll_top`: the day whose own pill has reached
/// the top of the view, and its `y` in content coordinates. The next day's pill pushes it up
/// and out as it arrives. `None` while no day has scrolled to the top (the first day's pill is
/// still on screen), so the real pill is never drawn twice.
pub fn sticky_day(
    pills: &[DayPill],
    scroll_top: f32,
    pill_height: f32,
) -> Option<(NaiveDate, f32)> {
    let stuck = scroll_top + STICKY_TOP;
    let current = pills.iter().rposition(|p| p.top <= stuck)?;
    // The pill still sits where the real one is: nothing to draw yet.
    if (pills[current].top - stuck).abs() < 0.5 {
        return None;
    }
    let mut y = stuck;
    if let Some(next) = pills.get(current + 1) {
        y = y.min(next.top - pill_height - STICKY_PUSH_GAP);
    }
    Some((pills[current].date, y))
}

// ---- the scroll-to-bottom button ---------------------------------------------------------------

/// How far (points) the view must be above the bottom before the button shows.
pub const SCROLL_BUTTON_AFTER: f32 = 240.0;
/// The button's diameter.
pub const SCROLL_BUTTON: f32 = 40.0;

/// Whether the scroll-to-bottom button shows for a view `offset` down a log that can scroll to
/// `max_offset`.
pub fn scroll_button_visible(offset: f32, max_offset: f32) -> bool {
    max_offset - offset > SCROLL_BUTTON_AFTER
}

/// The incoming messages after the one with row id `seen` (the newest the user had in view at
/// the bottom): what the button counts. System lines do not count. Nothing is counted without a
/// `seen` message, or when it is gone.
pub fn unread_below(messages: &[&Message], seen: Option<u64>) -> u32 {
    let Some(at) = seen.and_then(|uid| messages.iter().position(|m| m.uid == uid)) else {
        return 0;
    };
    let n = messages[at + 1..]
        .iter()
        .filter(|m| !m.outgoing && !m.body.is_notice())
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Draws the button at the bottom right of `area` and returns whether it was clicked.
pub fn scroll_button(ui: &Ui, area: Rect, unread: u32) -> bool {
    let p = theme::palette(ui);
    let center = Pos2::new(
        area.max.x - 16.0 - SCROLL_BUTTON / 2.0,
        area.max.y - 16.0 - SCROLL_BUTTON / 2.0,
    );
    let rect = Rect::from_center_size(center, vec2(SCROLL_BUTTON, SCROLL_BUTTON));
    let response = round_button(
        ui,
        rect,
        "zalor-scroll-bottom",
        t("chat.scroll_bottom"),
        (crate::icons::CARET_DOUBLE_DOWN, 22.0, p.text),
    );
    if unread > 0 {
        paint_count(ui, p, unread, Pos2::new(rect.center().x, rect.min.y - 2.0));
    }
    response.clicked()
}

/// A floating round button drawn in `rect`; its target is finger-sized in touch mode. `glyph`
/// is the text, its size and colour.
pub(crate) fn round_button(
    ui: &Ui,
    rect: Rect,
    id: &str,
    hint: &str,
    (glyph, glyph_size, color): (&str, f32, Color32),
) -> egui::Response {
    let p = theme::palette(ui);
    let side = input_mode::target(ui.ctx(), rect.width());
    let target = Rect::from_center_size(rect.center(), vec2(side, side));
    let response = ui
        .interact(target, ui.scope_id().with(id), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, hint));
    let painter = ui.painter();
    let radius = rect.width() / 2.0;
    let center = rect.center();
    painter.circle_filled(center + vec2(0.0, 1.0), radius, p.bubble_shadow);
    let fill = if response.hovered() {
        p.row_hover
    } else {
        p.surface
    };
    painter.circle_filled(center, radius, fill);
    painter.circle_stroke(center, radius, egui::Stroke::new(1.0, p.divider));
    painter.text(
        center,
        Align2::CENTER_CENTER,
        glyph,
        theme::regular(glyph_size),
        color,
    );
    crate::components::focus_ring(ui, &response, rect, u8::MAX, p.primary);
    response
}

/// The count on a round button, centred on `at`.
pub(crate) fn paint_count(ui: &Ui, p: &theme::Palette, count: u32, at: Pos2) {
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(
        badge::label(count, badge::CAP_DEFAULT),
        theme::semibold(text::BADGE),
        crate::tokens::overlay::FG,
    );
    let size = vec2((galley.size().x + 10.0).max(18.0), 18.0);
    let rect = Rect::from_center_size(at, size);
    painter.rect_filled(
        rect,
        CornerRadius::same(crate::tokens::radius::PILL),
        p.badge,
    );
    painter.galley(
        rect.center() - galley.size() / 2.0,
        galley,
        Color32::PLACEHOLDER,
    );
}

// ---- search highlights -------------------------------------------------------------------------

/// What the log highlights for an open in-chat search.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Highlight {
    pub query: String,
    /// The message the search is on: its matches get the stronger colour.
    pub current: Option<u64>,
}

zalo_redact::redacted_debug!(struct Highlight { current });

/// Rectangles (galley coordinates) covering every match of `query` in `galley`'s text, ignoring
/// case and accents. A match that wraps gives one rectangle per row.
pub fn highlight_rects(galley: &Galley, query: &str) -> Vec<Rect> {
    // The galley's characters in order, with where each one sits.
    let mut text = String::new();
    let mut at: Vec<Option<(usize, usize)>> = Vec::new();
    for (r, row) in galley.rows.iter().enumerate() {
        for (g, glyph) in row.glyphs.iter().enumerate() {
            text.push(glyph.chr);
            at.push(Some((r, g)));
        }
        if row.ends_with_newline {
            text.push('\n');
            at.push(None);
        }
    }
    // Search the text the galley was made from: an emoticon is `:)` there, not its marker and
    // fallback emoji ([`crate::emoji_art::decode`]).
    let decoded = crate::emoji_art::decode(&text);
    let text = decoded.text;
    let starts: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
    let char_at = |byte: usize| starts.partition_point(|b| *b < byte);
    let mut rects = Vec::new();
    for range in zalor_model::search::find_matches(&text, query) {
        let (first, last) = (char_at(range.start), char_at(range.end));
        let mut open: Option<(usize, f32, f32)> = None;
        for slot in decoded.at[first..last].iter().map(|i| &at[*i]) {
            let Some((r, g)) = *slot else { continue };
            let row = &galley.rows[r];
            let glyph = &row.glyphs[g];
            let (x0, x1) = (
                row.pos.x + glyph.pos.x,
                row.pos.x + glyph.pos.x + glyph.advance_width,
            );
            match &mut open {
                Some((open_row, _, right)) if *open_row == r => *right = x1,
                _ => {
                    if let Some((row_index, left, right)) = open.take() {
                        rects.push(row_rect(galley, row_index, left, right));
                    }
                    open = Some((r, x0, x1));
                }
            }
        }
        if let Some((row_index, left, right)) = open {
            rects.push(row_rect(galley, row_index, left, right));
        }
    }
    rects
}

fn row_rect(galley: &Galley, row: usize, left: f32, right: f32) -> Rect {
    let r = &galley.rows[row];
    Rect::from_min_max(
        Pos2::new(left, r.pos.y),
        Pos2::new(right, r.pos.y + r.size.y),
    )
}

/// The highlight colours: every match, and the current message's matches.
pub fn highlight_colors(ui: &Ui, current: bool) -> Color32 {
    let p = theme::palette(ui);
    if current {
        Color32::from_rgba_unmultiplied(255, 190, 40, 150)
    } else {
        p.primary.gamma_multiply(0.28)
    }
}

// ---- album captions ----------------------------------------------------------------------------

/// The caption under an album's grid: the first photo caption of its photos.
pub fn album_caption<'a>(group: &[&'a Message]) -> Option<&'a str> {
    group.iter().find_map(|m| match &m.body {
        MessageBody::Attachment(
            a @ Attachment {
                kind: AttachmentKind::Image { .. },
                ..
            },
        ) => a.caption(),
        _ => None,
    })
}

/// [`album_caption`]'s length in characters, capped: the part of an album's row key and
/// height estimate that depends on the caption.
pub fn album_caption_chars(group: &[&Message]) -> u16 {
    album_caption(group).map_or(0, |c| u16::try_from(c.chars().count()).unwrap_or(u16::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Album, DeliveryStatus, Reactions, Timestamp, UserId};

    fn d(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    fn msg(uid: u64, outgoing: bool, body: MessageBody) -> Message {
        Message {
            uid,
            local_id: None,
            server_id: None,
            sender: UserId::new(if outgoing { "me" } else { "peer" }),
            outgoing,
            ts: Timestamp(i64::try_from(uid).unwrap()),
            body,
            status: DeliveryStatus::Sent,
            reactions: Reactions::default(),
            rev: 0,
        }
    }

    #[test]
    fn sticky_day_follows_the_day_at_the_top() {
        let pills = [
            DayPill {
                top: 16.0,
                date: d(1),
            },
            DayPill {
                top: 1000.0,
                date: d(2),
            },
            DayPill {
                top: 2000.0,
                date: d(3),
            },
        ];
        // The first day's pill is on screen: nothing sticks.
        assert_eq!(sticky_day(&pills, 0.0, 22.0), None);
        assert_eq!(sticky_day(&pills, 8.0, 22.0), None);
        // Scrolled past it: day 1 sticks at the top.
        assert_eq!(sticky_day(&pills, 300.0, 22.0), Some((d(1), 308.0)));
        // Day 2's pill arrives: day 1 is pushed up and out.
        let (date, y) = sticky_day(&pills, 980.0, 22.0).unwrap();
        assert_eq!(date, d(1));
        assert!(y < 980.0 + STICKY_TOP);
        assert!((y - (1000.0 - 22.0 - STICKY_PUSH_GAP)).abs() < 0.01);
        // Day 2's pill reached the sticky spot: it takes over, drawn where the real one is.
        assert_eq!(sticky_day(&pills, 1000.0 - STICKY_TOP, 22.0), None);
        assert_eq!(sticky_day(&pills, 1100.0, 22.0), Some((d(2), 1108.0)));
        // The last day sticks to the end.
        assert_eq!(sticky_day(&pills, 5000.0, 22.0), Some((d(3), 5008.0)));
        assert_eq!(sticky_day(&[], 100.0, 22.0), None);
    }

    #[test]
    fn scroll_button_shows_only_when_far_above_the_bottom() {
        assert!(!scroll_button_visible(1000.0, 1000.0));
        assert!(!scroll_button_visible(800.0, 1000.0));
        assert!(scroll_button_visible(700.0, 1000.0));
        // A log that cannot scroll never shows it.
        assert!(!scroll_button_visible(0.0, 0.0));
    }

    #[test]
    fn unread_count_is_incoming_messages_after_the_one_seen() {
        let all = [
            msg(1, false, MessageBody::Text("a".into())),
            msg(2, true, MessageBody::Text("mine".into())),
            msg(3, false, MessageBody::Text("b".into())),
            msg(4, false, MessageBody::Notice("joined".into())),
            msg(5, false, MessageBody::Text("c".into())),
        ];
        let refs: Vec<&Message> = all.iter().collect();
        assert_eq!(unread_below(&refs, Some(2)), 2);
        assert_eq!(unread_below(&refs, Some(5)), 0);
        assert_eq!(unread_below(&refs, Some(1)), 2);
        assert_eq!(unread_below(&refs, Some(99)), 0);
        assert_eq!(unread_below(&refs, None), 0);
    }

    #[test]
    fn album_caption_is_the_first_photo_caption() {
        let photo = |uid: u64, name: &str| {
            msg(
                uid,
                false,
                MessageBody::Attachment(Attachment {
                    kind: AttachmentKind::Image {
                        width: 1,
                        height: 1,
                    },
                    name: name.into(),
                    album: Some(Album {
                        id: "a".into(),
                        index: 0,
                        total: 3,
                    }),
                    ..Attachment::default()
                }),
            )
        };
        let all = [photo(1, ""), photo(2, "  Hà Nội  "), photo(3, "later")];
        let refs: Vec<&Message> = all.iter().collect();
        assert_eq!(album_caption(&refs), Some("Hà Nội"));
        assert_eq!(album_caption_chars(&refs), 6);
        assert_eq!(album_caption(&refs[..1]), None);
        assert_eq!(album_caption_chars(&refs[..1]), 0);
    }

    #[test]
    fn highlight_rects_cover_matches_ignoring_accents() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::fonts::definitions());
        let mut out = Vec::new();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout(
                "Đi đà nẵng, rồi Đà Lạt".to_owned(),
                theme::regular(15.0),
                crate::tokens::overlay::FG,
                400.0,
            );
            out = highlight_rects(&galley, "da");
        });
        frame.textures_delta.clear();
        // "Đà" in "đà", and "Đà" in "Đà Lạt".
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[0].width() > 4.0 && out[0].min.x < out[1].min.x);
    }

    #[test]
    fn every_new_icon_is_in_the_icon_font() {
        use egui::{FontFamily, FontId};
        let mut fonts = egui::epaint::text::Fonts::new(
            egui::epaint::text::TextOptions::default(),
            crate::fonts::definitions(),
        );
        let icons_only = FontId::new(16.0, FontFamily::Name("icons".into()));
        for (name, icon) in icons::ALL {
            assert!(fonts.has_glyphs(&icons_only, icon), "Phosphor lacks {name}");
        }
    }
}
