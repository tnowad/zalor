//! The plain rules "Catch up" reads messages by. No service and no model: punctuation and a
//! few closing words.

use crate::domain::MessageBody;
use crate::ids::UserId;

/// Words a Vietnamese question often ends with, also without a question mark.
const VIETNAMESE_ENDS: &[&str] = &[
    "chưa",
    "không",
    "ko",
    "hông",
    "hả",
    "hả bạn",
    "nhỉ",
    "chăng",
    "được ko",
    "được không",
    "sao vậy",
    "thế nào",
    "khi nào",
    "bao giờ",
    "ở đâu",
    "bao nhiêu",
];

/// Whether `text` reads as a question. Only the end of the last line is looked at.
pub fn is_question(text: &str) -> bool {
    let line = text.trim_end().lines().next_back().unwrap_or_default();
    // A bounded tail: a message can be as long as a book.
    let start = line.char_indices().rev().nth(80).map_or(0, |(at, _)| at);
    let tail = &line[start..];
    // Emoji, closing brackets and quotes may follow the question mark.
    let tail = tail.trim_end_matches(|c: char| {
        !c.is_alphanumeric() && !matches!(c, '?' | '？' | '.' | '!' | ',')
    });
    if tail.ends_with(['?', '？']) {
        // A link that ends in "?" asks nothing.
        let last = tail.split_whitespace().next_back().unwrap_or_default();
        return !last.contains("://");
    }
    let lower = tail.trim_end_matches(['.', '!', ',']).to_lowercase();
    VIETNAMESE_ENDS.iter().any(|end| {
        lower
            .strip_suffix(end)
            .is_some_and(|before| before.ends_with(char::is_whitespace))
    })
}

/// The words of a message that can be asked.
pub fn words(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Text(text) => Some(text),
        MessageBody::RichText(rich) => Some(&rich.text),
        _ => None,
    }
}

pub fn asks(body: &MessageBody) -> bool {
    words(body).is_some_and(is_question)
}

/// Whether `body` is a reply to a message of `me`.
pub fn replies_to(body: &MessageBody, me: &UserId) -> bool {
    matches!(body, MessageBody::RichText(r)
        if r.quote.as_ref().is_some_and(|q| q.sender.as_ref() == Some(me)))
}
