//! vCard 2.1 to 4.0, the little zalor needs: name, numbers, birthday and note. Files come from
//! outside, so everything is bounded and control characters are dropped.

use std::fmt::Write as _;

use super::Birthday;

/// Most cards read from one file.
const MAX_CARDS: usize = 5000;
/// Most characters kept of a phone number.
const MAX_PHONE: usize = 30;
/// Most characters kept of one value.
const MAX_VALUE: usize = 1000;

/// One contact of a vCard file.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub phones: Vec<String>,
    pub birthday: Option<Birthday>,
    pub note: String,
}

zalo_redact::redacted_debug!(
    struct Card {}
);

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace(['\n', '\r'], "\\n")
}

fn unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            c if c.is_control() && c != '\n' => {}
            c => out.push(c),
        }
    }
    out.trim().chars().take(MAX_VALUE).collect()
}

/// The vCard 3.0 text of `cards`.
pub fn write_vcards(cards: &[Card]) -> String {
    let mut out = String::new();
    for card in cards {
        let name = escape(&card.name);
        let _ = write!(
            out,
            "BEGIN:VCARD\r\nVERSION:3.0\r\nN:;{name};;;\r\nFN:{name}\r\n"
        );
        for phone in &card.phones {
            let _ = write!(out, "TEL;TYPE=CELL:{}\r\n", escape(phone));
        }
        if let Some(b) = card.birthday {
            let year = b
                .year
                .map_or_else(|| "--".to_owned(), |y| format!("{y:04}-"));
            let _ = write!(out, "BDAY:{year}{:02}-{:02}\r\n", b.month, b.day);
        }
        if !card.note.is_empty() {
            let _ = write!(out, "NOTE:{}\r\n", escape(&card.note));
        }
        out.push_str("END:VCARD\r\n");
    }
    out
}

/// Joins folded lines (and the soft breaks of quoted-printable values).
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    // Whether the last line's value is quoted-printable, looked up once: a line may be joined
    // from very many pieces.
    let mut soft = None;
    for raw in text.lines() {
        match lines.last_mut() {
            Some(last) if raw.starts_with([' ', '\t']) => last.push_str(&raw[1..]),
            Some(last)
                if last.ends_with('=')
                    && *soft.get_or_insert_with(|| is_quoted_printable(last)) =>
            {
                last.pop();
                last.push_str(raw);
            }
            _ => {
                lines.push(raw.to_owned());
                soft = None;
            }
        }
    }
    lines
}

/// Whether the parameters of `line` (before its value) name quoted-printable.
fn is_quoted_printable(line: &str) -> bool {
    line.split_once(':')
        .is_some_and(|(head, _)| head.to_ascii_uppercase().contains("QUOTED-PRINTABLE"))
}

/// A number as written, without what has no place in one; `None` without a digit.
fn phone(value: &str) -> Option<String> {
    let kept: String = value
        .trim_start_matches("tel:")
        .chars()
        .filter(|c| c.is_ascii_digit() || "+ ().-".contains(*c))
        .take(MAX_PHONE)
        .collect();
    kept.chars()
        .any(|c| c.is_ascii_digit())
        .then(|| kept.trim().to_owned())
}

fn quoted_printable(value: &str) -> String {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let hex = (b == b'=')
            .then(|| tail.get(..2))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(decoded) = hex {
            bytes.push(decoded);
            rest = &tail[2..];
        } else {
            bytes.push(b);
            rest = tail;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn birthday(value: &str) -> Option<Birthday> {
    let value = value.split('T').next()?;
    let (year, rest) = if let Some(rest) = value.strip_prefix("--") {
        (None, rest.replace('-', ""))
    } else {
        let digits = value.replace('-', "");
        let year = digits.get(..4)?.parse::<u16>().ok()?;
        (Some(year), digits.get(4..)?.to_owned())
    };
    let month = rest.get(..2)?.parse().ok()?;
    let day = rest.get(2..4)?.parse().ok()?;
    Birthday::valid(day, month, year)
}

/// The cards of a vCard file; other text is ignored.
pub fn parse_vcards(text: &str) -> Vec<Card> {
    let mut cards = Vec::new();
    let mut card: Option<Card> = None;
    for line in unfold(text.trim_start_matches('\u{feff}')) {
        let Some((head, value)) = line.split_once(':') else {
            continue;
        };
        let mut params = head.split(';');
        let name = params.next().unwrap_or_default();
        let name = name.rsplit('.').next().unwrap_or(name).to_ascii_uppercase();
        let quoted = params.any(|p| p.to_ascii_uppercase().ends_with("QUOTED-PRINTABLE"));
        let value = if quoted {
            unescape(&quoted_printable(value))
        } else {
            unescape(value)
        };
        match (name.as_str(), card.as_mut()) {
            ("BEGIN", _) => card = Some(Card::default()),
            ("END", _) => {
                cards.extend(card.take());
                if cards.len() >= MAX_CARDS {
                    break;
                }
            }
            ("FN", Some(c)) => c.name = value.replace('\n', " "),
            ("TEL", Some(c)) if c.phones.len() < 20 => c.phones.extend(phone(&value)),
            ("BDAY", Some(c)) => c.birthday = birthday(&value),
            ("NOTE", Some(c)) => c.note = value,
            _ => {}
        }
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hostile_file_stays_small() {
        let long = "9".repeat(10_000);
        let folded = "\r\n QUJD".repeat(10_000);
        let text = format!(
            "BEGIN:VCARD\r\nFN:{long}\r\nPHOTO;ENCODING=b:QUJD{folded}\r\n\
             TEL:{long}\r\nTEL:call\\nme\r\nBDAY:99999999\r\nNOTE;encoding=quoted-printable:a=\r\n\
             b\u{1}\r\nEND:VCARD\r\nBEGIN:VCARD\r\nFN:never closed\r\n"
        );
        let cards = parse_vcards(&text);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].name.len(), MAX_VALUE);
        assert_eq!(cards[0].phones, ["9".repeat(MAX_PHONE)]);
        assert_eq!(cards[0].note, "ab");
        assert_eq!(cards[0].birthday, None);
        let many = "BEGIN:VCARD\r\nEND:VCARD\r\n".repeat(MAX_CARDS + 10);
        assert_eq!(parse_vcards(&many).len(), MAX_CARDS);
    }
}
