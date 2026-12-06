//! Searching inside a chat: accent-insensitive, case-insensitive matching over the loaded
//! messages (`docs/re/message-actions.md` §5: Zalo has no server-side message search call).

use std::ops::Range;

use crate::domain::{AttachmentKind, MessageBody};

/// The base letter of `c` with its marks removed, lower-cased, or `None` for a combining mark
/// (which belongs to the letter before it). Covers Vietnamese and the Latin letters of Latin-1
/// and Latin Extended-A; any other character only changes case.
pub fn fold_char(c: char) -> Option<char> {
    if ('\u{300}'..='\u{36f}').contains(&c) {
        return None;
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    const TABLE: &[(&str, char)] = &[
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
    for (letters, base) in TABLE {
        if letters.contains(lower) {
            return Some(*base);
        }
    }
    Some(lower)
}

/// `text` folded for comparison: lower-case, no marks, `đ` as `d`.
pub fn fold(text: &str) -> String {
    text.chars().filter_map(fold_char).collect()
}

/// Where `query` occurs in `text`, as byte ranges of `text`, ignoring case and accents. An
/// empty (or all-blank) query matches nothing. A match covers whole letters with their marks.
pub fn find_matches(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = query.trim().chars().filter_map(fold_char).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    // One entry per folded character: the original byte range it came from.
    let mut hay: Vec<(char, Range<usize>)> = Vec::new();
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        match fold_char(c) {
            Some(f) => hay.push((f, at..end)),
            None => {
                if let Some(last) = hay.last_mut() {
                    last.1.end = end;
                }
            }
        }
    }
    let mut found = Vec::new();
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()]
            .iter()
            .map(|(c, _)| *c)
            .eq(needle.iter().copied())
        {
            found.push(hay[i].1.start..hay[i + needle.len() - 1].1.end);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    found
}

/// The text of `body` the search looks in, or `None` for bodies with no text (system lines,
/// recalls, stickers).
pub fn search_text(body: &MessageBody) -> Option<String> {
    Some(match body {
        MessageBody::Text(t) | MessageBody::Todo(t) => t.clone(),
        MessageBody::RichText(r) => r.text.clone(),
        MessageBody::Attachment(a) => match a.kind {
            AttachmentKind::Voice => return None,
            _ if a.name.trim().is_empty() => return None,
            _ => a.name.clone(),
        },
        MessageBody::Link(l) => format!("{} {} {}", l.title, l.description, l.url),
        MessageBody::Contact(c) => format!("{} {}", c.name, c.detail),
        MessageBody::Location(l) => l.label.clone(),
        MessageBody::Poll(p) => p.question.clone(),
        MessageBody::Template(t) => t.preview_text(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_vietnamese() {
        assert_eq!(fold("Nguyễn Đình Tuấn"), "nguyen dinh tuan");
        assert_eq!(fold("ĐÀ NẴNG"), "da nang");
        assert_eq!(fold("Crème brûlée"), "creme brulee");
        // An NFD "e" + combining circumflex + combining acute.
        assert_eq!(fold("e\u{302}\u{301}"), "e");
    }

    #[test]
    fn matches_ignore_case_and_accents_and_report_byte_ranges() {
        let text = "Hôm nay đi ĐÀ nẵng";
        let hits = find_matches(text, "da nang");
        assert_eq!(hits.len(), 1);
        assert_eq!(&text[hits[0].clone()], "ĐÀ nẵng");
        let hits = find_matches("tuấn, Tuan, TUẤN", "tuan");
        assert_eq!(hits.len(), 3);
        assert!(find_matches("abc", "   ").is_empty());
        assert!(find_matches("abc", "").is_empty());
        assert!(find_matches("abc", "abcd").is_empty());
    }

    #[test]
    fn combining_marks_stay_inside_the_match() {
        let text = "xe\u{301}y";
        let hits = find_matches(text, "e");
        assert_eq!(hits.len(), 1);
        assert_eq!(&text[hits[0].clone()], "e\u{301}");
    }
}
