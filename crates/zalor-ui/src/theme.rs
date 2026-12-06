//! Colours, font helpers and the egui [`Visuals`] for zalor's light and dark themes.
//!
//! The layout follows docs/ui-reference.md §1; the accent colours are zalor's own (the indigo and
//! teal of `packaging/icons/io.github.tnowad.Zalor.svg`), not the official client's blue. Widgets
//! read the palette of the theme in use with [`palette`], so nothing else hard-codes colours.

use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, Theme, Ui, Visuals};

use crate::fonts;

/// Named colours of one theme (docs/ui-reference.md §1, "Colour palette").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Accent: links, active tabs, the send button, own-message tints.
    pub primary: Color32,
    /// Text and icons drawn on `primary`.
    pub on_primary: Color32,
    /// The second brand colour (the icon's teal), for small accents.
    pub teal: Color32,
    /// Nav rail background and its selected tile.
    pub rail_bg: Color32,
    pub rail_active: Color32,
    pub rail_icon: Color32,
    /// Panels: header, composer, info panel, modals.
    pub surface: Color32,
    /// The chat-list column.
    pub list_bg: Color32,
    /// Behind the message log.
    pub chat_bg: Color32,
    /// Behind settings / contacts pages and the bands between info-panel sections.
    pub page_bg: Color32,
    /// Search fields and other filled inputs.
    pub input_bg: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub divider: Color32,
    pub row_selected: Color32,
    pub row_hover: Color32,
    pub bubble_own: Color32,
    /// 1 px border of own bubbles; `None` draws none.
    pub bubble_own_border: Option<Color32>,
    pub bubble_other: Color32,
    pub bubble_other_border: Option<Color32>,
    /// Unread badges.
    pub badge: Color32,
    /// Unread badge of a muted conversation.
    pub badge_muted: Color32,
    /// Date / time separators in the log.
    pub day_pill: Color32,
    pub day_pill_text: Color32,
    pub error: Color32,
    pub warn: Color32,
    /// Modal backdrop.
    pub scrim: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const LIGHT: Palette = Palette {
    primary: rgb(0x4f_46e5),
    on_primary: Color32::WHITE,
    teal: rgb(0x0d_9488),
    rail_bg: rgb(0x43_38ca),
    rail_active: rgb(0x31_2e81),
    rail_icon: Color32::WHITE,
    surface: Color32::WHITE,
    list_bg: Color32::WHITE,
    chat_bg: rgb(0xee_f0f3),
    page_bg: rgb(0xeb_ecf0),
    input_bg: rgb(0xeb_ecf0),
    text: rgb(0x0f_1b2d),
    text_secondary: rgb(0x6b_7a90),
    divider: rgb(0xe1_e4ea),
    row_selected: rgb(0xe8_e9fd),
    row_hover: rgb(0xf3_f5f6),
    bubble_own: rgb(0xe8_e9fd),
    bubble_own_border: Some(rgb(0xcb_cdf8)),
    bubble_other: Color32::WHITE,
    bubble_other_border: Some(rgb(0xe1_e4ea)),
    badge: rgb(0xe5_383b),
    badge_muted: rgb(0xa0_a8b4),
    day_pill: Color32::from_rgba_premultiplied(0x90, 0x97, 0xa0, 0xd9),
    day_pill_text: Color32::WHITE,
    error: rgb(0xd9_2d20),
    warn: rgb(0xb5_4708),
    scrim: Color32::from_black_alpha(77),
};

pub const DARK: Palette = Palette {
    primary: rgb(0x81_8cf8),
    on_primary: rgb(0x10_1030),
    teal: rgb(0x2d_d4bf),
    rail_bg: rgb(0x23_2152),
    rail_active: rgb(0x37_30a3),
    rail_icon: Color32::WHITE,
    surface: rgb(0x25_262a),
    list_bg: rgb(0x1e_1f22),
    chat_bg: rgb(0x16_171a),
    page_bg: rgb(0x1b_1c1f),
    input_bg: rgb(0x30_3237),
    text: rgb(0xe6_e8eb),
    text_secondary: rgb(0x9a_a3ae),
    divider: rgb(0x36_383e),
    row_selected: rgb(0x33_3560),
    row_hover: rgb(0x2c_2e33),
    bubble_own: rgb(0x3a_3f9e),
    bubble_own_border: None,
    bubble_other: rgb(0x2e_3036),
    bubble_other_border: None,
    badge: rgb(0xe5_484d),
    badge_muted: rgb(0x5c_626c),
    day_pill: rgb(0x34_373e),
    day_pill_text: rgb(0xd0_d4da),
    error: rgb(0xf9_7066),
    warn: rgb(0xfd_b022),
    scrim: Color32::from_black_alpha(140),
};

