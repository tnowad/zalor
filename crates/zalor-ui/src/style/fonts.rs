//! Fonts.
//!
//! egui's default proportional face (Ubuntu-Light) lacks many Vietnamese letters such as `ổ` and
//! `ạ` (Latin Extended Additional), so they would render as tofu. zalor bundles **Inter**
//! (SIL OFL 1.1, `assets/fonts/OFL.txt`, the same file craft-ui ships) and puts it first in the
//! proportional family, with egui's faces kept as fallbacks (emoji, symbols). `Inter-SemiBold` is a
//! second family for names and titles ([`crate::theme::semibold`]).
//!
//! Icons come from **Phosphor Icons** (regular weight, MIT, `assets/fonts/Phosphor-LICENSE.txt`),
//! appended as the last proportional fallback. Its glyphs sit in the Private Use Area, so they
//! never shadow text; [`crate::icons`] names the code points.
//!
//! The large faces (Noto Color Emoji, Phosphor) are embedded Brotli-compressed and decoded once on
//! first use, the same trade-off egui makes for its browser font bundle: the executable stores
//! ~2.8 MB instead of ~5.5 MB of raw font data. `brotli` quality 11 / window 22 was used to make
//! the `.ttf.br` files; the `.ttf` they came from is described below.
//!
//! The tests below check that Inter alone covers the Vietnamese test string and that every icon
//! zalor uses is in the icon font.

use std::io::Read as _;
use std::sync::OnceLock;

use egui::{FontData, FontDefinitions, FontFamily, FontTweak};

/// Inter Regular 4.001, from craft-libs `crates/ui-contract/fonts/inter` at the pinned rev.
pub const INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");

/// `Inter-SemiBold`, from the upstream Inter 4.0 release (`extras/ttf/Inter-SemiBold.ttf`),
/// subset with `pyftsubset` to the same code points as the bundled Regular.
pub const INTER_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.ttf");

/// Uncompressed size of the bundled `Phosphor.ttf`.
const PHOSPHOR_LEN: usize = 488_636;

/// Uncompressed size of the bundled `Noto-COLRv1.ttf`.
const NOTO_COLOR_EMOJI_LEN: usize = 5_038_236;

/// Phosphor Icons, regular weight (`Phosphor.ttf` as shipped in the egui-phosphor 0.15 crate),
/// Brotli-compressed on disk.
pub fn phosphor() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| {
        decompress(
            include_bytes!("../../assets/fonts/Phosphor.ttf.br"),
            PHOSPHOR_LEN,
        )
    })
}

/// Noto Color Emoji 2.057 (Unicode 18.0), `COLRv1`, SIL OFL 1.1,
/// `assets/fonts/NotoColorEmoji-OFL.txt`, Brotli-compressed on disk.
#[cfg(not(target_arch = "wasm32"))]
pub fn noto_color_emoji() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| {
        decompress(
            include_bytes!("../../assets/fonts/Noto-COLRv1.ttf.br"),
            NOTO_COLOR_EMOJI_LEN,
        )
    })
}

/// The web build does not embed the colour emoji (2.4 MB): the page downloads the file after the
/// first picture and hands it to [`set_noto_color_emoji`]. Until then egui's one-colour emoji
/// stand in.
#[cfg(any(target_arch = "wasm32", test))]
static FETCHED_EMOJI: OnceLock<Vec<u8>> = OnceLock::new();

/// The colour emoji font, once it is here.
#[cfg_attr(not(target_arch = "wasm32"), expect(clippy::unnecessary_wraps))]
fn color_emoji() -> Option<&'static [u8]> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Some(noto_color_emoji())
    }
    #[cfg(target_arch = "wasm32")]
    {
        FETCHED_EMOJI.get().map(Vec::as_slice)
    }
}

/// Takes the downloaded `Noto-COLRv1.ttf.br`. Returns false when it is not the file this build was
/// made with; the next [`install`] then goes on without it.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn set_noto_color_emoji(packed: &[u8]) -> bool {
    let Some(font) = decompress_exact(packed, NOTO_COLOR_EMOJI_LEN) else {
        return false;
    };
    let _ = FETCHED_EMOJI.set(font);
    true
}

