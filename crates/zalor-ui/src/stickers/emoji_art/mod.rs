//! Emoji drawn from Zalo's sprite sheet, as the official clients draw them (docs/re/emoji.md).
//!
//! The client downloads the sheet at runtime and the model keeps where it comes from
//! ([`zalor_model::State::emoji_sheet`]); [`keep`] uploads it as one texture in every context.
//! Text is laid out without knowing whether the sheet is there:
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
//!
//! What is drawn for an emoji, first match wins:
//!
//! 1. Zalo's sprite sheet, when the client has downloaded it and it has a cell for the emoji;
//! 2. zalor's own art in Zalo's style ([`faces`], drawn procedurally into a small atlas the first
//!    time it is needed, no download): the common faces, the like, the heart. This is what shows
//!    offline, before the sheet arrives and in headless tests;
//! 3. the emoji font.

use crate::tokens::radius;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

mod faces;
mod raster;
mod tokens;

pub use tokens::{append_marked, append_text, decode, only_emoji, source_slice};

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, Color32, ColorImage, Context, FontId, Id, Painter, Pos2, Rect, Response, Sense,
    TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use zalor_model::{EmojiSheet, EmojiSheetSource, State};

/// Font size of the hidden tail of an emoji sequence and of emoticon markers.
pub const TAIL_SIZE: f32 = 1.0;
/// Sprites are this much larger than the text size, as in the official client.
const SCALE: f32 = 1.25;
/// See [`append_cluster`]: too small to see, big enough that sections do not merge.
const NO_MERGE: f32 = 0.001;
/// First code point of the emoticon markers (Supplementary Private Use Area-A, which no bundled
/// font uses); marker `n` names `crate::composer::shortcuts::EMOTICONS[n]`.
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
    /// The texture of the whole sheet.
    #[cfg(test)]
    pub fn texture_id(&self) -> egui::TextureId {
        self.texture.id()
    }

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

/// A sheet ready to upload: the picture, and the cell grid without its pixels.
struct Prepared {
    image: ColorImage,
    grid: EmojiSheet,
}

/// Converts the pixels for the upload, and lets go of the client's copy.
fn prepare(mut sheet: EmojiSheet) -> Option<Prepared> {
    let size = [sheet.width as usize, sheet.height as usize];
    if sheet.rgba.len() != size[0] * size[1] * 4 || sheet.cell_px() == 0 {
        log::warn!("ignoring a malformed emoji sheet");
        return None;
    }
    let image = ColorImage::from_rgba_unmultiplied(size, &sheet.rgba);
    // Never read again (only the cell grid is).
    sheet.rgba = Arc::from([]);
    Some(Prepared { image, grid: sheet })
}

/// Uploads the sheet and makes it the one [`paint`] uses in `ctx`.
fn upload(ctx: &Context, Prepared { image, grid }: Prepared) -> bool {
    let options = TextureOptions {
        mipmap_mode: Some(egui::TextureFilter::Linear),
        ..TextureOptions::LINEAR
    };
    let Some(texture) = crate::texture::load(ctx, "zalo-emoji-sheet", image, options) else {
        return false;
    };
    let rows = grid.height / grid.cell_px();
    let installed = Arc::new(Installed {
        texture,
        sheet: grid,
        rows,
    });
    ctx.data_mut(|d| d.insert_temp(slot(), installed));
    ctx.request_repaint();
    true
}

/// Uploads `sheet` at once.
#[cfg(test)]
pub fn install(ctx: &Context, sheet: EmojiSheet) {
    if let Some(prepared) = prepare(sheet) {
        upload(ctx, prepared);
    }
}

/// How long after a sheet failed to load it is tried again, in seconds.
const RETRY_AFTER: f64 = 60.0;

/// What a context has done about the client's sheet.
struct Keeping {
    source: EmojiSheetSource,
    step: Step,
    /// Gone with this: a load still waiting its turn is then not made.
    #[expect(dead_code, reason = "held to be dropped")]
    wanted: Arc<()>,
}

