//! The emoji picker (composer) and the quick-reaction strip (message log).
//!
//! Emoji render with egui's bundled monochrome emoji fonts (`NotoEmoji` and `emoji-icon-font`, the
//! `monochrome_emoji_fonts` feature) until colour emoji are enabled (docs/ui-reference.md §5
//! step 2). The lists avoid variation selectors (U+FE0F) and ZWJ
//! sequences, which those fonts cannot shape; a test checks that every one has glyphs.

use egui::{Button, FontId, Response, RichText, Ui, vec2};

/// Common emoji for the picker grid, grouped roughly as smileys, gestures, hearts and objects.
pub const EMOJI: &[&str] = &[
    "😀", "😃", "😄", "😁", "😆", "😅", "😂", "😊", "😇", "😉", "😌", "😍", "😘", "😗", "😙", "😚",
    "😋", "😛", "😝", "😜", "😎", "😏", "😒", "😞", "😔", "😟", "😕", "😣", "😖", "😫", "😩", "😢",
    "😭", "😤", "😠", "😡", "😳", "😱", "😨", "😰", "😥", "😓", "😶", "😐", "😑", "😬", "😯", "😦",
    "😧", "😮", "😲", "😴", "😪", "😵", "😷", "👍", "👎", "👌", "👏", "🙌", "🙏", "💪", "👋", "✌",
    "👀", "❤", "💔", "💯", "🔥", "✨", "🎉", "🎂", "🎁", "🌹", "☕", "🍻", "👻", "💀", "😺", "😹",
    "😻", "🌸", "🌞", "⭐", "🌈", "🍀", "🍕", "🍰", "🎵", "💤", "💡", "📌", "✅", "❌",
];

/// The quick reactions offered on a message, in the usual order.
pub const REACTIONS: [&str; 6] = ["👍", "❤", "😆", "😮", "😢", "😡"];

const COLUMNS: usize = 8;
const CELL: f32 = 34.0;

/// Shows the picker grid. Returns the emoji the user clicked.
pub fn grid(ui: &mut Ui) -> Option<&'static str> {
    let mut picked = None;
    ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
    egui::ScrollArea::vertical()
        .max_height(240.0)
        .auto_shrink([true, true])
        .show(ui, |ui| {
            egui::Grid::new("zalor-emoji-grid")
                .spacing(vec2(2.0, 2.0))
                .show(ui, |ui| {
                    for (i, emoji) in EMOJI.iter().enumerate() {
                        if emoji_button(ui, emoji, 20.0).clicked() {
                            picked = Some(*emoji);
                        }
                        if (i + 1) % COLUMNS == 0 {
                            ui.end_row();
                        }
                    }
                });
        });
    picked
}

/// Shows the quick-reaction strip in a row. Returns the emoji the user clicked.
pub fn reaction_strip(ui: &mut Ui) -> Option<&'static str> {
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for emoji in REACTIONS {
            if emoji_button(ui, emoji, 22.0).clicked() {
                picked = Some(emoji);
            }
        }
    });
    picked
}

fn emoji_button(ui: &mut Ui, emoji: &str, size: f32) -> Response {
    ui.add_sized(
        [CELL, CELL],
        Button::new(RichText::new(emoji).font(FontId::proportional(size)))
            .frame_when_inactive(false),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::text::{Fonts, TextOptions};

    #[test]
    fn every_emoji_has_glyphs() {
        let mut fonts = Fonts::new(TextOptions::default(), crate::fonts::definitions());
        for emoji in EMOJI.iter().chain(&REACTIONS) {
            assert!(
                fonts.has_glyphs(&FontId::proportional(20.0), emoji),
                "no glyph for {emoji:?}"
            );
            assert_eq!(emoji.chars().count(), 1, "{emoji:?} is a sequence");
        }
    }

    #[test]
    fn grid_and_strip_draw_headless() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(grid(ui), None);
            assert_eq!(reaction_strip(ui), None);
        });
        out.textures_delta.clear();
    }
}
