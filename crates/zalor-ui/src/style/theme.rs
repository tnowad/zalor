//! Colours, font helpers and the egui [`Visuals`] for zalor's light and dark themes.
//!
//! The layout follows docs/ui-reference.md §1. The colours are the official client's design
//! tokens resolved for its light and dark themes (docs/ui-message-view.md §1 lists each token and
//! the variable it comes from); zalor keeps its own icon and artwork. Widgets read the palette of
//! the theme in use with [`palette`], so nothing else hard-codes colours.

use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, Theme, Ui, Visuals};

use crate::fonts;
use crate::look::{self, Accent};

/// Named colours of one theme (docs/ui-reference.md §1, "Colour palette").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Accent as text, icons and outlines: links, active tabs, own-message tints.
    pub primary: Color32,
    /// Accent as a fill under [`Palette::on_primary`]: buttons, checks, badges, the call strip.
    pub primary_fill: Color32,
    /// Text and icons drawn on `primary_fill`.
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
    /// The line under the conversation header.
    pub header_divider: Color32,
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
    /// Date / time separators in the log, and the delivery-status pill.
    pub day_pill: Color32,
    pub day_pill_text: Color32,
    /// The bubble shadow: a 1 px line under the bubble (`0 1px 1px`) and a faint 1 px halo
    /// around it (`0 0 1px`).
    pub bubble_shadow: Color32,
    pub bubble_halo: Color32,
    /// A 1 px ring drawn inside bubbles (the dark theme's inset highlight); `None` draws none.
    pub bubble_inset: Option<Color32>,
    /// The 1 px outline of an owner's or admin's bubble when the group highlights their
    /// messages (`.card.admin`, `--border-highlight`).
    pub admin_border: Color32,
    /// The send time inside a bubble.
    pub time_text: Color32,
    /// System lines (joins, renames…) and the sender-name pill over media.
    pub notice_bg: Color32,
    /// A reply quote inside an own / another's bubble.
    pub quote_own: Color32,
    pub quote_other: Color32,
    /// The reaction chip and the react button.
    pub reaction_bg: Color32,
    /// The round buttons of a bubble's hover menu.
    pub floating_menu: Color32,
    pub error: Color32,
    pub warn: Color32,
    /// Done, answered, open: icons of cards and call lines.
    pub positive: Color32,
    /// Modal backdrop.
    pub scrim: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const LIGHT: Palette = Palette {
    // --button-primary-normal / --link. As text it is a step darker than the official #0068ff,
    // which reaches only 4.0:1 on the grey pages and 4.2:1 on own bubbles; under white text
    // the official colour reads.
    primary: rgb(0x00_61ec),
    primary_fill: rgb(0x00_68ff),
    on_primary: Color32::WHITE,
    teal: rgb(0x0d_9488),
    // --layer-background-leftmenu, and its selected tile (rgba(0,0,0,.25) over it).
    rail_bg: rgb(0x00_5ae0),
    rail_active: rgb(0x00_43a8),
    rail_icon: Color32::WHITE,
    // --layer-background.
    surface: Color32::WHITE,
    list_bg: Color32::WHITE,
    // --layer-background-CSC: behind the message view.
    chat_bg: rgb(0xeb_ecf0),
    page_bg: rgb(0xeb_ecf0),
    input_bg: rgb(0xeb_ecf0),
    // --text-primary, --text-secondary.
    text: rgb(0x08_1b3a),
    text_secondary: rgb(0x53_627a),
    // --divider (rgba(0,0,0,.15)) over white.
    divider: rgb(0xd9_d9d9),
    header_divider: rgb(0xc8_c8cc),
    // --layer-background-selected, --layer-background-hover.
    row_selected: rgb(0xe5_f1ff),
    row_hover: rgb(0xf1_f2f4),
    // --blue-message, --white-message.
    bubble_own: rgb(0xe5_f1ff),
    bubble_own_border: None,
    bubble_other: Color32::WHITE,
    bubble_other_border: None,
    // --icon-count-noti-enable-bg / -disable-bg.
    badge: rgb(0xc3_1818),
    badge_muted: rgb(0x66_718a),
    // --timestamp is rgba(0,0,0,.2), on which white text does not read; darker here.
    day_pill: Color32::from_black_alpha(130),
    day_pill_text: Color32::WHITE,
    // --shadow-bubble: 0 0 1px and 0 1px 1px of rgba(21,39,71,.25).
    bubble_shadow: Color32::from_rgba_unmultiplied_const(21, 39, 71, 64),
    bubble_halo: Color32::from_rgba_unmultiplied_const(21, 39, 71, 14),
    bubble_inset: None,
    // --border-highlight.
    admin_border: rgb(0x66_a6ff),
    // --N90.
    time_text: rgb(0x44_546f),
    // --bg-message-info: hsla(0,0%,100%,.85).
    notice_bg: Color32::from_rgba_unmultiplied_const(255, 255, 255, 217),
    // --blue-quote, --white-quote.
    quote_own: rgb(0xc7_e0ff),
    quote_other: rgb(0xeb_ecf0),
    // --reaction-background, --floating-menu (hsla(0,0%,100%,.8)).
    reaction_bg: Color32::WHITE,
    floating_menu: Color32::from_rgba_unmultiplied_const(255, 255, 255, 204),
    // --text-errors, --text-warning.
    error: rgb(0xc3_1818),
    warn: rgb(0xb5_4708),
    positive: rgb(0x15_803d),
    scrim: Color32::from_black_alpha(140),
};

