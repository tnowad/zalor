//! The emoji picker (composer) and the quick-reaction strip (message log).
//!
//! The full picker ([`picker`]) follows the official one: categories (from the generated
//! [`crate::emoji_data`] table), search by Unicode name, and up to [`MAX_RECENT`] recently
//! used emoji first.
//!
//! Emoji render with egui's bundled monochrome emoji fonts (`NotoEmoji` and `emoji-icon-font`, the
//! `monochrome_emoji_fonts` feature) until colour emoji are enabled (docs/ui-reference.md §5
//! step 2). The lists avoid variation selectors (U+FE0F) and ZWJ
//! sequences, which those fonts cannot shape; a test checks that every one has glyphs.

use egui::{Button, FontId, Response, RichText, Ui, vec2};

/// The quick reactions offered on a message, in the usual order.
pub const REACTIONS: [&str; 6] = ["👍", "❤", "😆", "😮", "😢", "😡"];

const COLUMNS: usize = 8;
const CELL: f32 = 34.0;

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

/// Most recently used emoji kept (as the official picker).
pub const MAX_RECENT: usize = 24;

/// The full picker's state: search text, the category in view, recently used emoji.
#[derive(Clone, Debug, Default)]
pub struct Picker {
    pub search: String,
    /// The category tab to scroll to on the next frame.
    jump: Option<usize>,
    /// Most recent first.
    pub recent: Vec<String>,
}

impl Picker {
    /// Moves `emoji` to the front of the recent list.
    pub fn used(&mut self, emoji: &str) {
        self.recent.retain(|e| e != emoji);
        self.recent.insert(0, emoji.to_owned());
        self.recent.truncate(MAX_RECENT);
    }
}

/// Emoji whose name contains every word of `query` (case-insensitive), in table order.
pub fn search(query: &str) -> Vec<&'static str> {
    let words: Vec<String> = query.split_whitespace().map(fold).collect();
    if words.is_empty() {
        return Vec::new();
    }
    crate::emoji_data::CATEGORIES
        .iter()
        .flat_map(|(_, _, list)| list.iter())
        .filter(|(_, name)| {
            let name = fold(name);
            words.iter().all(|w| name.contains(w.as_str()))
        })
        .map(|(e, _)| *e)
        .collect()
}

fn fold(s: &str) -> String {
    let folded = zalor_model::text::fold_vietnamese(s);
    // A few Vietnamese words for the common emoji.
    for (vi, en) in [
        ("cuoi", "smil"),
        ("tim", "heart"),
        ("khoc", "cry"),
        ("buon", "sad"),
        ("gian", "angry"),
        ("thich", "thumbs up"),
        ("hoa", "flower"),
        ("meo", "cat"),
        ("cho", "dog"),
        ("lua", "fire"),
        ("sao", "star"),
    ] {
        if folded == vi {
            return en.to_owned();
        }
    }
    folded
}