/// Brotli data of exactly `expected` bytes, reading no more than that.
fn decompress_exact(packed: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut decoded = Vec::with_capacity(expected);
    brotli_decompressor::Decompressor::new(packed, 4096)
        .take(expected as u64 + 1)
        .read_to_end(&mut decoded)
        .ok()?;
    (decoded.len() == expected).then_some(decoded)
}

/// Decodes a Brotli-compressed bundled font, checking the expected raw length.
fn decompress(packed: &'static [u8], expected: usize) -> Vec<u8> {
    decompress_exact(packed, expected).expect("bundled font is valid Brotli data")
}

/// The font name of Inter in [`definitions`].
pub const INTER: &str = "Inter";
/// The font name of `Inter-SemiBold` in [`definitions`].
pub const INTER_SEMIBOLD_NAME: &str = "Inter-SemiBold";
/// The font name of the icon font in [`definitions`].
pub const PHOSPHOR_NAME: &str = "Phosphor";
/// The font name of Noto Color Emoji in [`definitions`].
pub const NOTO_COLOR_EMOJI_NAME: &str = "NotoColorEmoji";

/// `FontFamily::Name` of the semibold family: `Inter-SemiBold`, then the proportional fallbacks.
pub const SEMIBOLD_FAMILY: &str = "inter-semibold";

/// A string with the Vietnamese letters most likely to be missing from a Latin-only face.
pub const VIETNAMESE_SAMPLE: &str = "Tiếng Việt ổ ạ ữ ươ Ư ỗ ặ đ Đ";

/// egui's default fonts with Inter first in the proportional family and as the last monospace
/// fallback, Noto Color Emoji after egui's icon fallback, Phosphor as the last proportional
/// fallback, and the [`SEMIBOLD_FAMILY`]. Also adds `FontFamily::Name("inter")` with only Inter and
/// `FontFamily::Name("icons")` with only Phosphor, used by the tests.
pub fn definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        INTER.to_owned(),
        FontData::from_static(INTER_REGULAR).into(),
    );
    fonts.font_data.insert(
        INTER_SEMIBOLD_NAME.to_owned(),
        FontData::from_static(INTER_SEMIBOLD).into(),
    );
    // Phosphor's glyphs sit a little high next to Inter (egui-phosphor applies the same tweak).
    fonts.font_data.insert(
        PHOSPHOR_NAME.to_owned(),
        FontData::from_static(phosphor())
            .tweak(FontTweak {
                y_offset_factor: 0.1,
                ..Default::default()
            })
            .into(),
    );
    let emoji = color_emoji();
    if let Some(bytes) = emoji {
        fonts.font_data.insert(
            NOTO_COLOR_EMOJI_NAME.to_owned(),
            FontData::from_static(bytes).into(),
        );
    }
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, INTER.to_owned());
    // Keep egui's own icon face (`egui-icons`, for `egui::special_emojis`) ahead of colour emoji,
    // and put colour emoji before any monochrome emoji fallback that a feature may have added.
    let at = proportional
        .iter()
        .position(|name| name == "NotoEmoji-Regular")
        .unwrap_or(proportional.len());
    if emoji.is_some() {
        proportional.insert(at, NOTO_COLOR_EMOJI_NAME.to_owned());
    }
    proportional.push(PHOSPHOR_NAME.to_owned());
    let mut semibold = proportional.clone();
    semibold.insert(0, INTER_SEMIBOLD_NAME.to_owned());
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD_FAMILY.into()), semibold);
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push(INTER.to_owned());
    fonts
        .families
        .insert(FontFamily::Name("inter".into()), vec![INTER.to_owned()]);
    fonts.families.insert(
        FontFamily::Name("icons".into()),
        vec![PHOSPHOR_NAME.to_owned()],
    );
    fonts
}

