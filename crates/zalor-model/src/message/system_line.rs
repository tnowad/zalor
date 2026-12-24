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

const MARK: &str = "\n\u{1e}";
const FIELD: char = '\u{1d}';
const TOKEN: char = '\u{1f}';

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
    let clean = |s: &str| s.replace([FIELD, '\u{1e}'], "");
    let mut out = format!("{}{MARK}{key}", clean(fallback));
    for (name, value) in args {
        out.push(FIELD);
        out.push_str(name);
        out.push(FIELD);
        out.push_str(&clean(value));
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

/// A word that is put in when the line is shown.
pub fn token(name: &str) -> String {
    format!("{TOKEN}{name}{TOKEN}")
}

/// `text` with every [`token`] replaced by what `word` says for its name.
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
                args: vec![("members", you.as_str()), ("x", "")],
            })
        );
        assert_eq!(expand(&you, |k| format!("<{k}>")), "<chats.you>");
        assert_eq!(preview(&kept), kept);
        assert_eq!(decode("An joined\nthe group"), None);
        assert_eq!(preview("An joined\nthe group"), "An joined");
    }
}
