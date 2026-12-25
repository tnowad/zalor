//! The high-contrast colours: text reads at 7:1, and controls and bubbles have outlines. They
//! win over the accent and over what is behind the messages ([`crate::look::Look`]).

use egui::{Color32, Stroke, Theme, Visuals};

use crate::theme::{DARK, LIGHT, Palette};

/// The divider stroke of the high-contrast visuals.
const HIGH_STROKE: f32 = 1.5;

const fn rgb(hex: u32) -> Color32 {
    let [_, r, g, b] = hex.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

pub const HIGH_LIGHT: Palette = Palette {
    primary: rgb(0x00_3a99),
    primary_fill: rgb(0x00_47b3),
    rail_bg: rgb(0x00_3a99),
    rail_active: rgb(0x00_1f57),
    text: Color32::BLACK,
    text_secondary: rgb(0x1f_2937),
    time_text: rgb(0x1f_2937),
    divider: rgb(0x4b_5563),
    header_divider: rgb(0x4b_5563),
    bubble_own_border: Some(rgb(0x00_47b3)),
    bubble_other_border: Some(rgb(0x4b_5563)),
    badge: rgb(0x8b_0000),
    badge_muted: rgb(0x37_4151),
    day_pill: Color32::from_black_alpha(210),
    error: rgb(0x8b_0000),
    warn: rgb(0x6b_2a00),
    positive: rgb(0x0b_4f22),
    ..LIGHT
};

pub const HIGH_DARK: Palette = Palette {
    primary: rgb(0xb3_d4ff),
    primary_fill: rgb(0x00_47b3),
    text: Color32::WHITE,
    text_secondary: rgb(0xe5_e7eb),
    time_text: rgb(0xe5_e7eb),
    divider: rgb(0x9c_a3af),
    header_divider: rgb(0x9c_a3af),
    bubble_own_border: Some(rgb(0x9e_cbff)),
    bubble_other_border: Some(rgb(0x9c_a3af)),
    error: rgb(0xff_c4c4),
    warn: rgb(0xff_e08a),
    positive: rgb(0x9f_f0bd),
    ..DARK
};

/// Turns ordinary visuals of `theme` into high-contrast ones.
pub(crate) fn strengthen(theme: Theme, v: &mut Visuals) {
    let p = match theme {
        Theme::Light => &HIGH_LIGHT,
        Theme::Dark => &HIGH_DARK,
    };
    v.weak_text_color = Some(p.text_secondary);
    v.hyperlink_color = p.primary;
    v.error_fg_color = p.error;
    v.warn_fg_color = p.warn;
    v.window_stroke = Stroke::new(HIGH_STROKE, p.divider);
    v.selection.stroke = Stroke::new(2.0, p.primary);
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke.color = p.text;
    w.noninteractive.bg_stroke = Stroke::new(HIGH_STROKE, p.divider);
    w.inactive.fg_stroke.color = p.text;
    w.inactive.bg_stroke = Stroke::new(1.0, p.divider);
    w.hovered.fg_stroke.color = p.text;
    w.hovered.bg_stroke = Stroke::new(HIGH_STROKE, p.text);
    w.active.fg_stroke.color = p.primary;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |c: Color32| {
            let linear = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn high_contrast_text_reads_at_seven_to_one() {
        for p in [&HIGH_LIGHT, &HIGH_DARK] {
            for ground in [
                p.surface,
                p.list_bg,
                p.chat_bg,
                p.page_bg,
                p.input_bg,
                p.bubble_own,
                p.bubble_other,
                p.row_selected,
                p.row_hover,
            ] {
                for text in [p.text, p.text_secondary, p.primary] {
                    let got = contrast(text, ground);
                    assert!(got >= 7.0, "{text:?} on {ground:?}: {got}");
                }
            }
            assert!(contrast(p.on_primary, p.primary_fill) >= 7.0);
        }
    }
}
