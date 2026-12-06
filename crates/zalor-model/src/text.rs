//! Text helpers that do not need a UI.

/// Lowercases `s` and strips Vietnamese diacritics, so "Tiếng Việt" and "tieng viet" compare
/// equal. Handles precomposed letters (NFC) and drops combining marks (NFD input).
///
/// This is a stopgap for chat-list search; `craft-i18n` collation can replace it later.
pub fn fold_vietnamese(s: &str) -> String {
    const GROUPS: &[(char, &str)] = &[
        ('a', "àáảãạăằắẳẵặâầấẩẫậ"),
        ('e', "èéẻẽẹêềếểễệ"),
        ('i', "ìíỉĩị"),
        ('o', "òóỏõọôồốổỗộơờớởỡợ"),
        ('u', "ùúủũụưừứửữự"),
        ('y', "ỳýỷỹỵ"),
        ('d', "đ"),
    ];
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .map(|c| {
            GROUPS
                .iter()
                .find(|(_, variants)| variants.contains(c))
                .map_or(c, |(base, _)| *base)
        })
        .collect()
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
    }

    #[test]
    fn search_ignores_marks() {
        assert!(matches_search("Nguyễn Thị Ánh", "thi anh"));
        assert!(matches_search("Nhóm Gia Đình", "gia dinh"));
        assert!(!matches_search("Lan", "lam"));
    }
}
