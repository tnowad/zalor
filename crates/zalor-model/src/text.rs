//! Text helpers that do not need a UI.

/// Letters that fold to the same base letter, by base.
const FOLD_TABLE: &[(&str, char)] = &[
    ("àáạảãâầấậẩẫăằắặẳẵäåāąǎ", 'a'),
    ("èéẹẻẽêềếệểễëēėęě", 'e'),
    ("ìíịỉĩîïīįǐ", 'i'),
    ("òóọỏõôồốộổỗơờớợởỡöøōőǒ", 'o'),
    ("ùúụủũưừứựửữûüūůűųǔ", 'u'),
    ("ỳýỵỷỹÿŷ", 'y'),
    ("đď", 'd'),
    ("çćčĉċ", 'c'),
    ("ñńňņ", 'n'),
    ("śšşŝ", 's'),
    ("źžż", 'z'),
    ("ğĝġ", 'g'),
    ("ťţ", 't'),
    ("łĺľļ", 'l'),
    ("řŕŗ", 'r'),
];

/// `s` in the composed form (NFC), in which "ệ" is one character however it was written: what
/// exact comparisons are made in, as macOS file names and old systems write it in pieces.
pub fn nfc(s: &str) -> std::borrow::Cow<'_, str> {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(s)
}

/// What names are put in order by: without marks first, and the same in both Unicode forms.
pub fn sort_key(name: &str) -> (String, String) {
    (fold_vietnamese(name), nfc(name).to_lowercase())
}

/// The base letter of `c` with its marks removed, lower-cased, or `None` for a combining mark
/// (which belongs to the letter before it). Covers Vietnamese and the Latin letters of Latin-1
/// and Latin Extended-A; any other character only changes case.
pub fn fold_char(c: char) -> Option<char> {
    // Most of what is folded; none of it is in the table.
    if c.is_ascii() {
        return Some(c.to_ascii_lowercase());
    }
    if ('\u{300}'..='\u{36f}').contains(&c) {
        return None;
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    FOLD_TABLE
        .iter()
        .find(|(letters, _)| letters.contains(lower))
        .map_or(Some(lower), |(_, base)| Some(*base))
}

/// Lowercases `s` and strips diacritics, so "Tiếng Việt" and "tieng viet" compare equal.
/// Handles precomposed letters (NFC) and drops combining marks (NFD input). The one fold of
/// every search: the chat list's, the global search's and the in-chat search's
/// ([`crate::search`]).
pub fn fold_vietnamese(s: &str) -> String {
    // Folding never makes a letter longer, so one allocation holds it; a search folds every
    // loaded message.
    let mut folded = String::with_capacity(s.len());
    folded.extend(s.chars().filter_map(fold_char));
    folded
}

/// Whether `haystack` contains `needle`, ignoring case and Vietnamese diacritics.
pub fn matches_search(haystack: &str, needle: &str) -> bool {
    fold_vietnamese(haystack).contains(&fold_vietnamese(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_precomposed_and_combining() {
        assert_eq!(fold_vietnamese("Tiếng Việt ổ ạ ữ Đ"), "tieng viet o a u d");
        // NFD: e + combining circumflex + combining acute.
        assert_eq!(fold_vietnamese("Vie\u{0302}\u{0301}t"), "viet");
        assert_eq!(fold_vietnamese("ĐÀ NẴNG"), "da nang");
        assert_eq!(fold_vietnamese("Crème brûlée"), "creme brulee");
    }

    #[test]
    fn both_unicode_forms_are_one_text() {
        let (composed, pieces) = ("Nguyễn Ánh", "Nguye\u{302}\u{303}n A\u{301}nh");
        assert_ne!(composed, pieces);
        assert_eq!(nfc(pieces), composed);
        assert_eq!(sort_key(pieces), sort_key(composed));
        assert!(matches_search(pieces, "nguyễn anh"));
        assert!(matches_search(composed, "nguye\u{302}\u{303}n"));
        // "Á" sorts by its letter, not behind "z".
        assert!(sort_key("A\u{301}nh") < sort_key("Bình"));
        let marked = crate::search::Query::new("a\u{301}nh").unwrap();
        assert!(marked.score(composed) > marked.score("Nguyen Anh"));
    }

    #[test]
    fn search_ignores_marks() {
        assert!(matches_search("Nguyễn Thị Ánh", "thi anh"));
        assert!(matches_search("Nhóm Gia Đình", "gia dinh"));
        assert!(!matches_search("Lan", "lam"));
    }
}
