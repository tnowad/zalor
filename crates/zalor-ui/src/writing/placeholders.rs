//! `{name}`, `{me}`, `{date}`, `{time}` and `{clipboard}` in quick messages.
//!
//! The template is read once: what is put in (a name the other person chose, the clipboard, an
//! imported text) is never looked at for further placeholders.

use chrono::{DateTime, Local, TimeZone};

/// A template filled in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Filled {
    pub text: String,
    /// The character where the clipboard is to be pasted.
    pub clipboard: Option<usize>,
}

/// Fills `template`. A placeholder whose value is unknown stays as written.
pub(crate) fn fill(template: &str, name: Option<&str>, me: Option<&str>, now_ms: i64) -> Filled {
    let now: Option<DateTime<Local>> = Local.timestamp_millis_opt(now_ms).single();
    let date = now.map(|n| n.format("%d/%m/%Y").to_string());
    let time = now.map(|n| n.format("%H:%M").to_string());
    let values = [
        ("{name}", name),
        ("{me}", me),
        ("{date}", date.as_deref()),
        ("{time}", time.as_deref()),
    ];
    let mut out = String::with_capacity(template.len());
    let mut clipboard = None;
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("{clipboard}") {
            // The first one only; the others go.
            clipboard = clipboard.or_else(|| Some(out.chars().count()));
            rest = after;
            continue;
        }
        let known = values
            .iter()
            .find_map(|(key, value)| Some((rest.strip_prefix(key)?, (*value)?)));
        if let Some((after, value)) = known {
            out.push_str(value);
            rest = after;
        } else {
            out.push('{');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    Filled {
        text: out,
        clipboard,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filled_in_one_pass() {
        let filled = fill("Chào {name}, {me}.", Some("{clipboard}"), Some("{name}"), 0);
        assert_eq!(filled.text, "Chào {clipboard}, {name}.");
        assert_eq!(
            filled.clipboard, None,
            "a name cannot ask for the clipboard"
        );
        let filled = fill("{name}: {clipboard}.{clipboard}", Some("{date}"), None, 0);
        assert_eq!(filled.text, "{date}: .");
        assert_eq!(filled.clipboard, Some(8));
        assert_eq!(fill("{me} {x {", None, None, 0).text, "{me} {x {");
        let timed = fill("{date} {time}", None, None, 0).text;
        assert!(!timed.contains('{'));
    }
}
