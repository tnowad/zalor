//! Phosphor code points the composer uses beyond [`crate::icons`] (names as in egui-phosphor).

pub const TEXT_B: &str = "\u{E5BE}";
pub const TEXT_ITALIC: &str = "\u{E5C0}";
pub const TEXT_UNDERLINE: &str = "\u{E5C4}";
pub const TEXT_STRIKETHROUGH: &str = "\u{E5C2}";
pub const TEXT_A_UNDERLINE: &str = "\u{ED34}";
pub const TEXT_T: &str = "\u{E48A}";
pub const ERASER: &str = "\u{E21E}";
pub const LIST_BULLETS: &str = "\u{E2F2}";
pub const LIST_NUMBERS: &str = "\u{E2F6}";
pub const TEXT_INDENT: &str = "\u{EA1E}";
pub const TEXT_OUTDENT: &str = "\u{EA1C}";
pub const ARROW_U_UP_LEFT: &str = "\u{E08A}";
pub const ARROW_U_UP_RIGHT: &str = "\u{E08C}";
pub const BANK: &str = "\u{E0B4}";
pub const CHART_BAR: &str = "\u{E150}";
pub const ALARM: &str = "\u{E006}";
pub const NOTE_PENCIL: &str = "\u{E34C}";
pub const QUOTES: &str = "\u{E660}";
pub const CLOCK_COUNTER_CLOCKWISE: &str = "\u{E1A0}";
pub const AT: &str = "\u{E0AC}";

#[cfg(test)]
mod tests {
    use egui::FontId;
    use egui::epaint::text::{Fonts, TextOptions};

    #[test]
    fn icon_font_has_every_composer_icon() {
        let mut fonts = Fonts::new(TextOptions::default(), crate::fonts::definitions());
        let family = egui::FontFamily::Name("icons".into());
        for icon in [
            super::TEXT_B,
            super::TEXT_ITALIC,
            super::TEXT_UNDERLINE,
            super::TEXT_STRIKETHROUGH,
            super::TEXT_A_UNDERLINE,
            super::TEXT_T,
            super::ERASER,
            super::LIST_BULLETS,
            super::LIST_NUMBERS,
            super::TEXT_INDENT,
            super::TEXT_OUTDENT,
            super::ARROW_U_UP_LEFT,
            super::ARROW_U_UP_RIGHT,
            super::BANK,
            super::CHART_BAR,
            super::ALARM,
            super::NOTE_PENCIL,
            super::QUOTES,
            super::CLOCK_COUNTER_CLOCKWISE,
            super::AT,
        ] {
            assert!(
                fonts.has_glyphs(&FontId::new(16.0, family.clone()), icon),
                "{:?}",
                icon.chars().next()
            );
        }
    }
}