enum Step {
    Loading(Receiver<Option<Prepared>>),
    /// Not before this time of the context's clock.
    Failed(f64),
    Done,
}

type Kept = Arc<Mutex<Option<Keeping>>>;

fn kept_slot() -> Id {
    Id::unique("zalor-emoji-sheet-kept")
}

/// One sheet is decoded at a time: each is tens of megabytes on the way.
static LOADING: Mutex<()> = Mutex::new(());

/// Lets go of the sheet of `ctx`, whose picture the next frame's textures then free. [`keep`]
/// loads it again.
#[cfg(any(target_os = "android", test))]
pub(crate) fn forget(ctx: &Context) {
    ctx.data_mut(|d| {
        d.remove::<Arc<Installed>>(slot());
        d.remove::<Kept>(kept_slot());
    });
}

/// Gives `ctx` the client's sheet. Call each frame of every surface that draws text: each
/// context has textures of its own. It loads off the UI thread, once per context.
pub fn keep(ctx: &Context, state: &State) {
    let Some(source) = state.emoji_sheet() else {
        return;
    };
    let kept = ctx.data_mut(|d| d.get_temp_mut_or_default::<Kept>(kept_slot()).clone());
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    let now = ctx.input(|i| i.time);
    if let Some(keeping) = kept.as_mut().filter(|k| k.source == *source) {
        match &keeping.step {
            Step::Done => return,
            Step::Failed(again) if now < *again => return,
            Step::Failed(_) => {}
            Step::Loading(loaded) => {
                let prepared = match loaded.try_recv() {
                    Err(TryRecvError::Empty) => return,
                    Ok(prepared) => prepared,
                    Err(TryRecvError::Disconnected) => None,
                };
                keeping.step = if prepared.is_some_and(|p| upload(ctx, p)) {
                    Step::Done
                } else {
                    ctx.request_repaint_after(Duration::from_secs_f64(RETRY_AFTER));
                    Step::Failed(now + RETRY_AFTER)
                };
                return;
            }
        }
    }
    let wanted = Arc::new(());
    *kept = Some(Keeping {
        source: source.clone(),
        step: Step::Loading(start_loading(ctx, source.clone(), Arc::downgrade(&wanted))),
        wanted,
    });
}

/// Loads on a thread of its own, which wakes `ctx` when it is done. A thread that cannot be
/// started reads as a failed load.
fn start_loading(
    ctx: &Context,
    source: EmojiSheetSource,
    wanted: Weak<()>,
) -> Receiver<Option<Prepared>> {
    let (done, loaded) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    let load = move || {
        let _turn = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
        if wanted.strong_count() == 0 {
            return;
        }
        let prepared = source
            .load()
            .map_err(|e| log::warn!("cannot decode the emoji sheet: {e}"))
            .ok()
            .and_then(prepare);
        // Nobody listens once the context has a newer sheet or is gone.
        let _ = done.send(prepared);
        ctx.request_repaint();
    };
    #[cfg(not(target_arch = "wasm32"))]
    if let Err(e) = std::thread::Builder::new()
        .name("zalor-emoji".into())
        .spawn(load)
    {
        log::warn!("cannot load the emoji sheet: {e}");
    }
    #[cfg(target_arch = "wasm32")]
    load();
    loaded
}

/// The installed sheet, if any.
pub fn installed(ctx: &Context) -> Option<Arc<Installed>> {
    ctx.data(|d| d.get_temp::<Arc<Installed>>(slot()))
}

// ---- zalor's own art ----------------------------------------------------------------------------

/// The textures of [`faces`], one per picture, each drawn when it is first shown: drawing all of
/// them at once cost the first chat opened about 6 MB and most of its first frame.
type OwnArt = Arc<std::sync::Mutex<HashMap<char, Option<TextureHandle>>>>;

