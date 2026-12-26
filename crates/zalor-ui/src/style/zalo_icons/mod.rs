//! Zalo PC's own icons, drawn when `zalor icons extract` has put them in the data directory
//! ([`zalor_model::zalo_icons`]); zalor ships none of them.
//!
//! The set belongs to an [`egui::Context`]: [`attach`] it before the fonts are installed. The icon
//! font then sits just ahead of Phosphor, so each icon it has replaces the Phosphor glyph and
//! the rest fall through, in whatever colour and size the text has. Without a set (tests, web,
//! nothing extracted) nothing changes.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use egui::{
    Color32, ColorImage, Context, FontData, FontDefinitions, FontTweak, Id, Rect, TextureHandle,
    TextureOptions, vec2,
};
use image::RgbaImage;
use skrifa::MetadataProvider as _;
use zalor_model::reaction_burst::BurstArt;
use zalor_model::zalo_icons as names;

/// The font name of the extracted icons in [`FontDefinitions`].
pub const FONT_NAME: &str = "ZaloIcons";

/// Zalo's glyphs stand on the baseline in a full em; Phosphor's em reaches 1/16 below it, and
/// is drawn 0.1 low ([`crate::fonts`]).
const Y_OFFSET: f32 = 0.1;

/// Largest file read from the set.
const MAX_FILE: u64 = 8 * 1024 * 1024;

/// An extracted icon set, read into memory.
pub struct IconSet {
    font: Vec<u8>,
    chars: HashSet<char>,
    files: HashMap<&'static str, RgbaImage>,
    burst: Option<Arc<BurstArt>>,
}

impl IconSet {
    /// The set in `dir`, or `None` when there is no usable icon font there. Unreadable file-type
    /// pictures are skipped.
    pub fn load(dir: &Path) -> Option<Self> {
        let font = read(&dir.join(names::FONT))?;
        // epaint panics on a font it cannot parse.
        let Ok(parsed) = skrifa::FontRef::new(&font) else {
            log::warn!("the extracted icon font is damaged; extract the icons again");
            return None;
        };
        let chars = parsed
            .charmap()
            .mappings()
            .filter_map(|(c, _)| char::from_u32(c))
            .collect();
        let files = names::FILE_ICONS
            .iter()
            .filter_map(|&(kind, _)| {
                let png = read(&dir.join(names::FILES).join(format!("{kind}.png")))?;
                Some((kind, decode(&png)?))
            })
            .collect();
        let burst = read(&dir.join(names::BURST))
            .and_then(|bytes| BurstArt::parse(&bytes))
            .map(Arc::new);
        Some(Self {
            font,
            chars,
            files,
            burst,
        })
    }
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let len = std::fs::metadata(path).ok()?.len();
    (len <= MAX_FILE)
        .then(|| std::fs::read(path).ok())
        .flatten()
}

/// A PNG as premultiplied pixels, so that scaling it does not fringe.
fn decode(png: &[u8]) -> Option<RgbaImage> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    reader.limits(limits);
    let mut image = reader.decode().ok()?.into_rgba8();
    for pixel in image.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel.0 = Color32::from_rgba_unmultiplied(r, g, b, a).to_array();
    }
    Some(image)
}

fn set_id() -> Id {
    Id::unique("zalor-zalo-icons")
}

/// Gives `ctx` the set. Takes effect on text with the next [`crate::fonts::install`].
pub fn attach(ctx: &Context, set: IconSet) {
    ctx.data_mut(|d| d.insert_temp(set_id(), Arc::new(set)));
}

fn of(ctx: &Context) -> Option<Arc<IconSet>> {
    ctx.data(|d| d.get_temp(set_id()))
}

/// Attaches the set from zalor's data directory, when the user has extracted one.
#[cfg(not(target_arch = "wasm32"))]
pub fn attach_user_set(ctx: &Context) {
    let set = directories::ProjectDirs::from("", "", "zalor")
        .and_then(|d| IconSet::load(&d.data_dir().join(names::DIR)));
    if let Some(set) = set {
        attach(ctx, set);
    }
}

/// Adds the icon font of `ctx`'s set, if it has one, ahead of Phosphor.
pub fn add_font(ctx: &Context, fonts: &mut FontDefinitions) {
    let Some(set) = of(ctx) else {
        return;
    };
    let data = FontData::from_owned(set.font.clone()).tweak(FontTweak {
        y_offset_factor: Y_OFFSET,
        ..Default::default()
    });
    fonts.font_data.insert(FONT_NAME.to_owned(), data.into());
    for family in fonts.families.values_mut() {
        let at = family.iter().position(|f| f == crate::fonts::PHOSPHOR_NAME);
        if let Some(at) = at {
            family.insert(at, FONT_NAME.to_owned());
        }
    }
}

/// Whether the set has the glyph `c`: for the pictures zalor otherwise draws as shapes.
pub fn has(ctx: &Context, c: char) -> bool {
    of(ctx).is_some_and(|set| set.chars.contains(&c))
}

/// The reaction burst of `ctx`'s set, else zalor's own.
pub fn burst(ctx: &Context) -> Arc<BurstArt> {
    static STOCK: LazyLock<Arc<BurstArt>> = LazyLock::new(|| Arc::new(BurstArt::stock()));
    of(ctx)
        .and_then(|set| set.burst.clone())
        .unwrap_or_else(|| STOCK.clone())
}

/// Draws the coloured picture of a file of extension `ext` (or of a folder) over `rect`, as a
/// centred square. `false` when the set has none, and nothing is drawn.
pub fn paint_file(painter: &egui::Painter, rect: Rect, ext: &str, folder: bool) -> bool {
    let ctx = painter.ctx();
    let Some(set) = of(ctx) else {
        return false;
    };
    let kind = if folder {
        "folder"
    } else {
        names::file_kind(ext)
    };
    let Some(source) = set.files.get(kind) else {
        return false;
    };
    let side = rect.height().max(rect.width()).min(48.0);
    #[expect(clippy::cast_sign_loss, reason = "clamped to 1..=192")]
    let pixels = (side * ctx.pixels_per_point()).round().clamp(1.0, 192.0) as u32;
    let square = Rect::from_center_size(rect.center(), vec2(side, side));
    let texture = texture(ctx, source, kind, pixels);
    painter.image(
        texture.id(),
        square,
        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        crate::tokens::overlay::UNTINTED,
    );
    true
}

/// `source` scaled to the pixels it covers on screen, made once per size.
fn texture(ctx: &Context, source: &RgbaImage, kind: &str, pixels: u32) -> TextureHandle {
    let id = set_id().with((kind, pixels));
    if let Some(texture) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let scaled = image::imageops::resize(
        source,
        pixels,
        pixels,
        image::imageops::FilterType::Lanczos3,
    );
    let size = pixels as usize;
    let image = ColorImage::from_rgba_premultiplied([size, size], scaled.as_raw());
    let texture = ctx.load_texture(format!("zalo-{kind}"), image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

#[cfg(test)]
mod tests;