pub const DARK: Palette = Palette {
    // Lighter than the dark theme's --B60, so that links read at 4.5:1 on dark bubbles; fills
    // under white text stay dark.
    primary: rgb(0x66_a6ff),
    primary_fill: rgb(0x00_68ff),
    on_primary: Color32::WHITE,
    teal: rgb(0x2d_d4bf),
    // --layer-background-navbar-normal and its selected tile (white .05 over it).
    rail_bg: rgb(0x12_1416),
    rail_active: rgb(0x1e_2022),
    rail_icon: rgb(0xdf_e2e7),
    // --layer-background.
    surface: rgb(0x22_262b),
    list_bg: rgb(0x22_262b),
    // --layer-background-CSC.
    chat_bg: rgb(0x16_191d),
    page_bg: rgb(0x16_191d),
    // --layer-background-subtle.
    input_bg: rgb(0x1d_2025),
    text: rgb(0xdf_e2e7),
    text_secondary: rgb(0x9f_acbc),
    // --divider (white .1) over --layer-background.
    divider: rgb(0x38_3c40),
    header_divider: rgb(0x38_3c40),
    row_selected: rgb(0x1f_344d),
    // --layer-background-hover (white .05) over --layer-background.
    row_hover: rgb(0x2d_3136),
    bubble_own: rgb(0x1f_344d),
    bubble_own_border: None,
    bubble_other: rgb(0x28_2d33),
    bubble_other_border: None,
    badge: rgb(0xd3_2f2f),
    badge_muted: rgb(0x59_6473),
    // --timestamp: white .05 is nearly invisible on the dark log; a little more keeps the
    // pill readable.
    day_pill: Color32::from_rgba_unmultiplied_const(255, 255, 255, 20),
    day_pill_text: rgb(0xdf_e2e7),
    // --shadow-bubble: rgba(3,4,4,.5) and an inset ring of rgba(188,214,240,.08).
    bubble_shadow: Color32::from_rgba_unmultiplied_const(3, 4, 4, 128),
    bubble_halo: Color32::from_rgba_unmultiplied_const(3, 4, 4, 64),
    bubble_inset: Some(Color32::from_rgba_unmultiplied_const(188, 214, 240, 20)),
    // --border-highlight.
    admin_border: rgb(0x42_6d9e),
    // --N90.
    time_text: rgb(0xd4_d7de),
    // --bg-message-info: white .05.
    notice_bg: Color32::from_rgba_unmultiplied_const(255, 255, 255, 13),
    // --blue-quote (black .3) over the own bubble, --white-quote.
    quote_own: rgb(0x16_2436),
    quote_other: rgb(0x22_262b),
    reaction_bg: rgb(0x1d_2025),
    floating_menu: Color32::from_rgba_unmultiplied_const(255, 255, 255, 26),
    error: rgb(0xff_7a7a),
    warn: rgb(0xff_cd29),
    positive: rgb(0x4a_de80),
    scrim: Color32::from_black_alpha(140),
};

/// The colours an accent changes in one theme.
struct Tint {
    primary: u32,
    fill: u32,
    own: u32,
    quote: u32,
    rail: u32,
    rail_active: u32,
    admin: u32,
}