/// The texture of zalor's own picture of `c`.
fn own(ctx: &Context, c: char) -> Option<TextureHandle> {
    let cache: OwnArt = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<OwnArt>(Id::unique("zalor-emoji-own-art"))
            .clone()
    });
    let mut cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache
        .entry(c)
        .or_insert_with(|| {
            let options = TextureOptions {
                mipmap_mode: Some(egui::TextureFilter::Linear),
                ..TextureOptions::LINEAR
            };
            crate::texture::load(ctx, "zalor-emoji-art", faces::render(c)?, options)
        })
        .clone()
}

/// The code point whose own art stands for `key`: the emoji itself, or for a classic emoticon
/// (`:)`, `/-heart`) the Unicode emoji it stands for.
fn own_char(key: &str, fallback: &str) -> Option<char> {
    let c = if key.is_ascii() {
        faces::base_char(fallback)?
    } else {
        faces::base_char(key)?
    };
    faces::has(c).then_some(c)
}

/// Whether zalor draws `emoji` itself (what shows when there is no sheet).
#[cfg(test)]
fn has_art(emoji: &str) -> bool {
    faces::base_char(emoji).is_some_and(faces::has)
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

/// The most characters of one emoji. The longest real sequences have about ten; a text can join
/// thousands, which would be one "emoji" as long as the message.
const MAX_CLUSTER_CHARS: usize = 16;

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
        while i - start < MAX_CLUSTER_CHARS {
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
    // `LayoutJob::append` merges a section into the previous one when the format is the same and
    // there is no leading space: two emoji in a row would become one section and one picture.
    // A leading space of a thousandth of a point keeps them apart.
    job.append(&cluster[..first], leading.max(NO_MERGE), head);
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

/// The row of [`crate::composer::shortcuts::EMOTICONS`] that marker `c` names.
fn emoticon_index(c: char) -> Option<usize> {
    let n = u32::from(c).checked_sub(MARKER_BASE)? as usize;
    (n < crate::composer::shortcuts::EMOTICONS.len()).then_some(n)
}

/// Whether `c` is in the private-use range of the emoticon markers.
fn is_marker(c: char) -> bool {
    u32::from(c) >= MARKER_BASE
}

fn emoticon_key(marker: char) -> Option<&'static str> {
    crate::composer::shortcuts::EMOTICONS
        .get(emoticon_index(marker)?)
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

/// Draws the emoji of `galley` (painted at `pos`): from zalor's own art or the sheet when there
/// is one, else with the fonts in `fallback_color`.
pub fn paint(painter: &Painter, galley: &egui::Galley, pos: Pos2, fallback_color: Color32) {
    let spots = spots(galley);
    if spots.is_empty() {
        return;
    }
    let sheet = installed(painter.ctx());
    for spot in spots {
        let rect = spot.rect.translate(pos.to_vec2());
        // A message can hold thousands; only what shows is drawn.
        if !painter.clip_rect().intersects(rect) {
            continue;
        }
        let what = What {
            key: &spot.key,
            fallback: &spot.fallback,
            font: &spot.font,
            side: None,
        };
        draw(painter, sheet.as_deref(), &what, rect, fallback_color);
    }
}

/// Paints `galley` (made from a job built with [`append_text`] / [`append`]) at `pos`, then its
/// emoji, with the fallback font drawing in `fallback_color` where the art has none.
pub fn paint_galley(
    painter: &Painter,
    pos: Pos2,
    galley: &Arc<egui::Galley>,
    fallback_color: Color32,
) {
    painter.galley(pos, galley.clone(), Color32::PLACEHOLDER);
    paint(painter, galley, pos, fallback_color);
}

/// The most characters of one line that are laid out: more than any window shows.
const LINE_CHARS: usize = 512;

/// The part of `text` that one line can show. Names and previews come from outside and may be
/// of any length, and everything given to a layout is shaped, shown or not.
pub fn line_of(text: &str) -> &str {
    text.char_indices()
        .nth(LINE_CHARS)
        .map_or(text, |(at, _)| &text[..at])
}

/// A one-line job of `text` (cut where it does not fit once the caller sets the wrap width), the
/// replacement of `LayoutJob::simple_singleline` for user text: its emoji and emoticons are drawn
/// by [`paint_galley`].
pub fn single_line(text: &str, font: FontId, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    append_text(
        &mut job,
        line_of(text),
        0.0,
        &TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job
}

/// `painter.text` for user text: one line of `text` anchored at `pos`, its emoji and emoticons
/// drawn like the log's. Returns the rect it covers.
pub fn text(
    painter: &Painter,
    pos: Pos2,
    anchor: Align2,
    text: &str,
    font: FontId,
    color: Color32,
) -> Rect {
    let galley = painter.layout_job(single_line(text, font, color));
    let rect = anchor.anchor_size(pos, galley.size());
    paint_galley(painter, rect.min, &galley, color);
    rect
}

/// A wrapping label of `text` in `font` and `color`, with its emoji and emoticons drawn like the
/// log's (the replacement of `ui.label(RichText::new(text)...)` for user text).
pub fn label(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> Response {
    label_wrapped(ui, text, font, color, usize::MAX)
}

/// [`label`] cut to `rows` rows with an ellipsis.
pub fn label_wrapped(
    ui: &mut Ui,
    text: &str,
    font: FontId,
    color: Color32,
    rows: usize,
) -> Response {
    let mut job = LayoutJob::default();
    append_text(
        &mut job,
        text,
        0.0,
        &TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = ui.available_width();
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('\u{2026}');
    let galley = ui.painter().layout_job(job);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_galley(ui.painter(), rect.min, &galley, color);
    }
    response
}

/// What [`draw`] shows.
struct What<'a> {
    key: &'a str,
    fallback: &'a str,
    font: &'a FontId,
    /// The picture's side in points (default: the font size, a little larger).
    side: Option<f32>,
}

/// Draws one emoji centred in `rect`.
fn draw(painter: &Painter, sheet: Option<&Installed>, what: &What, rect: Rect, color: Color32) {
    let side = what
        .side
        .unwrap_or_else(|| (what.font.size * SCALE).min(rect.height().max(what.font.size)));
    let target = Rect::from_center_size(rect.center(), Vec2::splat(side));
    if let Some(sheet) = sheet
        && let Some(uv) = sheet.uv(what.key)
    {
        painter.image(
            sheet.texture.id(),
            target,
            uv,
            crate::tokens::overlay::UNTINTED,
        );
    } else if let Some(c) = own_char(what.key, what.fallback)
        && let Some(own) = own(painter.ctx(), c)
    {
        painter.image(
            own.id(),
            target,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            crate::tokens::overlay::UNTINTED,
        );
    } else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            what.fallback,
            what.font.clone(),
            color,
        );
    }
}

/// An emoji at `size` in a `cell`-sized square (reaction palette): from zalor's art or the sheet
/// when it has it, else with the emoji font. Clickable.
pub fn button(ui: &mut Ui, emoji: &str, size: f32, cell: f32) -> Response {
    button_in(ui, emoji, emoji, size, Vec2::splat(cell), false)
}

/// Draws the emoji with sheet key `key` as a `side` point picture centred in `rect` (the picker's
/// 26 px pictures in their roomier cells), with no hover or click handling of its own. `fallback`
/// is what the emoji font draws when neither the sheet nor zalor's art has it.
pub fn sprite(ui: &Ui, key: &str, fallback: &str, rect: Rect, side: f32) {
    let sheet = installed(ui.ctx());
    let color = ui.visuals().text_color();
    let font = FontId::proportional(side * 0.8);
    let what = What {
        key,
        fallback,
        font: &font,
        side: Some(side),
    };
    draw(ui.painter(), sheet.as_deref(), &what, rect, color);
}

/// The sheet key of reaction `emoji`: its Zalo emoticon (`👍` is `/-strong`), whose art differs
/// from the Unicode emoji's, when the sheet has that cell; else the emoji itself.
fn reaction_key<'a>(sheet: Option<&Installed>, emoji: &'a str) -> &'a str {
    zalor_model::emoji_set::REACTION_EMOJI
        .iter()
        .find(|(_, e)| *e == emoji)
        .map(|(code, _)| *code)
        .filter(|code| sheet.is_some_and(|s| s.uv(code).is_some()))
        .unwrap_or(emoji)
}

