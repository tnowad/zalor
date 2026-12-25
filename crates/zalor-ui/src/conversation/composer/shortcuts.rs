//! Zalo's classic text emoticons (`:)`, `/-heart`, ...).
//!
//! The official clients keep these as text on the wire and draw them from a sprite sheet when
//! they display a message (docs/re/rich-text.md §7). When zalor has the sheet it draws them from
//! it; without the sheet it draws the closest Unicode emoji instead. The mapping is zalor's own choice; only the key spellings are
//! Zalo's. The text that is sent is never changed.

use std::ops::Range;

/// `(text, emoji)`, longest keys first where one is a prefix of another.
pub const EMOTICONS: &[(&str, &str)] = &[
    (":-((", "😭"),
    (":((", "😭"),
    (":-))", "😆"),
    (":))", "😆"),
    (":')", "😂"),
    (":-*", "😘"),
    (":-h", "😍"),
    (":-bye", "👋"),
    (":handclap", "👏"),
    ("/-heart", "❤"),
    ("/-strong", "👍"),
    ("/-weak", "👎"),
    ("/-ok", "👌"),
    ("/-rose", "🌹"),
    ("/-beer", "🍺"),
    ("/-coffee", "☕"),
    ("/-cake", "🎂"),
    ("/-thanks", "🙏"),
    ("/-break", "💔"),
    ("/-bome", "💣"),
    ("/-shit", "💩"),
    ("/-fade", "🌀"),
    ("/-li", "🌞"),
    ("/-flag", "🚩"),
    ("/-punch", "👊"),
    ("/-v", "✌"),
    ("/-share", "🙌"),
    ("/-no", "🙅"),
    ("/-gift", "🎁"),
    ("/-music", "🎵"),
    ("/-bad", "👎"),
    ("_()_", "🙏"),
    (":)", "😊"),
    (":(", "😞"),
    (":d", "😄"),
    (":D", "😄"),
    (":p", "😛"),
    (":P", "😛"),
    (";p", "😜"),
    (";)", "😉"),
    (":o", "😮"),
    (":O", "😮"),
    (":*", "😘"),
    (":3", "😺"),
    (":>", "😆"),
    (":|", "😐"),
    ("8-)", "😎"),
    ("B-)", "😎"),
    (":$", "😳"),
    (":x", "😡"),
    (":z", "😴"),
    ("--b", "😓"),
    (":~", "😢"),
    (":b", "😋"),
    (":q", "😩"),
    (";-d", "😁"),
    // The rest of Zalo's own set (its picker's "Zalo" section), with the nearest Unicode emoji.
    ("&-(", "😓"),
    (";-)", "😏"),
    ("/-showlove", "🙈"),
    (";d", "🤔"),
    (";o", "🧐"),
    (";g", "😝"),
    ("|-)", "🤢"),
    (":!", "🥵"),
    (":l", "😤"),
    (":;", "😎"),
    (";f", "😠"),
    (":v", "😮"),
    (":wipe", "😅"),
    (":-dig", "🤫"),
    ("b-)", "😁"),
    (":-r", "😖"),
    (":-<", "😒"),
    (":-o", "🥱"),
    (";-s", "😡"),
    (";?", "😲"),
    (";-x", "😠"),
    (":-f", "😵"),
    ("8*)", "😳"),
    (";!", "💣"),
    (";-!", "💀"),
    (";xx", "🔨"),
    (">-|", "😠"),
    ("p-(", "😟"),
    (":--|", "😔"),
    ("x-)", "😁"),
    (";-a", "😱"),
    ("8*", "🥺"),
    (":t", "🤮"),
    (";-/", "😵"),
    (":-l", "😠"),
    ("$-)", "🤑"),
    ("/-bd", "🔪"),
    ("/-loveu", "🤟"),
];

fn boundary_before(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace)
}

fn boundary_after(text: &str, at: usize) -> bool {
    text[at..]
        .chars()
        .next()
        .is_none_or(|c| c.is_whitespace() || matches!(c, '.' | ',' | '!' | '?'))
}

/// The bytes a key of [`EMOTICONS`] starts with: most words of a text are ruled out by theirs,
/// without comparing them with every key.
const STARTS: [bool; 256] = {
    let mut starts = [false; 256];
    let mut i = 0;
    while i < EMOTICONS.len() {
        starts[EMOTICONS[i].0.as_bytes()[0] as usize] = true;
        i += 1;
    }
    starts
};

/// Emoticons in `text` that stand alone (whitespace or the text's ends around them): their byte
/// ranges and emoji, in order, not overlapping.
pub fn find(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if STARTS[usize::from(text.as_bytes()[at])]
            && boundary_before(text, at)
            && let Some((key, emoji)) = EMOTICONS
                .iter()
                .find(|(k, _)| text[at..].starts_with(k) && boundary_after(text, at + k.len()))
        {
            out.push((at..at + key.len(), *emoji));
            at += key.len();
            continue;
        }
        at += text[at..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::FontId;
    use egui::epaint::text::{Fonts, TextOptions};

    #[test]
    fn finds_standalone_emoticons_only() {
        let text = "hi :) và /-heart nhé, http://x.y :((";
        let found: Vec<(&str, &str)> = find(text).into_iter().map(|(r, e)| (&text[r], e)).collect();
        assert_eq!(found, [(":)", "😊"), ("/-heart", "❤"), (":((", "😭")]);
        assert!(find("a:)b").is_empty());
        assert!(find("x/-heartx").is_empty());
        assert_eq!(find(":d.").len(), 1);
    }

    #[test]
    fn every_code_of_zalos_picker_is_an_emoticon() {
        use zalor_model::emoji_set::{ZALO_SET, ZALO_SET_SHOWN};
        for (code, ..) in &ZALO_SET[..ZALO_SET_SHOWN] {
            let text = format!("a {code} b");
            let found = find(&text);
            assert_eq!(found.len(), 1, "{code}");
            assert_eq!(&text[found[0].0.clone()], *code);
        }
    }

    #[test]
    fn every_emoticon_has_glyphs() {
        let mut fonts = Fonts::new(TextOptions::default(), crate::fonts::definitions());
        for (key, emoji) in EMOTICONS {
            assert!(
                fonts.has_glyphs(&FontId::proportional(15.0), emoji),
                "{key} -> {emoji}"
            );
        }
    }
}
