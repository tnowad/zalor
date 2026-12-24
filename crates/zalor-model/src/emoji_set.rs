//! Zalo's own emoji (the "Zalo" section of its picker) and the geometry of its sprite sheet.
//!
//! These are facts about the official sheet (docs/re/emoji.md), written down by hand so the
//! picker's first section and the built-in fallback table do not depend on the web client's
//! bundle. The sheet itself is never bundled; the client downloads it at runtime.

/// Where the 64 px sheet is served (the web client's `emojiImg`). Fetched once and cached.
pub const SHEET_URL: &str =
    "https://chat.zalo.me/assets/emoji.1e7786c93c8a0c1773f165e2de2fd129.png?v=20180604";

/// Zalo reaction icons (`rIcon`) and the emoji zalor shows for them. Single code points without
/// variation selectors, so egui's emoji fonts draw them; a test checks the glyphs. The first six
/// are the official palette (`zalo_client`'s
/// `reaction_icons::PALETTE`); icons not listed are
/// shown as their text.
pub const REACTION_EMOJI: &[(&str, &str)] = &[
    (":>", "😆"),
    (":-h", "😡"),
    (":-((", "😢"),
    ("/-strong", "👍"),
    (":o", "😮"),
    ("/-heart", "❤"),
    ("/-weak", "👎"),
    ("--b", "😓"),
    (":d", "😄"),
    (":')", "😂"),
    (":-*", "😘"),
    (":3", "😊"),
    (":b", "😛"),
    (";d", "😁"),
    (":~", "😍"),
    (";p", "😜"),
    (":*", "😗"),
    (";o", "😲"),
    (":((", "😭"),
    (":p", "😋"),
    (":$", "😳"),
    ("x-)", "😵"),
    ("8-)", "😎"),
    (":(", "😞"),
    (":|", "😐"),
    (":z", "😴"),
    (":-o", "😱"),
    (":-bye", "👋"),
    (":handclap", "👏"),
    ("/-break", "💔"),
    ("/-ok", "👌"),
    ("/-v", "✌"),
    ("/-thanks", "🙏"),
    ("/-punch", "💪"),
    ("/-rose", "🌹"),
    ("/-bd", "🎂"),
    ("\u{1F381}", "🎁"),
];

/// The rest of Zalo's reaction icons that its emoticon sheet has a picture for, shown (and
/// stored) as their text code. With [`REACTION_EMOJI`] they are the extended reaction picker.
pub const EXTRA_REACTIONS: &[&str] = &[
    ":)", "&-(", ";-)", ":))", ";-d", ";g", "|-)", ":!", ":l", ":;", ";f", ":v", ":wipe", ":-dig",
    "b-)", ":-r", ":-<", ";-s", ";?", ";-x", ":-f", ";!", ";xx", ">-|", "p-(", ":--|", ":q", ";-a",
    "8*", ":x", ":t", ";-/", ":-l", "$-)", "/-fade", "/-bome", "/-shit", "/-li", "/-share", "_()_",
    "/-no", "/-bad", "/-loveu",
];

/// Cells across the sheet: the web client draws a cell with `background-size: 5100% auto`.
pub const SHEET_COLUMNS: u32 = 51;

/// The cell (1-based column and row) a CSS `background-position` of `x_percent` / `y_percent`
/// selects in a sheet of `columns` x `rows` cells. With `background-size: 5100%` the position
/// `p%` puts the cell `p / 100 * (n - 1)` of `n` at the origin, so `82% 0%` is column 42 and row 1
/// (zero-based 41 and 0) of 51 columns.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a sheet has a few dozen cells a side"
)]
pub fn cell_at_position(x_percent: f32, y_percent: f32, columns: u32, rows: u32) -> (u16, u16) {
    let index = |p: f32, n: u32| -> u16 {
        let steps = n.saturating_sub(1) as f32;
        let i = (p / 100.0 * steps).round().clamp(0.0, steps);
        // `i` is within `0..n`, far below `u16::MAX` for any real sheet.
        (i as u16).saturating_add(1)
    };
    (index(x_percent, columns), index(y_percent, rows))
}

/// The inverse of [`cell_at_position`]: the CSS position (in percent) of 1-based `cell`.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "a sheet has a few dozen cells a side"
)]
pub fn position_of_cell(cell: (u16, u16), columns: u32, rows: u32) -> (f32, f32) {
    let percent = |i: u16, n: u32| -> f32 {
        let steps = n.saturating_sub(1).max(1) as f32;
        f32::from(i.saturating_sub(1)) / steps * 100.0
    };
    (percent(cell.0, columns), percent(cell.1, rows))
}

