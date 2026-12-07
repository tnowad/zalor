//! Emoji drawn from Zalo's sprite sheet, as the official clients draw them (docs/re/emoji.md).
//!
//! The client downloads the sheet at runtime and the model hands it over once
//! ([`zalor_model::State::take_emoji_sheet`]); [`install`] uploads it as one texture. Text is laid
//! out without knowing whether the sheet is there:
//!
//! - [`append`] puts every emoji cluster of a text in its own sections, drawn transparent: the
//!   first character at the text size (so the line keeps its room), the rest of a sequence
//!   (variation selectors, skin tones, ZWJ parts) at [`TAIL_SIZE`], about zero wide.
//! - [`append_emoticon`] does the same for a classic emoticon (`:)`, `/-heart`), with a
//!   zero-width marker that names the emoticon's own cell.
//! - [`paint`], after the galley is painted, draws each such cluster from the sheet, or with the
//!   emoji font when there is no sheet or no cell for it.
//!
//! Galleys stay valid when the sheet arrives (nothing in the layout depends on it), so cached
//! row heights do not change.

use std::ops::Range;
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, Color32, ColorImage, Context, FontId, Id, Painter, Pos2, Rect, Response, Sense,
    TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use zalor_model::EmojiSheet;

/// Font size of the hidden tail of an emoji sequence and of emoticon markers.
pub const TAIL_SIZE: f32 = 1.0;
/// Sprites are this much larger than the text size, as in the official client.
const SCALE: f32 = 1.25;
/// First code point of the emoticon markers (Supplementary Private Use Area-A, which no bundled
/// font uses); marker `n` names `super::composer::shortcuts::EMOTICONS[n]`.
const MARKER_BASE: u32 = 0xF_0000;

/// The uploaded sheet.
///
/// Only the cell grid is kept: the pixels live in the texture (and egui's own CPU copy of it),
/// so `sheet.rgba` is emptied once the upload is done (see [`install`]).
pub struct Installed {
    texture: TextureHandle,
    sheet: EmojiSheet,
    rows: u32,
}

impl Installed {
    /// The texture coordinates of `key`'s cell.
    #[expect(clippy::cast_precision_loss, reason = "sheet sides are far below 2^23")]
    pub fn uv(&self, key: &str) -> Option<Rect> {
        let (col, row) = self.sheet.cell(key)?;
        let (col, row) = (u32::from(col) - 1, u32::from(row) - 1);
        if col >= self.sheet.columns || row >= self.rows {
            return None;
        }
        let w = 1.0 / self.sheet.columns as f32;
        let cell = self.sheet.cell_px() as f32;
        let (sw, sh) = (self.sheet.width as f32, self.sheet.height as f32);
        let min = pos2(col as f32 * w, row as f32 * cell / sh);
        Some(Rect::from_min_size(min, vec2(cell / sw, cell / sh)))
    }
}

fn slot() -> Id {
    Id::unique("zalor-emoji-sheet")
}

/// Uploads `sheet` and makes it the one [`paint`] uses.
pub fn install(ctx: &Context, mut sheet: EmojiSheet) {
    let size = [sheet.width as usize, sheet.height as usize];
    if sheet.rgba.len() != size[0] * size[1] * 4 || sheet.cell_px() == 0 {
        log::warn!("ignoring a malformed emoji sheet");
        return;
    }
    let image = ColorImage::from_rgba_unmultiplied(size, &sheet.rgba);
    let options = TextureOptions {
        mipmap_mode: Some(egui::TextureFilter::Linear),
        ..TextureOptions::LINEAR
    };
    let Some(texture) = crate::texture::load(ctx, "zalo-emoji-sheet", image, options) else {
        return;
    };
    let rows = sheet.height / sheet.cell_px();
    // The texture owns the pixels now; `rgba` is never read again (only the cell grid is), so
    // release the ~34 MB CPU copy instead of keeping it alive for the life of the app.
    sheet.rgba = Arc::from([]);
    let installed = Arc::new(Installed {
        texture,
        sheet,
        rows,
    });
    ctx.data_mut(|d| d.insert_temp(slot(), installed));
    ctx.request_repaint();
}