/// The full emoji picker: a search field, category tabs (Recent first when there is one) and a
/// scrolling grid with a heading per category. Returns the emoji the user clicked (also added to
/// the recent list).
#[allow(clippy::too_many_lines)] // search, tabs and the grid
pub fn picker(ui: &mut Ui, state: &mut Picker) -> Option<String> {
    let mut picked: Option<String> = None;
    ui.set_width(8.0 * (CELL + 2.0) + 16.0);
    ui.add(
        egui::TextEdit::singleline(&mut state.search)
            .hint_text(format!("{} Search emoji", crate::icons::MAGNIFYING_GLASS))
            .desired_width(f32::INFINITY),
    );
    let categories = crate::emoji_data::CATEGORIES;
    let has_recent = !state.recent.is_empty();
    // Tabs: the first emoji of each category.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if has_recent
            && crate::widgets::icon_button(
                ui,
                crate::composer::icons::CLOCK_COUNTER_CLOCKWISE,
                26.0,
                "Recently used",
                true,
                false,
            )
            .clicked()
        {
            state.jump = Some(0);
            state.search.clear();
        }
        for (i, (_, title, list)) in categories.iter().enumerate() {
            let icon = list.first().map_or("?", |(e, _)| e);
            if ui
                .add_sized(
                    [26.0, 26.0],
                    Button::new(RichText::new(icon).font(FontId::proportional(15.0)))
                        .frame_when_inactive(false),
                )
                .on_hover_text(*title)
                .clicked()
            {
                state.jump = Some(i + 1);
                state.search.clear();
            }
        }
    });
    ui.separator();
    let jump = state.jump.take();
    egui::ScrollArea::vertical()
        .id_salt("zalor-emoji-picker")
        .max_height(280.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            let mut cell = |ui: &mut Ui, emoji: &str, name: &str| {
                let r = emoji_button(ui, emoji, 20.0);
                let r = if name.is_empty() {
                    r
                } else {
                    r.on_hover_text(name)
                };
                if r.clicked() {
                    picked = Some(emoji.to_owned());
                }
            };
            if !state.search.trim().is_empty() {
                let found = search(&state.search);
                if found.is_empty() {
                    ui.weak("No emoji found");
                }
                for row in found.chunks(COLUMNS) {
                    ui.horizontal(|ui| {
                        for e in row {
                            cell(ui, e, "");
                        }
                    });
                }
                return;
            }
            let heading = |ui: &mut Ui, title: &str, scroll: bool| {
                let r = ui.label(RichText::new(title).small().strong());
                if scroll {
                    r.scroll_to_me(Some(egui::Align::TOP));
                }
            };
            if has_recent {
                heading(ui, "Recently used", jump == Some(0));
                let recent = state.recent.clone();
                for row in recent.chunks(COLUMNS) {
                    ui.horizontal(|ui| {
                        for e in row {
                            cell(ui, e, "");
                        }
                    });
                }
            }
            for (i, (_, title, list)) in categories.iter().enumerate() {
                heading(ui, title, jump == Some(i + 1));
                for row in list.chunks(COLUMNS) {
                    ui.horizontal(|ui| {
                        for (e, name) in row {
                            cell(ui, e, name);
                        }
                    });
                }
            }
        });
    if let Some(e) = &picked {
        state.used(e);
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::text::{Fonts, TextOptions};

    #[test]
    fn every_emoji_has_glyphs() {
        let mut fonts = Fonts::new(TextOptions::default(), crate::fonts::definitions());
        for emoji in &REACTIONS {
            assert!(
                fonts.has_glyphs(&FontId::proportional(20.0), emoji),
                "no glyph for {emoji:?}"
            );
            assert_eq!(emoji.chars().count(), 1, "{emoji:?} is a sequence");
        }
    }

    #[test]
    fn full_table_has_glyphs_and_single_code_points() {
        let mut fonts = Fonts::new(TextOptions::default(), crate::fonts::definitions());
        let mut n = 0;
        for (_, _, list) in crate::emoji_data::CATEGORIES {
            for (emoji, name) in *list {
                assert!(
                    fonts.has_glyphs(&FontId::proportional(20.0), emoji),
                    "{name}"
                );
                assert_eq!(emoji.chars().count(), 1);
                n += 1;
            }
        }
        assert!(n > 700, "{n}");
    }

    #[test]
    fn search_and_recent() {
        assert!(search("black heart").contains(&"\u{2764}"));
        assert!(search("tim").contains(&"\u{2764}"));
        assert!(search("grinning").contains(&"\u{1f600}"));
        assert!(search("   ").is_empty());
        let mut p = Picker::default();
        for i in 0..30 {
            p.used(&i.to_string());
        }
        p.used("5");
        assert_eq!(p.recent.len(), MAX_RECENT);
        assert_eq!(p.recent[0], "5");
    }

    #[test]
    fn grid_and_strip_draw_headless() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(reaction_strip(ui), None);
            let mut p = Picker::default();
            p.used("\u{1f600}");
            assert_eq!(picker(ui, &mut p), None);
            p.search = "cat".into();
            assert_eq!(picker(ui, &mut p), None);
        });
        out.textures_delta.clear();
    }
}