/// The Unicode emoji closest to a classic emoticon's code, for where there is no sheet to draw
/// it from; anything else as it is.
fn unicode_of(emoji: &str) -> &str {
    crate::composer::shortcuts::EMOTICONS
        .iter()
        .find(|(code, _)| *code == emoji)
        .map_or(emoji, |(_, unicode)| unicode)
}

/// What stands for a reaction's picture when the sheet has none: a code zalor does not know (a
/// new one from the server) gets a neutral face, never its letters. The code stays its name.
fn picture_of(emoji: &str) -> &str {
    let unicode = unicode_of(emoji);
    if unicode.len() > 1 && unicode.is_ascii() {
        crate::icons::SMILEY
    } else {
        unicode
    }
}

/// [`sprite`] for a reaction: Zalo's emoticon art, as the official client draws reactions. Some
/// reactions are kept as their text code (`:-dig`), which no cell this small has room for.
pub fn reaction(ui: &Ui, emoji: &str, rect: Rect, side: f32) {
    let sheet = installed(ui.ctx());
    let key = reaction_key(sheet.as_deref(), emoji);
    sprite(ui, key, picture_of(emoji), rect, side);
}

/// [`button`] for a reaction. Under the pointer the picture grows by [`HOVER_GROW`] over
/// [`HOVER_SECS`] and drops back at once, as Zalo PC's palette does
/// (`hover-reaction-icon`).
pub fn reaction_button(ui: &mut Ui, emoji: &str, size: f32, cell: f32) -> Response {
    let sheet = installed(ui.ctx());
    let key = reaction_key(sheet.as_deref(), emoji);
    button_in(ui, key, emoji, size, Vec2::splat(cell), true)
}

