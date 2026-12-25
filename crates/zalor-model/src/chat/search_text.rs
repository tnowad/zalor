//! How Vietnamese is typed, for the search: letters with their marks in both Unicode forms
//! (composed and decomposed), words typed with Telex or VNI keys while the input method was off,
//! and English word endings.

use crate::text::fold_char;

const CIRCUMFLEX: u16 = 1;
const BREVE: u16 = 2;
const HORN: u16 = 4;
const GRAVE: u16 = 8;
const ACUTE: u16 = 16;
const HOOK: u16 = 32;
const TILDE: u16 = 64;
const DOT: u16 = 128;
const STROKE: u16 = 256;

/// Per letter and vowel shape, the composed letters: no tone, grave, acute, hook, tilde, dot.
const COMPOSED: [(char, u16, &str); 12] = [
    ('a', 0, "aàáảãạ"),
    ('a', BREVE, "ăằắẳẵặ"),
    ('a', CIRCUMFLEX, "âầấẩẫậ"),
    ('e', 0, "eèéẻẽẹ"),
    ('e', CIRCUMFLEX, "êềếểễệ"),
    ('i', 0, "iìíỉĩị"),
    ('o', 0, "oòóỏõọ"),
    ('o', CIRCUMFLEX, "ôồốổỗộ"),
    ('o', HORN, "ơờớởỡợ"),
    ('u', 0, "uùúủũụ"),
    ('u', HORN, "ưừứửữự"),
    ('y', 0, "yỳýỷỹỵ"),
];
const TONES: [u16; 6] = [0, GRAVE, ACUTE, HOOK, TILDE, DOT];

/// A lowercased letter and the Vietnamese marks on it.
pub type Letter = (char, u16);

fn combining(c: char) -> u16 {
    match c {
        '\u{300}' => GRAVE,
        '\u{301}' => ACUTE,
        '\u{302}' => CIRCUMFLEX,
        '\u{303}' => TILDE,
        '\u{306}' => BREVE,
        '\u{309}' => HOOK,
        '\u{31b}' => HORN,
        '\u{323}' => DOT,
        _ => 0,
    }
}

fn letter(c: char) -> Letter {
    if c.is_ascii() {
        return (c.to_ascii_lowercase(), 0);
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    if lower == 'đ' {
        return ('d', STROKE);
    }
    for (base, shape, forms) in COMPOSED {
        if let Some(i) = forms.chars().position(|f| f == lower) {
            return (base, shape | TONES[i]);
        }
    }
    (fold_char(lower).unwrap_or(lower), 0)
}

/// The letters of `s`: the same for "ệ" typed as one character or as three.
pub fn letters(s: &str) -> Vec<Letter> {
    let mut out: Vec<Letter> = Vec::with_capacity(s.len());
    for c in s.chars() {
        if ('\u{300}'..='\u{36f}').contains(&c) {
            if let Some(last) = out.last_mut() {
                last.1 |= combining(c);
            }
        } else {
            out.push(letter(c));
        }
    }
    out
}

/// Whether any letter has a mark.
pub fn has_marks(letters: &[Letter]) -> bool {
    letters.iter().any(|l| l.1 != 0)
}

/// Whether `needle` stands in `hay` letter for letter, marks and all.
pub fn contains_exact(hay: &[Letter], needle: &[Letter]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

fn vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

/// The plain letters `word` (folded ASCII) stands for, when it is what Telex or VNI keys leave
/// behind with the input method off: "vieetj" and "vie65t" are "viet". `None` when nothing
/// would change.
pub fn from_keys(word: &str) -> Option<String> {
    if word.len() < 3 || !word.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    if !word.starts_with(|c: char| c.is_ascii_alphabetic()) || !word.contains(vowel) {
        return None;
    }
    let plain = if word.bytes().any(|b| b.is_ascii_digit()) {
        // VNI: tone and shape digits behind the letters.
        word.chars().filter(|c| !c.is_ascii_digit()).collect()
    } else {
        let mut s = word.to_owned();
        for (keys, letter) in [
            ("dd", "d"),
            ("aa", "a"),
            ("ee", "e"),
            ("oo", "o"),
            ("aw", "a"),
            ("ow", "o"),
            ("uw", "u"),
        ] {
            s = s.replace(keys, letter);
        }
        let mut seen_vowel = false;
        s.chars()
            .filter(|&c| {
                seen_vowel |= vowel(c);
                !(seen_vowel && matches!(c, 's' | 'f' | 'r' | 'x' | 'j' | 'z'))
            })
            .collect::<String>()
    };
    (plain.len() >= 2 && plain != word).then_some(plain)
}

/// `word` without an English ending ("meetings" is found as "meeting", "planned" as "plann").
pub fn stem(word: &str) -> Option<String> {
    if word.len() < 5 || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    ["ing", "es", "ed", "s"]
        .into_iter()
        .find_map(|end| word.strip_suffix(end))
        .filter(|s| s.len() >= 4)
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_unicode_forms_give_the_same_letters() {
        assert_eq!(
            letters("Việt Đỗ"),
            letters("Vie\u{323}\u{302}t Đo\u{302}\u{303}")
        );
        assert_ne!(letters("việt"), letters("viết"));
        assert_ne!(letters("đa"), letters("da"));
        assert!(!has_marks(&letters("tieng Viet")));
    }

    #[test]
    fn telex_and_vni_keys_left_behind() {
        for (typed, plain) in [
            ("tieesng", "tieng"),
            ("vieetj", "viet"),
            ("nguowif", "nguoi"),
            ("ddoongf", "dong"),
            ("vie65t", "viet"),
            ("d9ong2", "dong"),
        ] {
            assert_eq!(from_keys(typed).as_deref(), Some(plain), "{typed}");
        }
        for untouched in ["an", "xin", "2026", "str", "sang"] {
            assert_eq!(from_keys(untouched), None, "{untouched}");
        }
    }

    #[test]
    fn english_endings() {
        assert_eq!(stem("meetings").as_deref(), Some("meeting"));
        assert_eq!(stem("opened").as_deref(), Some("open"));
        assert_eq!(stem("bus"), None);
    }
}