/// Zalo's own emoticons in the order of the picker's "Zalo" section (8 per row), then the two
/// the picker hides: `(text code, column, row)`, 1-based cells of the 51 x 41 sheet.
pub const ZALO_SET: &[(&str, u16, u16)] = &[
    (":)", 42, 8),
    (":~", 43, 16),
    (":b", 42, 13),
    (":')", 42, 3),
    ("8-)", 42, 19),
    (":-((", 43, 2),
    (":$", 42, 9),
    (":3", 42, 16),
    (":z", 43, 21),
    (":((", 42, 39),
    ("&-(", 43, 15),
    (":-h", 43, 3),
    (":p", 42, 17),
    (":d", 42, 1),
    (":o", 43, 9),
    (":(", 42, 35),
    (";-)", 42, 21),
    ("--b", 43, 13),
    (":))", 42, 5),
    (":-*", 42, 14),
    (";p", 42, 10),
    (";-d", 42, 12),
    ("/-showlove", 42, 11),
    (";d", 42, 25),
    (";o", 42, 36),
    (";g", 42, 18),
    ("|-)", 43, 19),
    (":!", 43, 1),
    (":l", 42, 29),
    (":>", 42, 4),
    (":;", 42, 20),
    (";f", 42, 24),
    (":v", 42, 23),
    (":wipe", 43, 14),
    (":-dig", 42, 33),
    (":handclap", 42, 32),
    ("b-)", 42, 2),
    (":-r", 42, 30),
    (":-<", 42, 27),
    (":-o", 43, 20),
    (";-s", 43, 4),
    (";?", 43, 8),
    (";-x", 42, 31),
    (":-f", 43, 17),
    ("8*)", 43, 11),
    (";!", 42, 41),
    (";-!", 43, 22),
    (";xx", 43, 6),
    (":-bye", 42, 6),
    (">-|", 42, 34),
    ("p-(", 42, 37),
    (":--|", 42, 38),
    (":q", 43, 5),
    ("x-)", 42, 22),
    (":*", 42, 15),
    (";-a", 43, 10),
    ("8*", 42, 40),
    (":|", 42, 28),
    (":x", 43, 12),
    (":t", 43, 18),
    (";-/", 43, 7),
    (":-l", 42, 26),
    ("$-)", 42, 7),
    ("/-beer", 43, 23),
    ("/-coffee", 43, 24),
    ("/-rose", 43, 25),
    ("/-fade", 43, 26),
    ("/-bd", 43, 27),
    ("/-bome", 43, 28),
    ("/-cake", 43, 29),
    ("/-heart", 43, 30),
    ("/-break", 43, 31),
    ("/-shit", 43, 32),
    ("/-li", 43, 33),
    ("/-flag", 44, 4),
    ("/-strong", 43, 34),
    ("/-weak", 43, 35),
    ("/-ok", 43, 36),
    ("/-v", 43, 37),
    ("/-thanks", 43, 38),
    ("/-punch", 43, 39),
    ("/-share", 43, 40),
    ("_()_", 43, 41),
    ("/-no", 44, 1),
    ("/-bad", 44, 2),
    ("/-loveu", 44, 3),
    (":-|", 44, 5),
    (":+", 44, 6),
];

/// How many of [`ZALO_SET`] the picker shows (the rest are hidden codes).
pub const ZALO_SET_SHOWN: usize = 86;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_position_selects_the_cell() {
        // `:d` in Zalo's picker: `background-position: 82% 0%` of a 51 x 41 sheet.
        assert_eq!(cell_at_position(82.0, 0.0, 51, 41), (42, 1));
        // `:)` is `82.00% 17.50%`: column 42, row 8.
        assert_eq!(cell_at_position(82.0, 17.5, 51, 41), (42, 8));
        assert_eq!(cell_at_position(0.0, 0.0, 51, 41), (1, 1));
        assert_eq!(cell_at_position(100.0, 100.0, 51, 41), (51, 41));
        // Out-of-range percentages stay on the sheet.
        assert_eq!(cell_at_position(250.0, -5.0, 51, 41), (51, 1));
        let (x, y) = position_of_cell((42, 8), 51, 41);
        assert!(
            (x - 82.0).abs() < 1e-4 && (y - 17.5).abs() < 1e-4,
            "{x} {y}"
        );
    }

    #[test]
    fn zalo_set_is_consistent() {
        assert_eq!(ZALO_SET.len(), ZALO_SET_SHOWN + 2);
        assert_eq!(ZALO_SET[0], (":)", 42, 8));
        let d = ZALO_SET.iter().find(|(k, ..)| *k == ":d").unwrap();
        assert_eq!((d.1, d.2), (42, 1));
        let mut seen = std::collections::HashSet::new();
        for (key, col, row) in ZALO_SET {
            assert!(seen.insert(*key), "{key} twice");
            assert!((42..=44).contains(col) && (1..=41).contains(row), "{key}");
        }
        // Each cell is used once (the hidden codes aside, which alias shown cells or empty ones).
        let shown: std::collections::HashSet<_> = ZALO_SET[..ZALO_SET_SHOWN]
            .iter()
            .map(|(_, c, r)| (*c, *r))
            .collect();
        assert_eq!(shown.len(), ZALO_SET_SHOWN);
    }
}
