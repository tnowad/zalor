//! Replying to a selected part of a message ("quote selected content",
//! `docs/re/message-actions.md` section 13). The reply carries the whole quoted text plus the
//! selected range (`qmsgPartialQuote`, `{pos, len}` in UTF-16 code units).

use crate::compose::Mention;

/// Largest selection that may be quoted, in UTF-8 bytes (`max_quote_size_bytes`).
pub const MAX_QUOTE_BYTES: usize = 3000;

/// A range of the quoted text, in UTF-16 code units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PartialQuote {
    pub pos: u32,
    pub len: u32,
}

/// Why a selection cannot be quoted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteRefusal {
    /// Longer than [`MAX_QUOTE_BYTES`] (`STR_QUOTE_TOO_LARGE_TO_SEND`).
    TooLarge,
}

fn utf16(s: &str) -> u32 {
    u32::try_from(s.encode_utf16().count()).unwrap_or(u32::MAX)
}

/// The part of `text` in `range`, cut at the end of the text. `None` when the range is empty,
/// starts past the end or splits a character.
pub fn slice(text: &str, range: PartialQuote) -> Option<&str> {
    let (mut at, mut start) = (0u32, None);
    let end = range.pos.checked_add(range.len)?;
    let mut stop = text.len();
    for (i, c) in text.char_indices() {
        if at == range.pos {
            start = Some(i);
        }
        if at >= end {
            stop = i;
            break;
        }
        at += u32::try_from(c.len_utf16()).unwrap_or(1);
    }
    let start = start?;
    (stop > start).then(|| &text[start..stop])
}

/// The range of `selected` (ignoring surrounding space) in `text`: the occurrence that starts
/// nearest to UTF-16 position `near`, widened to whole mentions. `None` when the text does not
/// contain it.
pub fn locate(text: &str, selected: &str, near: u32, mentions: &[Mention]) -> Option<PartialQuote> {
    let selected = selected.trim();
    if selected.is_empty() {
        return None;
    }
    let (byte, _) = text
        .char_indices()
        .filter(|(i, _)| text[*i..].starts_with(selected))
        .map(|(i, _)| (i, utf16(&text[..i]).abs_diff(near)))
        .min_by_key(|(_, distance)| *distance)?;
    let mut start = utf16(&text[..byte]);
    let mut end = start + utf16(selected);
    for m in mentions {
        let stop = m.pos.saturating_add(m.len);
        if m.pos < end && stop > start {
            start = start.min(m.pos);
            end = end.max(stop);
        }
    }
    Some(PartialQuote {
        pos: start,
        len: end - start,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::MentionKind;

    #[test]
    fn ranges_are_utf16() {
        let text = "😀 hello hello";
        let got = locate(text, " hello ", 9, &[]).unwrap();
        assert_eq!(got, PartialQuote { pos: 9, len: 5 });
        assert_eq!(slice(text, got), Some("hello"));
        assert_eq!(locate(text, "hello", 0, &[]).unwrap().pos, 3);
        assert_eq!(locate(text, "absent", 0, &[]), None);
        // Past the end, inside a surrogate pair, empty.
        assert_eq!(slice(text, PartialQuote { pos: 99, len: 1 }), None);
        assert_eq!(slice(text, PartialQuote { pos: 1, len: 2 }), None);
        assert_eq!(slice(text, PartialQuote { pos: 3, len: 0 }), None);
        assert_eq!(slice(text, PartialQuote { pos: 9, len: 50 }), Some("hello"));
    }

    #[test]
    fn a_selection_takes_whole_mentions() {
        let mention = Mention {
            uid: "1".into(),
            pos: 3,
            len: 4,
            kind: MentionKind::User,
        };
        let got = locate("hi @Lan there", "an th", 5, &[mention]).unwrap();
        assert_eq!(slice("hi @Lan there", got), Some("@Lan th"));
    }
}