const fn tinted(base: Palette, t: &Tint) -> Palette {
    Palette {
        primary: rgb(t.primary),
        primary_fill: rgb(t.fill),
        rail_bg: rgb(t.rail),
        rail_active: rgb(t.rail_active),
        row_selected: rgb(t.own),
        bubble_own: rgb(t.own),
        quote_own: rgb(t.quote),
        admin_border: rgb(t.admin),
        ..base
    }
}

const fn light_tint(primary: u32, own: u32, quote: u32, rail_active: u32, admin: u32) -> Tint {
    Tint {
        primary,
        fill: primary,
        own,
        quote,
        rail: primary,
        rail_active,
        admin,
    }
}

/// The dark rail stays grey.
const fn dark_tint(primary: u32, fill: u32, own: u32, quote: u32, admin: u32) -> Tint {
    Tint {
        primary,
        fill,
        own,
        quote,
        rail: 0x12_1416,
        rail_active: 0x1e_2022,
        admin,
    }
}

/// In the order of [`Accent::ALL`], after the official blue.
static LIGHT_TINTS: [Palette; 5] = [
    tinted(
        LIGHT,
        &light_tint(0x0f_6e66, 0xda_f2ee, 0xc2_e9e2, 0x0a_524c, 0x5e_b8ac),
    ),
    tinted(
        LIGHT,
        &light_tint(0x16_6a32, 0xe0_f4e4, 0xca_ebd1, 0x0f_4d24, 0x6c_bb80),
    ),
    tinted(
        LIGHT,
        &light_tint(0x66_27c9, 0xef_e8ff, 0xe4_daff, 0x4c_1d96, 0xab_90f0),
    ),
    tinted(
        LIGHT,
        &light_tint(0xab_1148, 0xff_e6ee, 0xff_d2df, 0x80_0c36, 0xf0_8cab),
    ),
    tinted(
        LIGHT,
        &light_tint(0x8f_4300, 0xff_eeda, 0xff_e0bb, 0x6b_3200, 0xe0_9a55),
    ),
];

static DARK_TINTS: [Palette; 5] = [
    tinted(
        DARK,
        &dark_tint(0x35_c8b5, 0x0f_766e, 0x17_3b38, 0x10_2a28, 0x2f_7a72),
    ),
    tinted(
        DARK,
        &dark_tint(0x4f_cd7d, 0x15_7a3b, 0x1d_3a28, 0x13_281b, 0x35_7a4c),
    ),
    tinted(
        DARK,
        &dark_tint(0xbd_a5ff, 0x6d_28d9, 0x31_2a52, 0x22_1d3b, 0x6b_55b0),
    ),
    tinted(
        DARK,
        &dark_tint(0xff_9dbb, 0xb8_1853, 0x47_2533, 0x31_1a24, 0x9c_4866),
    ),
    tinted(
        DARK,
        &dark_tint(0xf7_a857, 0x9c_4a00, 0x42_301d, 0x2e_2215, 0x8f_6230),
    ),
];

/// The palette of a theme with an accent.
pub fn palette_with(dark: bool, accent: Accent) -> &'static Palette {
    let tints = if dark { &DARK_TINTS } else { &LIGHT_TINTS };
    match accent {
        Accent::Blue => palette_of(dark),
        Accent::Teal => &tints[0],
        Accent::Green => &tints[1],
        Accent::Purple => &tints[2],
        Accent::Rose => &tints[3],
        Accent::Orange => &tints[4],
    }
}

/// Puts the user's accent into effect.
pub(crate) fn use_accent(ctx: &egui::Context, accent: Accent) {
    look::choose(ctx, |c| c.accent = accent);
}

/// The palette of the light or the dark theme as it looks now, for what has no [`Ui`].
pub(crate) fn palette_in(ctx: &egui::Context, dark: bool) -> &'static Palette {
    look::of(ctx, dark).palette()
}

/// The stock palette of a theme, whatever the user chose.
pub fn palette_of(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

/// The palette of the theme `ui` is drawn in.
pub fn palette(ui: &Ui) -> &'static Palette {
    palette_in(ui.ctx(), ui.visuals().dark_mode)
}

