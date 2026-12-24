//! System lines kept as data, so that they are worded where they are shown, in the language
//! the app is in then.
//!
//! A line travels and is cached as a plain string, as every notice always was, so the stored
//! shape does not change: `<English text>\n\u{1e}<data>`. A version that does not know the form
//! reads the English text as the first line. A string without the mark is a line that was
//! stored as finished text, and is shown as it is.
//!
//! The data is a phrase key and its `{slot}` values or, under the empty key, the server's own
//! sentence in each language (`en`, `vi`). A [`token`] inside a value stands for a word that
//! depends on the language ("You", a duration). `zalor-ui` turns all of it into text.
//!
//! Whoever wrote a name or a message must not be able to write a line. The three control
//! characters of the form are removed from all outside text ([`plain`], and [`encode`] for what
//! goes into a line), and a [`token`] is written with a number drawn per process until the line
//! is encoded.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::LazyLock;

const MARK: &str = "\n\u{1e}";
const FIELD: char = '\u{1d}';
const TOKEN: char = '\u{1f}';
const RESERVED: [char; 3] = [FIELD, '\u{1e}', TOKEN];

/// What opens and closes a [`token`] that is not yet in a line.
static GUARD: LazyLock<[String; 2]> = LazyLock::new(|| {
    let n = RandomState::new().build_hasher().finish();
    [format!("\u{1}<{n:016x}"), format!("{n:016x}>\u{1}")]
});

/// `text` from outside as it may be shown: it cannot be taken for a line or a part of one.
pub fn plain(text: &str) -> String {
    text.replace(RESERVED, "")
}

/// [`plain`], in place.
pub(crate) fn make_plain(text: &mut String) {
    text.retain(|c| !RESERVED.contains(&c));
}

/// [`plain`], with the [`token`]s the app itself put in written as a line keeps them. For text
/// that is about to go into a line, once: a second pass would take the written tokens for
/// outside text.
pub fn seal(text: &str) -> String {
    let [open, close] = &*GUARD;
    let mut mark = [0; 4];
    let mark = TOKEN.encode_utf8(&mut mark);
    plain(text).replace(open, mark).replace(close, mark)
}

/// The parts of an encoded line.
#[derive(Debug, PartialEq, Eq)]
pub struct SystemLine<'a> {
    /// The line in English, for whatever cannot word it.
    pub fallback: &'a str,
    /// A phrase key, or empty for the server's own sentences.
    pub key: &'a str,
    /// `(slot, value)`; `(language, sentence)` under the empty key.
    pub args: Vec<(&'a str, &'a str)>,
}

/// The string that keeps a line.
pub fn encode(fallback: &str, key: &str, args: &[(&str, &str)]) -> String {
    let mut out = format!("{}{MARK}{key}", seal(fallback));
    for (name, value) in args {
        out.push(FIELD);
        out.push_str(name);
        out.push(FIELD);
        out.push_str(&seal(value));
    }
    out
}

/// The parts of `text`, `None` for a string that is just text.
pub fn decode(text: &str) -> Option<SystemLine<'_>> {
    let (fallback, data) = text.split_once(MARK)?;
    let mut parts = data.split(FIELD);
    let key = parts.next()?;
    let mut args = Vec::new();
    while let (Some(name), Some(value)) = (parts.next(), parts.next()) {
        args.push((name, value));
    }
    Some(SystemLine {
        fallback,
        key,
        args,
    })
}

/// The line `text` with every `(slot, value)`, and the English fallback under an empty slot,
/// replaced by what `change` says. `None` for a string that is just text.
pub fn map_args(text: &str, change: impl Fn(&str, &str) -> String) -> Option<String> {
    let line = decode(text)?;
    let mut out = format!("{}{MARK}{}", change("", line.fallback), line.key);
    for (name, value) in line.args {
        out.push(FIELD);
        out.push_str(name);
        out.push(FIELD);
        out.push_str(&change(name, value));
    }
    Some(out)
}

/// A word that is put in when the line is shown.
pub fn token(name: &str) -> String {
    let [open, close] = &*GUARD;
    format!("{open}{name}{close}")
}

/// Sealed `text` with every [`token`] replaced by what `word` says for its name.
pub fn expand(text: &str, word: impl Fn(&str) -> String) -> String {
    text.split(TOKEN)
        .enumerate()
        .map(|(i, part)| {
            if i % 2 == 1 {
                word(part)
            } else {
                part.to_owned()
            }
        })
        .collect()
}

/// The English plural ending for `n`, for a fallback.
pub(crate) fn plural_s(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// What a one-line preview keeps of `text`: all of an encoded line, else its first line.
pub fn preview(text: &str) -> String {
    if decode(text).is_some() {
        text.to_owned()
    } else {
        text.lines().next().unwrap_or_default().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_keeps_its_parts_and_reads_as_text_without_them() {
        let you = token("chats.you");
        let kept = encode(
            "You joined",
            "event.joined",
            &[("members", &you), ("x", "")],
        );
        assert_eq!(kept.lines().next(), Some("You joined"));
        assert_eq!(
            decode(&kept),
            Some(SystemLine {
                fallback: "You joined",
                key: "event.joined",
                args: vec![("members", seal(&you).as_str()), ("x", "")],
            })
        );
        assert_eq!(expand(&seal(&you), |k| format!("<{k}>")), "<chats.you>");
        assert_eq!(preview(&kept), kept);
        assert_eq!(decode("An joined\nthe group"), None);
        assert_eq!(preview("An joined\nthe group"), "An joined");
    }

    #[test]
    fn outside_text_cannot_write_a_line_or_a_word_of_one() {
        // A name with everything the form uses, and a guess at a token.
        let name = "a\n\u{1e}event.left\u{1d}members\u{1d}b\u{1f}chats.you\u{1f}\u{1}<0>\u{1}";
        assert_eq!(decode(&plain(name)), None);
        let kept = encode(name, "event.joined", &[("members", name)]);
        let line = decode(&kept).unwrap();
        assert_eq!(line.key, "event.joined");
        assert_eq!(line.args.len(), 1);
        let words = |s: &str| expand(s, |k| format!("<{k}>"));
        assert_eq!(words(line.args[0].1), plain(name));
        assert_eq!(line.fallback, plain(name));
    }
}