/// The installed sheet, if any.
pub fn installed(ctx: &Context) -> Option<Arc<Installed>> {
    ctx.data(|d| d.get_temp::<Arc<Installed>>(slot()))
}

// ---- finding emoji in text --------------------------------------------------------------------

/// Starts an emoji on its own (shown as emoji in Zalo whether or not U+FE0F follows).
fn is_pictographic(c: char) -> bool {
    matches!(u32::from(c),
        0x1F000..=0x1F0FF
        | 0x1F170..=0x1F251
        | 0x1F300..=0x1F64F
        | 0x1F680..=0x1F6FF
        | 0x1F900..=0x1F9FF
        | 0x1FA70..=0x1FAFF
        | 0x2600..=0x27BF
        | 0x2B05..=0x2B07
        | 0x2B1B..=0x2B1C
        | 0x2B50
        | 0x2B55
        | 0x231A..=0x231B
        | 0x2328
        | 0x23CF
        | 0x23E9..=0x23F3
        | 0x23F8..=0x23FA
        | 0x2934..=0x2935
        | 0x3030
        | 0x303D
        | 0x3297
        | 0x3299
        | 0x00A9
        | 0x00AE
        | 0x203C
        | 0x2049
        | 0x2122
        | 0x2139
        | 0x2194..=0x2199
        | 0x21A9..=0x21AA
        | 0x24C2
        | 0x25AA..=0x25AB
        | 0x25B6
        | 0x25C0
        | 0x25FB..=0x25FE)
}

fn is_regional(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// Continues the cluster before it (variation selector, skin tone, keycap, tag).
fn is_modifier(c: char) -> bool {
    matches!(u32::from(c), 0xFE0E | 0xFE0F | 0x1F3FB..=0x1F3FF | 0x20E3 | 0xE0020..=0xE007F)
}

/// The byte ranges of the emoji clusters in `text`, in order.
pub fn clusters(text: &str) -> Vec<Range<usize>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let end_of = |i: usize| chars.get(i).map_or(text.len(), |(b, _)| *b);
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].1;
        let next = chars.get(i + 1).map(|x| x.1);
        let keycap = (c.is_ascii_digit() || c == '#' || c == '*')
            && (next == Some('\u{20E3}')
                || (next == Some('\u{FE0F}') && chars.get(i + 2).map(|x| x.1) == Some('\u{20E3}')));
        if !(is_pictographic(c) || is_regional(c) || keycap) {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        if is_regional(c) && chars.get(i).is_some_and(|x| is_regional(x.1)) {
            i += 1;
        }
        loop {
            match chars.get(i).map(|x| x.1) {
                Some(m) if is_modifier(m) => i += 1,
                Some('\u{200D}')
                    if chars
                        .get(i + 1)
                        .is_some_and(|x| is_pictographic(x.1) || is_regional(x.1)) =>
                {
                    i += 2;
                }
                _ => break,
            }
        }
        out.push(end_of(start)..end_of(i));
    }
    out
}

/// Whether `format` is one of this module's hidden sections.
fn is_hidden(format: &TextFormat) -> bool {
    format.color == Color32::TRANSPARENT
}

fn tail_format(format: &TextFormat) -> TextFormat {
    let mut f = format.clone();
    f.font_id.size = TAIL_SIZE;
    f.color = Color32::TRANSPARENT;
    f.background = Color32::TRANSPARENT;
    f.underline = egui::Stroke::NONE;
    f.strikethrough = egui::Stroke::NONE;
    f
}