/// How much larger a hovered reaction is, and how long it takes to get there.
const HOVER_GROW: f32 = 0.3;
const HOVER_SECS: f32 = 0.1;

/// A reaction's picture `side` points wide at `center`, `opacity` of it.
pub fn reaction_picture(painter: &Painter, emoji: &str, center: Pos2, side: f32, opacity: f32) {
    let sheet = installed(painter.ctx());
    let font = FontId::proportional(side * 0.8);
    let fallback = picture_of(emoji);
    let what = What {
        key: reaction_key(sheet.as_deref(), emoji),
        fallback,
        font: &font,
        side: Some(side),
    };
    let mut painter = painter.clone();
    painter.multiply_opacity(opacity);
    let rect = Rect::from_center_size(center, Vec2::splat(side));
    let color = painter.ctx().global_style().visuals.text_color();
    draw(&painter, sheet.as_deref(), &what, rect, color);
}

fn button_in(ui: &mut Ui, key: &str, emoji: &str, size: f32, cell: Vec2, grows: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(cell, Sense::click());
    crate::components::named(&response, || emoji.to_owned());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            let p = crate::theme::palette(ui);
            ui.painter().rect_filled(rect, radius::CONTROL, p.row_hover);
        }
        let sheet = installed(ui.ctx());
        let color = ui.visuals().text_color();
        let font = FontId::proportional(size);
        // Without art, draw what the font can: the first code point.
        let fallback = picture_of(emoji)
            .chars()
            .next()
            .map(String::from)
            .unwrap_or_default();
        let grown_side = grows.then(|| {
            let hovered = response.hovered();
            let secs = if hovered && !crate::look::reduced_motion(ui.ctx()) {
                HOVER_SECS
            } else {
                0.0
            };
            let id = response.id.with("grow");
            let hover = ui.ctx().animate_bool_with_time(id, hovered, secs);
            // What `draw` gives an unsized picture, and the growth on top.
            (size * SCALE).min(rect.height().max(size)) * (1.0 + HOVER_GROW * hover)
        });
        let what = What {
            key,
            fallback: &fallback,
            font: &font,
            side: grown_side,
        };
        draw(ui.painter(), sheet.as_deref(), &what, rect, color);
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