thread_local! {
    /// What text is enlarged by for the system's text size, past what the zoom gives
    /// ([`crate::layout::set_system_text_rest`]). Per thread: the UI has one, each test its own.
    static TEXT_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

/// `size` as text of that size is drawn. Icons keep theirs.
pub(crate) fn scaled(size: f32) -> f32 {
    size * TEXT_SCALE.get()
}

pub(crate) fn text_scale() -> f32 {
    TEXT_SCALE.get()
}

/// Sets the factor of [`scaled`], egui's own text styles with it.
#[cfg(any(target_os = "android", test))]
pub(crate) fn set_text_scale(ctx: &egui::Context, scale: f32) {
    let id = egui::Id::unique("zalor-text-scale");
    let styled: f32 = ctx.data(|d| d.get_temp(id)).unwrap_or(1.0);
    TEXT_SCALE.set(scale);
    if (styled - scale).abs() < 0.001 {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, scale));
    for theme in [Theme::Light, Theme::Dark] {
        let mut style = (*ctx.style_of(theme)).clone();
        style.text_styles = egui::style::default_text_styles();
        for font in style.text_styles.values_mut() {
            font.size *= scale;
        }
        ctx.set_style_of(theme, style);
    }
    ctx.request_repaint();
}

/// `Inter-SemiBold` at exactly `size`: letters inside a picture of fixed size (initials).
pub(crate) fn semibold_fixed(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(fonts::SEMIBOLD_FAMILY.into()))
}

/// Inter Regular at `size`.
pub fn regular(size: f32) -> FontId {
    FontId::proportional(scaled(size))
}

/// `Inter-SemiBold` at `size`, for names and titles. Needs [`fonts::install`].
pub fn semibold(size: f32) -> FontId {
    FontId::new(
        scaled(size),
        FontFamily::Name(fonts::SEMIBOLD_FAMILY.into()),
    )
}

/// egui visuals built on the stock light or dark ones.
/// How much of a disabled control's own colour is left on its ground: enough to read at 3:1 in
/// both themes, little enough to look switched off.
pub const DISABLED_ALPHA: f32 = 0.75;

pub fn visuals(theme: Theme) -> Visuals {
    visuals_with(theme, Accent::Blue)
}

fn visuals_with(theme: Theme, accent: Accent) -> Visuals {
    let dark = theme == Theme::Dark;
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let p = palette_with(dark, accent);
    v.disabled_alpha = DISABLED_ALPHA;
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
        color: Color32::from_black_alpha(if dark { 90 } else { 28 }),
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
    crate::input_mode::install(ctx);
    crate::focus_keys::install(ctx);
    ctx.set_visuals_of(Theme::Light, visuals(Theme::Light));
    ctx.set_visuals_of(Theme::Dark, visuals(Theme::Dark));
    for theme in [Theme::Light, Theme::Dark] {
        let mut style = (*ctx.style_of(theme)).clone();
        spare(&mut style, look::choices(ctx).light);
        ctx.set_style_of(theme, style);
    }
}

/// What a weak device goes without.
fn spare(style: &mut egui::Style, light: bool) {
    // Hinting is most of the cost of a glyph seen for the first time, and every glyph is drawn
    // up to four times over for the places between two pixels. Neither shows on a phone's
    // screen.
    if light || cfg!(target_os = "android") {
        style.visuals.text_options.font_hinting = false;
        style.visuals.text_options.subpixel_binning = false;
    }
    if light {
        style.animation_time = 0.0;
        style.visuals.window_shadow = Shadow::NONE;
        style.visuals.popup_shadow = Shadow::NONE;
    }
}

/// Re-applies the themes with the desktop's accent colour (xdg-desktop-portal `accent-color`)
/// on links and text selection, or the stock look for `None`. The rest of the palette keeps the
/// official client's colours. An accent the user chose wins over the desktop's.
pub fn apply_accent(ctx: &egui::Context, accent: Option<[u8; 3]>) {
    look::choose(ctx, |c| c.desktop_accent = accent);
}

/// Restyles both themes from the choices kept on the context ([`crate::look`]).
pub(crate) fn restyle(ctx: &egui::Context) {
    let c = look::choices(ctx);
    // High contrast keeps its own colours.
    let accent = if c.high_contrast {
        Accent::Blue
    } else {
        c.accent
    };
    let desktop = c
        .desktop_accent
        .filter(|_| !c.high_contrast && accent == Accent::Blue);
    let animation_time = if c.reduce_motion {
        0.0
    } else {
        egui::Style::default().animation_time
    };
    for theme in [Theme::Light, Theme::Dark] {
        let mut style = (*ctx.style_of(theme)).clone();
        // The stroke width is high contrast's alone: start from the stock one.
        style.visuals = accent_visuals(theme, accent, desktop);
        if c.high_contrast {
            crate::contrast::strengthen(theme, &mut style.visuals);
        }
        style.animation_time = animation_time;
        spare(&mut style, c.light);
        ctx.set_style_of(theme, style);
    }
}