/// Appends one emoji cluster: its first character hidden at the text size, the rest as a tail.
fn append_cluster(job: &mut LayoutJob, cluster: &str, leading: f32, format: &TextFormat) {
    let first = cluster.chars().next().map_or(0, char::len_utf8);
    let mut head = format.clone();
    head.color = Color32::TRANSPARENT;
    head.underline = egui::Stroke::NONE;
    job.append(&cluster[..first], leading, head);
    if first < cluster.len() {
        job.append(&cluster[first..], 0.0, tail_format(format));
    }
}

/// Appends `text` with `format`, every emoji cluster in hidden sections for [`paint`]. Characters
/// stay one to one with `text`.
pub fn append(job: &mut LayoutJob, text: &str, leading: f32, format: &TextFormat) {
    let mut at = 0;
    let mut leading = leading;
    for range in clusters(text) {
        if range.start > at {
            job.append(&text[at..range.start], leading, format.clone());
            leading = 0.0;
        }
        append_cluster(job, &text[range.clone()], leading, format);
        leading = 0.0;
        at = range.end;
    }
    if at < text.len() || (text.is_empty() && leading > 0.0) {
        job.append(&text[at..], leading, format.clone());
    }
}

/// Appends classic emoticon number `index` of [`crate::composer::shortcuts::EMOTICONS`]: a
/// zero-width marker, then its Unicode `fallback` hidden (drawn from the emoticon's own cell when
/// the sheet has it). Adds `1 + fallback.chars().count()` characters.
pub fn append_emoticon(job: &mut LayoutJob, index: usize, fallback: &str, format: &TextFormat) {
    let marker = char::from_u32(MARKER_BASE + index as u32).unwrap_or('\u{F0000}');
    job.append(marker.encode_utf8(&mut [0; 4]), 0.0, tail_format(format));
    append_cluster(job, fallback, 0.0, format);
}

/// The characters [`append_emoticon`] adds for `fallback`.
pub fn emoticon_chars(fallback: &str) -> usize {
    1 + fallback.chars().count()
}

fn emoticon_key(marker: char) -> Option<&'static str> {
    let n = u32::from(marker).checked_sub(MARKER_BASE)? as usize;
    crate::composer::shortcuts::EMOTICONS
        .get(n)
        .map(|(k, _)| *k)
}

// ---- painting ---------------------------------------------------------------------------------

/// An emoji to draw: where its first character was laid out, what to look up, what to draw
/// without the sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// The laid-out box of the first character, in galley coordinates.
    pub rect: Rect,
    pub key: String,
    pub fallback: String,
    pub font: FontId,
}

/// The emoji of a galley laid out from a job built with [`append`] / [`append_emoticon`].
pub fn spots(galley: &egui::Galley) -> Vec<Spot> {
    let job = &galley.job;
    // Hidden heads by character index: (key, fallback, font).
    let mut heads: Vec<(usize, String, String, FontId)> = Vec::new();
    let mut char_at = 0usize;
    let mut marker: Option<&'static str> = None;
    let sections = &job.sections;
    for (n, s) in sections.iter().enumerate() {
        let text = &job.text[s.byte_range.start.0..s.byte_range.end.0];
        let count = text.chars().count();
        if is_hidden(&s.format) && s.format.font_id.size > TAIL_SIZE && !text.is_empty() {
            let tail = sections
                .get(n + 1)
                .filter(|t| is_hidden(&t.format) && t.format.font_id.size <= TAIL_SIZE)
                .map(|t| &job.text[t.byte_range.start.0..t.byte_range.end.0])
                .filter(|t| !t.starts_with(|c| emoticon_key(c).is_some()))
                .unwrap_or_default();
            let key = match marker.take() {
                Some(k) => k.to_owned(),
                None => format!("{text}{tail}"),
            };
            heads.push((char_at, key, text.to_owned(), s.format.font_id.clone()));
        } else if is_hidden(&s.format) && s.format.font_id.size <= TAIL_SIZE {
            marker = text.chars().next().and_then(emoticon_key).or(marker);
        }
        char_at += count;
    }
    if heads.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut next = heads.iter().peekable();
    let mut index = 0usize;
    for placed in &galley.rows {
        for glyph in &placed.row.glyphs {
            // Glyphs are one per character; newlines end rows without a glyph.
            while let Some((at, ..)) = next.peek()
                && *at < index
            {
                next.next();
            }
            if let Some((at, key, fallback, font)) = next.peek()
                && *at == index
            {
                let r = glyph.logical_rect().translate(placed.pos.to_vec2());
                out.push(Spot {
                    rect: r,
                    key: key.clone(),
                    fallback: fallback.clone(),
                    font: font.clone(),
                });
                next.next();
            }
            index += 1;
        }
        if placed.ends_with_newline {
            index += 1;
        }
    }
    out
}