/// Installs [`definitions`] on `ctx`, with the extracted Zalo icons when it has them
/// ([`crate::zalo_icons`]).
pub fn install(ctx: &egui::Context) {
    let mut fonts = definitions();
    crate::zalo_icons::add_font(ctx, &mut fonts);
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::FontId;
    use egui::epaint::text::{Fonts, TextOptions};

    #[test]
    fn compressed_fonts_decode_to_ttf() {
        for font in [phosphor(), noto_color_emoji()] {
            assert_eq!(&font[..4], &[0x00, 0x01, 0x00, 0x00], "not a TrueType font");
        }
    }

    #[test]
    fn a_fetched_emoji_font_must_be_the_one_built_with() {
        let packed = include_bytes!("../../assets/fonts/Noto-COLRv1.ttf.br");
        assert!(!set_noto_color_emoji(b"<html>not found</html>"));
        assert!(!set_noto_color_emoji(&packed[..packed.len() / 2]));
        assert!(!set_noto_color_emoji(include_bytes!(
            "../../assets/fonts/Phosphor.ttf.br"
        )));
        assert!(set_noto_color_emoji(packed));
    }

    #[test]
    fn inter_alone_covers_vietnamese() {
        let mut fonts = Fonts::new(TextOptions::default(), definitions());
        let inter_only = FontId::new(14.0, FontFamily::Name("inter".into()));
        for c in VIETNAMESE_SAMPLE.chars().filter(|c| !c.is_whitespace()) {
            assert!(fonts.has_glyph(&inter_only, c), "Inter lacks {c:?}");
        }
        assert!(fonts.has_glyphs(&FontId::proportional(14.0), VIETNAMESE_SAMPLE));
    }

    #[test]
    fn semibold_covers_vietnamese_and_comes_first() {
        let defs = definitions();
        let family = &defs.families[&FontFamily::Name(SEMIBOLD_FAMILY.into())];
        assert_eq!(
            family.first().map(String::as_str),
            Some(INTER_SEMIBOLD_NAME)
        );
        let mut fonts = Fonts::new(TextOptions::default(), definitions());
        let semibold_only = FontId::new(14.0, FontFamily::Name("semibold-only".into()));
        let mut only = definitions();
        only.families.insert(
            FontFamily::Name("semibold-only".into()),
            vec![INTER_SEMIBOLD_NAME.to_owned()],
        );
        let mut only = Fonts::new(TextOptions::default(), only);
        for c in VIETNAMESE_SAMPLE.chars().filter(|c| !c.is_whitespace()) {
            assert!(only.has_glyph(&semibold_only, c), "SemiBold lacks {c:?}");
        }
        assert!(fonts.has_glyphs(&crate::theme::semibold(14.0), VIETNAMESE_SAMPLE));
    }

    #[test]
    fn inter_is_the_primary_proportional_face() {
        let defs = definitions();
        let proportional = &defs.families[&FontFamily::Proportional];
        assert_eq!(proportional.first().map(String::as_str), Some(INTER));
        assert_eq!(proportional.last().map(String::as_str), Some(PHOSPHOR_NAME));
    }

    #[test]
    fn emoji_font_has_colour_glyphs() {
        use egui::Color32;
        let mut fonts = Fonts::new(TextOptions::default(), definitions());
        let galley = fonts.with_pixels_per_point(1.0).layout_no_wrap(
            "😀".into(),
            FontId::proportional(20.0),
            Color32::WHITE,
        );
        let glyph = &galley.rows[0].row.glyphs[0];
        assert!(glyph.is_color, "colour emoji font is not enabled");
        assert!(
            !glyph.uv_rect.is_nothing(),
            "colour glyph did not rasterize"
        );
    }

    #[test]
    fn every_icon_is_in_the_icon_font() {
        let mut fonts = Fonts::new(TextOptions::default(), definitions());
        let icons_only = FontId::new(16.0, FontFamily::Name("icons".into()));
        for (name, icon) in crate::icons::ALL {
            assert!(fonts.has_glyphs(&icons_only, icon), "Phosphor lacks {name}");
            // And the normal text font falls back to it.
            assert!(
                fonts.has_glyphs(&FontId::proportional(16.0), icon),
                "{name}"
            );
        }
    }
}
