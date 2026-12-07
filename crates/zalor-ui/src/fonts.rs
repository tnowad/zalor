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
//! The tests below check that Inter alone covers the Vietnamese test string and that every icon
//! zalor uses is in the icon font.

use egui::{FontData, FontDefinitions, FontFamily, FontTweak};

/// Inter Regular 4.001, from craft-libs `crates/ui-contract/fonts/inter` at the pinned rev.
pub const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");

/// `Inter-SemiBold`, from the upstream Inter 4.0 release (`extras/ttf/Inter-SemiBold.ttf`),
/// subset with `pyftsubset` to the same code points as the bundled Regular.
pub const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");

/// Phosphor Icons, regular weight (`Phosphor.ttf` as shipped in the egui-phosphor 0.15 crate).
pub const PHOSPHOR: &[u8] = include_bytes!("../assets/fonts/Phosphor.ttf");

/// Noto Color Emoji 2.057 (Unicode 18.0), `COLRv1`, SIL OFL 1.1,
/// `assets/fonts/NotoColorEmoji-OFL.txt`.
pub const NOTO_COLOR_EMOJI: &[u8] = include_bytes!("../assets/fonts/Noto-COLRv1.ttf");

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
/// fallback, Noto Color Emoji before the monochrome emoji fallbacks, Phosphor as the last
/// proportional fallback, and the [`SEMIBOLD_FAMILY`]. Also adds `FontFamily::Name("inter")` with
/// only Inter and `FontFamily::Name("icons")` with only Phosphor, used by the tests.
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
        FontData::from_static(PHOSPHOR)
            .tweak(FontTweak {
                y_offset_factor: 0.1,
                ..Default::default()
            })
            .into(),
    );
    fonts.font_data.insert(
        NOTO_COLOR_EMOJI_NAME.to_owned(),
        FontData::from_static(NOTO_COLOR_EMOJI).into(),
    );
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, INTER.to_owned());
    // Before the monochrome `NotoEmoji-Regular`, or that face wins the fallback.
    let at = proportional
        .iter()
        .position(|name| name == "NotoEmoji-Regular")
        .unwrap_or(proportional.len());
    proportional.insert(at, NOTO_COLOR_EMOJI_NAME.to_owned());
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

/// Installs [`definitions`] on `ctx`.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(definitions());
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::FontId;
    use egui::epaint::text::{Fonts, TextOptions};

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