/// The palette of a theme.
pub fn palette_of(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

/// The palette of the theme `ui` is drawn in.
pub fn palette(ui: &Ui) -> &'static Palette {
    palette_of(ui.visuals().dark_mode)
}

/// Inter Regular at `size`.
pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

/// `Inter-SemiBold` at `size`, for names and titles. Needs [`fonts::install`].
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(fonts::SEMIBOLD_FAMILY.into()))
}

/// egui visuals built on the stock light or dark ones.
pub fn visuals(theme: Theme) -> Visuals {
    let (mut v, p) = match theme {
        Theme::Light => (Visuals::light(), &LIGHT),
        Theme::Dark => (Visuals::dark(), &DARK),
    };
    v.panel_fill = p.surface;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0, p.divider);
    v.extreme_bg_color = p.input_bg;
    v.text_edit_bg_color = Some(p.input_bg);
    v.faint_bg_color = p.page_bg;
    v.hyperlink_color = p.primary;
    v.error_fg_color = p.error;
    v.warn_fg_color = p.warn;
    v.weak_text_color = Some(p.text_secondary);
    v.selection.bg_fill = p.primary.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.primary);
    v.text_cursor.stroke = Stroke::new(2.0, p.primary);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    let shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(if p == &DARK { 90 } else { 28 }),
    };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;

    let w = &mut v.widgets;
    w.noninteractive.fg_stroke.color = p.text;
    w.noninteractive.bg_stroke.color = p.divider;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.inactive.weak_bg_fill = p.input_bg;
    w.inactive.bg_fill = p.input_bg;
    w.inactive.fg_stroke.color = p.text;
    w.hovered.weak_bg_fill = p.row_hover;
    w.hovered.bg_fill = p.row_hover;
    w.hovered.fg_stroke.color = p.text;
    w.hovered.bg_stroke = Stroke::new(1.0, p.divider);
    w.active.weak_bg_fill = p.row_selected;
    w.active.bg_fill = p.row_selected;
    w.active.fg_stroke.color = p.primary;
    w.active.bg_stroke = Stroke::new(1.0, p.primary);
    w.open.weak_bg_fill = p.row_selected;
    w.open.bg_fill = p.row_selected;
    for w in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        w.corner_radius = CornerRadius::same(6);
    }
    v
}

/// Sets zalor's visuals for both themes on `ctx`. Call once at start-up, after
/// [`fonts::install`].
pub fn apply(ctx: &egui::Context) {
    ctx.set_visuals_of(Theme::Light, visuals(Theme::Light));
    ctx.set_visuals_of(Theme::Dark, visuals(Theme::Dark));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_sets_both_themes() {
        let ctx = egui::Context::default();
        apply(&ctx);
        for (theme, p) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
            let style = ctx.style_of(theme);
            let v = &style.visuals;
            assert_eq!(v.dark_mode, theme == Theme::Dark);
            assert_eq!(v.panel_fill, p.surface);
            assert_eq!(v.extreme_bg_color, p.input_bg);
            assert_eq!(v.hyperlink_color, p.primary);
            assert_eq!(v.weak_text_color(), p.text_secondary);
            assert_eq!(v.widgets.inactive.corner_radius, CornerRadius::same(6));
            assert_eq!(v.window_corner_radius, CornerRadius::same(8));
        }
    }

    #[test]
    fn palette_follows_the_ui_theme() {
        let ctx = egui::Context::default();
        apply(&ctx);
        for (theme, p) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
            ctx.set_theme(theme);
            let mut seen = None;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                seen = Some(*palette(ui));
            });
            out.textures_delta.clear();
            assert_eq!(seen.as_ref(), Some(p));
        }
    }

    #[test]
    fn text_contrasts_with_its_backgrounds() {
        // A cheap sanity check against swapped tokens: text must be far from the surfaces.
        fn luma(c: Color32) -> f32 {
            0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
        }
        for p in [&LIGHT, &DARK] {
            for bg in [
                p.surface,
                p.chat_bg,
                p.bubble_own,
                p.bubble_other,
                p.row_selected,
            ] {
                assert!((luma(p.text) - luma(bg)).abs() > 120.0, "{p:?}");
            }
        }
    }
}
