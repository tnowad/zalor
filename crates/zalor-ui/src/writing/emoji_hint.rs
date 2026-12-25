//! Emoji offered for the word just typed, by the Vietnamese and English keywords, with and
//! without marks, the person's recent ones first. A click adds it; closing the strip keeps it
//! away until the word changes. Nothing is offered while an input method composes.

use zalor_model::text::fold_vietnamese;

use crate::emoji_vi::KEYWORDS;

const MAX_OFFERS: usize = 6;

/// The last one to three words ending at `caret` (one trailing space allowed), the longest
/// first, in lower case.
pub(crate) fn typed_phrases(text: &str, caret: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().take(caret).collect();
    // Only at the end of a word: not in the middle of one.
    if text.chars().nth(caret).is_some_and(char::is_alphanumeric) {
        return Vec::new();
    }
    let line: String = chars
        .rsplit(|c| *c == '\n')
        .next()
        .unwrap_or_default()
        .iter()
        .collect();
    let line = line.strip_suffix(' ').unwrap_or(&line);
    let words: Vec<&str> = line.split(' ').collect();
    (1..=3.min(words.len()))
        .rev()
        .map(|n| words[words.len() - n..].join(" ").to_lowercase())
        .filter(|p| p.chars().count() >= 2 && p.chars().all(|c| c.is_alphabetic() || c == ' '))
        .collect()
}

/// The emoji for the first of `phrases` that is a keyword. A phrase typed with marks matches
/// only the keyword with the same marks.
pub(crate) fn offers(phrases: &[String], recent: &[String]) -> Option<(String, Vec<&'static str>)> {
    for typed in phrases {
        let phrase = &zalor_model::text::nfc(typed).into_owned();
        let folded = fold_vietnamese(phrase);
        let plain = folded == *phrase;
        let mut found: Vec<&'static str> = KEYWORDS
            .iter()
            .filter(|(_, words)| {
                words
                    .split(", ")
                    .any(|w| w == phrase || plain && fold_vietnamese(w) == folded)
            })
            .map(|(emoji, _)| *emoji)
            .collect();
        if !found.is_empty() {
            found.sort_by_key(|e| recent.iter().position(|r| r == e).unwrap_or(usize::MAX));
            found.truncate(MAX_OFFERS);
            return Some((typed.clone(), found));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(text: &str) -> Option<Vec<&'static str>> {
        offers(&typed_phrases(text, text.chars().count()), &[]).map(|o| o.1)
    }

    #[test]
    fn with_and_without_marks() {
        assert!(offer("mình buồn ngủ").unwrap().contains(&"\u{1f62a}"));
        assert!(offer("buon ngu ").unwrap().contains(&"\u{1f62a}"));
        assert!(offer("cảm ơn").unwrap().contains(&"\u{1f64f}"));
        assert!(offer("cam on").is_some());
        assert!(offer("câm ơn").is_none(), "other marks are another word");
        assert!(offer("abc").is_none());
        assert!(typed_phrases("cuoi", 2).is_empty(), "inside a word");
    }

    #[test]
    fn recent_ones_come_first() {
        let phrases = typed_phrases("ok", 2);
        let recent = ["\u{1f44c}".to_owned()];
        assert_eq!(offers(&phrases, &recent).unwrap().1[0], "\u{1f44c}");
    }
}
