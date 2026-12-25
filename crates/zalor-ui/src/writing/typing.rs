//! Small helps while writing: pasted text is tidied, lists continue on a new line.

use std::ops::Range;

/// Text pasted from a document: no carriage returns, soft hyphens or invisible spaces, plain
/// spaces, no trailing blanks, never more than one empty line.
pub(crate) fn clean_paste(text: &str) -> String {
    let text: String = text
        .replace("\r\n", "\n")
        .replace(['\r', '\u{2028}', '\u{2029}'], "\n")
        .chars()
        .filter(|c| !matches!(c, '\u{ad}' | '\u{200b}' | '\u{feff}' | '\u{2060}'))
        .map(|c| {
            if matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut out: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches(' ');
        if !line.is_empty() || out.last().is_none_or(|l| !l.is_empty()) {
            out.push(line);
        }
    }
    out.join("\n")
}

/// Tidies the pasted text of this frame, before the text edit takes it.
pub(crate) fn clean_paste_events(input: &mut egui::InputState) {
    for event in &mut input.events {
        if let egui::Event::Paste(text) = event {
            *text = clean_paste(text);
        }
    }
}

/// The list marker a line starts with: its whole prefix and the next line's.
fn marker(line: &str) -> Option<(String, String)> {
    let indent: String = line.chars().take_while(|c| *c == ' ').collect();
    let rest = &line[indent.len()..];
    for bullet in ["- ", "* ", "+ ", "• "] {
        if rest.starts_with(bullet) {
            let m = format!("{indent}{bullet}");
            return Some((m.clone(), m));
        }
    }
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let n: u32 = digits.parse().ok().filter(|_| digits.len() <= 3)?;
    let sep = rest[digits.len()..].chars().next()?;
    (matches!(sep, '.' | ')') && rest[digits.len() + 1..].starts_with(' ')).then(|| {
        (
            format!("{indent}{n}{sep} "),
            format!("{indent}{}{sep} ", n + 1),
        )
    })
}

/// `new` is `old` with one line break typed at `caret` (characters, after the break). Returns
/// what to replace so that a list goes on: the next marker is put in, or, after an empty item,
/// the marker is taken away.
pub(crate) fn continue_list(old: &str, new: &str, caret: usize) -> Option<(Range<usize>, String)> {
    let at = caret.checked_sub(1)?;
    let mut expected: Vec<char> = old.chars().collect();
    if at > expected.len() {
        return None;
    }
    expected.insert(at, '\n');
    if !new.chars().eq(expected.iter().copied()) {
        return None;
    }
    let start = expected[..at]
        .iter()
        .rposition(|c| *c == '\n')
        .map_or(0, |i| i + 1);
    let line: String = expected[start..at].iter().collect();
    let (here, next) = marker(&line)?;
    if line == here {
        Some((start..caret, String::new()))
    } else {
        Some((caret..caret, next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_is_tidied() {
        assert_eq!(
            clean_paste("a\u{a0}b \r\n\r\n\r\n\r\nc\u{ad}d\u{200b}"),
            "a b\n\ncd"
        );
        assert_eq!(
            clean_paste("👨\u{200d}👩"),
            "👨\u{200d}👩",
            "joined emoji stay"
        );
    }

    #[test]
    fn lists_continue_and_end() {
        let go = |old: &str, new: &str, caret| continue_list(old, new, caret);
        assert_eq!(go("- a", "- a\n", 4), Some((4..4, "- ".into())));
        assert_eq!(go("9. a", "9. a\n", 5), Some((5..5, "10. ".into())));
        assert_eq!(go("- a\n- ", "- a\n- \n", 7), Some((4..7, String::new())));
        assert_eq!(go("a", "a\n", 2), None);
        assert_eq!(go("- a", "- ab\n", 5), None, "more than a line break");
        assert_eq!(go("2024 ok", "2024 ok\n", 8), None);
    }
}
