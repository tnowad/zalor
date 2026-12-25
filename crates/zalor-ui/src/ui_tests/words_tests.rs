//! The words of docs/glossary.md: technical words and second words for one thing stay out of
//! the language files.

use crate::i18n::{Lang, keys, t_dyn, with_lang};

/// Never in a text of that language. A word matches at a word's start, in any case.
const FORBIDDEN: [(Lang, &[&str]); 2] = [
    (
        Lang::En,
        &[
            "backend", "token", "fence", "cache", "payload", "log in", "log out", "logout",
        ],
    ),
    (
        Lang::Vi,
        &[
            "backend",
            "token",
            "cache",
            "bộ nhớ đệm",
            "hội thoại",
            "tiến trình",
            "tệp",
            "nhãn dán",
            "micrô",
            "micro",
            "máy ảnh",
            "xoá",
            "khoá",
            "huỷ",
            "mã hoá",
            "tạm ẩn",
            "tin hẹn giờ",
            "hàng ngày",
            "hàng tuần",
            "hàng tháng",
            "hàng năm",
            "ocr",
        ],
    ),
];

fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        // "cached" counts, "khoản" does not count as "khoá".
        !before.is_some_and(char::is_alphanumeric)
            && (word.is_ascii() || !after.is_some_and(char::is_alphanumeric))
    })
}

#[test]
fn no_forbidden_word_is_on_screen() {
    let mut wrong = Vec::new();
    for (lang, words) in FORBIDDEN {
        with_lang(lang, || {
            for key in keys(lang) {
                let text = t_dyn(key).to_lowercase();
                for word in words {
                    if has_word(&text, word) {
                        wrong.push(format!("{}: {key} says {word:?}", lang.code()));
                    }
                }
            }
        });
    }
    wrong.sort();
    assert!(
        wrong.is_empty(),
        "see docs/glossary.md:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_forbidden_word_is_found() {
    assert!(has_word("clear the cache", "cache"));
    assert!(has_word("gửi tệp.", "tệp"));
    assert!(!has_word("tài khoản", "khoá"));
}