/// Draws the emoji of `galley` (painted at `pos`): from the sheet when it has them, else with
/// the fonts in `fallback_color`.
pub fn paint(painter: &Painter, galley: &egui::Galley, pos: Pos2, fallback_color: Color32) {
    let spots = spots(galley);
    if spots.is_empty() {
        return;
    }
    let sheet = installed(painter.ctx());
    for spot in spots {
        let rect = spot.rect.translate(pos.to_vec2());
        draw(
            painter,
            sheet.as_deref(),
            &spot.key,
            &spot.fallback,
            &spot.font,
            rect,
            fallback_color,
        );
    }
}

/// Draws one emoji centred in `rect`.
fn draw(
    painter: &Painter,
    sheet: Option<&Installed>,
    key: &str,
    fallback: &str,
    font: &FontId,
    rect: Rect,
    color: Color32,
) {
    if let Some(sheet) = sheet
        && let Some(uv) = sheet.uv(key)
    {
        let side = (font.size * SCALE).min(rect.height().max(font.size));
        let target = Rect::from_center_size(rect.center(), Vec2::splat(side));
        painter.image(sheet.texture.id(), target, uv, Color32::WHITE);
    } else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            fallback,
            font.clone(),
            color,
        );
    }
}

/// An emoji at `size` in a `cell`-sized square (picker, reaction palette): from the sheet when it
/// has it, else with the emoji font. Clickable.
pub fn button(ui: &mut Ui, emoji: &str, size: f32, cell: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            let p = crate::theme::palette(ui);
            ui.painter().rect_filled(rect, 6.0, p.row_hover);
        }
        let sheet = installed(ui.ctx());
        let color = ui.visuals().text_color();
        let font = FontId::proportional(size);
        // Without the sheet, draw what the font can: the first code point.
        let fallback = emoji.chars().next().map(String::from).unwrap_or_default();
        draw(
            ui.painter(),
            sheet.as_deref(),
            emoji,
            &fallback,
            &font,
            rect,
            color,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod release_tests {
    use std::collections::HashMap;

    use super::*;

    fn sheet() -> EmojiSheet {
        let mut cells = HashMap::new();
        cells.insert("😀".to_owned(), (2, 3));
        EmojiSheet {
            width: 51 * 4,
            height: 4 * 4,
            rgba: vec![255; 51 * 4 * 16 * 4].into(),
            columns: 51,
            cells: Arc::new(cells),
        }
    }

    #[test]
    fn install_releases_the_raw_pixels() {
        let ctx = Context::default();
        let sheet = sheet();
        let pixels = sheet.rgba.clone();
        assert_eq!(Arc::strong_count(&pixels), 2); // the sheet and this handle
        install(&ctx, sheet);
        let installed = installed(&ctx).unwrap();
        // The texture holds the pixels; the installed sheet keeps only the cell grid.
        assert!(installed.sheet.rgba.is_empty());
        assert_eq!(Arc::strong_count(&pixels), 1);
        assert!(installed.uv("😀").is_some());
    }
}

#[cfg(test)]
mod tests;