fn accent_visuals(theme: Theme, accent: Accent, desktop: Option<[u8; 3]>) -> Visuals {
    let mut v = visuals_with(theme, accent);
    if let Some([r, g, b]) = desktop {
        let c = Color32::from_rgb(r, g, b);
        v.hyperlink_color = c;
        v.selection.bg_fill = c.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0, c);
    }
    v
}

/// WCAG's contrast ratio of `text` on the opaque `ground`; a translucent text or ground is
/// first laid over what is below it.
#[cfg(test)]
pub(crate) fn contrast(text: Color32, ground: Color32) -> f32 {
    let luminance = |c: Color32| {
        let linear = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
    };
    let (a, b) = (luminance(ground.blend(text)), luminance(ground));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_reads_on_its_ground_in_both_themes() {
        use crate::tokens::{overlay, status};
        let mut low = Vec::new();
        let themes = Accent::ALL.into_iter().flat_map(|a| {
            [
                (format!("light {a:?}"), palette_with(false, a)),
                (format!("dark {a:?}"), palette_with(true, a)),
            ]
        });
        for (theme, p) in themes {
            let grounds = [
                p.surface,
                p.list_bg,
                p.page_bg,
                p.input_bg,
                p.row_selected,
                p.row_hover,
                p.bubble_own,
                p.bubble_other,
            ];
            let mut pairs = Vec::new();
            for ground in grounds {
                pairs.extend([
                    ("text", p.text, ground),
                    ("text_secondary", p.text_secondary, ground),
                    ("primary", p.primary, ground),
                    ("error", p.error, ground),
                ]);
                // Selected text, on the tint the visuals lay under it.
                let selected = ground.blend(p.primary.gamma_multiply(0.35));
                pairs.push(("selection", p.text, selected));
                // Focus rings and outlines need 3:1.
                let ring = contrast(p.primary, ground);
                if ring < 3.0 {
                    low.push(format!("{theme} focus ring on {ground:?}: {ring:.2}"));
                }
            }
            pairs.extend([
                ("on_primary", p.on_primary, p.primary_fill),
                ("rail_icon", p.rail_icon, p.rail_bg),
                ("badge", overlay::FG, p.badge),
                ("badge_muted", overlay::FG, p.badge_muted),
                ("day_pill", p.day_pill_text, p.chat_bg.blend(p.day_pill)),
                ("time", p.time_text, p.bubble_own),
                ("quote_own", p.text_secondary, p.quote_own),
                ("quote_other", p.text_secondary, p.quote_other),
                ("warn", p.warn, p.surface),
                ("accept", overlay::FG, status::ACCEPT),
                ("decline", overlay::FG, status::DECLINE),
                ("caution", overlay::FG, status::CAUTION),
                ("neutral", overlay::FG, status::NEUTRAL),
            ]);
            for (name, text, ground) in pairs {
                let ratio = contrast(text, ground);
                if ratio < 4.5 {
                    low.push(format!("{theme} {name} on {ground:?}: {ratio:.2}"));
                }
            }
        }
        assert!(low.is_empty(), "{}", low.join("\n"));
    }

    /// The rest of what carries words or icons, in every accent and in high contrast: words at
    /// 4.5:1, icons and marks at 3:1.
    #[test]
    fn every_other_word_and_icon_reads_in_every_look() {
        use crate::contrast::{HIGH_DARK, HIGH_LIGHT};
        let mut low = Vec::new();
        let mut looks = vec![
            ("light high".to_owned(), &HIGH_LIGHT),
            ("dark high".to_owned(), &HIGH_DARK),
        ];
        for a in Accent::ALL {
            looks.push((format!("light {a:?}"), palette_with(false, a)));
            looks.push((format!("dark {a:?}"), palette_with(true, a)));
        }
        for (look, p) in looks {
            let notice = p.chat_bg.blend(p.notice_bg);
            let floating = p.chat_bg.blend(p.floating_menu);
            let bubbles = [p.bubble_own, p.bubble_other];
            let mut words = vec![
                ("rail selected", p.rail_icon, p.rail_active),
                ("system line", p.text_secondary, notice),
                ("system line name", p.text, notice),
                ("reaction count", p.text, p.reaction_bg),
                ("new messages", p.primary, p.chat_bg),
                ("on the chat", p.text_secondary, p.chat_bg),
                ("warn on a page", p.warn, p.page_bg),
            ];
            let mut marks = vec![
                ("hover button", p.text_secondary, floating),
                ("reaction button", p.text_secondary, p.reaction_bg),
            ];
            for ground in bubbles {
                words.push(("time", p.time_text, ground));
                marks.push(("call or done icon", p.positive, ground));
                marks.push(("warning icon", p.warn, ground));
            }
            for ground in [p.surface, p.list_bg, p.page_bg] {
                marks.push(("done or online", p.positive, ground));
                marks.push(("unread badge", p.badge, ground));
            }
            // The keyboard's ring: the accent on what is around it, and on a button the
            // accent fills, the line within in the colour of its words.
            for ground in [p.surface, p.list_bg, p.page_bg, p.chat_bg] {
                marks.push(("focus ring", p.primary, ground));
            }
            marks.push((
                "focus ring on a filled button",
                p.on_primary,
                p.primary_fill,
            ));
            // A switch and a checkbox show their state with the white knob or tick.
            marks.push(("switch knob, on", Color32::WHITE, p.primary_fill));
            let off = crate::components::switch::off_track(look.starts_with("dark"));
            marks.push(("switch knob, off", Color32::WHITE, off));
            marks.push(("switch off, on the page", off, p.surface));
            for (pairs, least) in [(words, 4.5), (marks, 3.0)] {
                for (name, ink, ground) in pairs {
                    let ratio = contrast(ink, ground);
                    if ratio < least {
                        low.push(format!("{look} {name}: {ratio:.2} < {least}"));
                    }
                }
            }
        }
        low.sort();
        low.dedup();
        assert!(low.is_empty(), "{}", low.join("\n"));
    }

    /// Disabled controls are faded, and still read: words, glyphs and outlines at 3:1.
    #[test]
    fn disabled_controls_read_at_3_to_1() {
        let mut low = Vec::new();
        for (theme, p, v) in [
            ("light", &LIGHT, visuals(Theme::Light)),
            ("dark", &DARK, visuals(Theme::Dark)),
        ] {
            // As egui fades a disabled widget.
            let fade = |c: Color32| c.gamma_multiply(v.disabled_alpha);
            for ground in [p.surface, p.list_bg, p.page_bg] {
                // A button: its label and its box are faded together.
                let filled = ground.blend(fade(p.input_bg));
                for (name, ink, under) in [
                    ("button", fade(p.text_secondary), filled),
                    ("text button or icon", fade(p.text_secondary), ground),
                    ("check or switch", fade(p.primary), ground),
                ] {
                    let ratio = contrast(ink, under);
                    if ratio < 3.0 {
                        low.push(format!("{theme} {name} on {under:?}: {ratio:.2}"));
                    }
                }
            }
        }
        assert!(low.is_empty(), "{}", low.join("\n"));
    }

    #[test]
    fn the_accent_recolours_links_and_selection_only() {
        let ctx = egui::Context::default();
        apply(&ctx);
        apply_accent(&ctx, Some([0x35, 0x84, 0xe4]));
        let v = ctx.style_of(Theme::Dark).visuals.clone();
        assert_eq!(v.hyperlink_color, Color32::from_rgb(0x35, 0x84, 0xe4));
        assert_eq!(v.panel_fill, DARK.surface);
        apply_accent(&ctx, None);
        assert_eq!(
            ctx.style_of(Theme::Dark).visuals.hyperlink_color,
            DARK.primary
        );
    }

    #[test]
    fn a_chosen_accent_wins_over_the_desktops() {
        let ctx = egui::Context::default();
        apply(&ctx);
        apply_accent(&ctx, Some([1, 2, 3]));
        use_accent(&ctx, Accent::Rose);
        let v = ctx.style_of(Theme::Light).visuals.clone();
        assert_eq!(v.hyperlink_color, palette_with(false, Accent::Rose).primary);
        use_accent(&ctx, Accent::Blue);
        let v = ctx.style_of(Theme::Light).visuals.clone();
        assert_eq!(v.hyperlink_color, Color32::from_rgb(1, 2, 3));
    }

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
