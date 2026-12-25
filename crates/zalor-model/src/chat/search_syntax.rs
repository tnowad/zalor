//! Filters typed as words into the search box: `from:an`, `in:"Gia đình"`, `type:file`,
//! `has:link`, `before:1/12/2026`, `after:yesterday`, `on:today`, `is:unread`, `mentions:me`,
//! with Vietnamese names for each. What is not one of these is searched for as words.

use crate::text::fold_vietnamese;

/// What kind of message is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Photo,
    File,
    /// Anything with a web address.
    Link,
    Voice,
    Poll,
    Task,
    Location,
}

impl Kind {
    pub const ALL: [Self; 7] = [
        Self::Photo,
        Self::File,
        Self::Link,
        Self::Voice,
        Self::Poll,
        Self::Task,
        Self::Location,
    ];

    /// The word typed after `type:`.
    pub fn word(self) -> &'static str {
        match self {
            Self::Photo => "photo",
            Self::File => "file",
            Self::Link => "link",
            Self::Voice => "voice",
            Self::Poll => "poll",
            Self::Task => "task",
            Self::Location => "location",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "photo" | "photos" | "image" | "anh" | "hinh" => Some(Self::Photo),
            "file" | "files" | "tep" | "tailieu" | "tai-lieu" => Some(Self::File),
            "link" | "links" | "lienket" | "lien-ket" => Some(Self::Link),
            "voice" | "audio" | "ghiam" | "ghi-am" | "thoai" => Some(Self::Voice),
            "poll" | "polls" | "binhchon" | "binh-chon" => Some(Self::Poll),
            "task" | "tasks" | "todo" | "congviec" | "cong-viec" => Some(Self::Task),
            "location" | "map" | "vitri" | "vi-tri" => Some(Self::Location),
            _ => None,
        }
    }
}

/// A day typed as a word or a date; the app knows what today is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Day {
    Today,
    Yesterday,
    Date { year: i32, month: u32, day: u32 },
}

/// One filter typed.
#[derive(Clone, PartialEq, Eq)]
pub enum Op {
    /// Part of a person's name.
    From(String),
    /// Part of a chat's name.
    In(String),
    Kind(Kind),
    Before(Day),
    After(Day),
    On(Day),
    Unread,
    MentionsMe,
}

zalo_redact::redacted_debug!(
    enum Op {
        From,
        In,
        Kind,
        Before,
        After,
        On,
        Unread,
        MentionsMe,
    }
);

/// A filter and the text it was typed as (to take it out again).
#[derive(Clone, PartialEq, Eq)]
pub struct Term {
    pub op: Op,
    pub raw: String,
}

zalo_redact::redacted_debug!(struct Term { op });

/// A search box's text taken apart.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    /// What is searched for.
    pub words: String,
    pub terms: Vec<Term>,
}

zalo_redact::redacted_debug!(
    struct Parsed {}
);

/// The keys of the filters, folded.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Key {
    From,
    In,
    Type,
    Has,
    Before,
    After,
    On,
    Is,
    Mentions,
}

pub fn key(word: &str) -> Option<Key> {
    Some(match fold_vietnamese(word).as_str() {
        "from" | "tu" => Key::From,
        "in" | "trong" => Key::In,
        "type" | "loai" => Key::Type,
        "has" | "co" => Key::Has,
        "before" | "truoc" => Key::Before,
        "after" | "sau" => Key::After,
        "on" | "ngay" => Key::On,
        "is" | "la" => Key::Is,
        "mentions" | "nhac" => Key::Mentions,
        _ => return None,
    })
}

/// The pieces of `text` between spaces; a quoted part keeps its spaces.
fn pieces(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    let mut quoted = false;
    for (at, c) in text.char_indices() {
        if c == '"' {
            quoted = !quoted;
        }
        if c.is_whitespace() && !quoted {
            if let Some(from) = start.take() {
                out.push(&text[from..at]);
            }
        } else if start.is_none() {
            start = Some(at);
        }
    }
    if let Some(from) = start {
        out.push(&text[from..]);
    }
    out
}

/// `dd/mm/yyyy`, `dd/mm` is not accepted (which year?), `yyyy-mm-dd`, today, yesterday.
fn day(value: &str) -> Option<Day> {
    match value {
        "today" | "hom-nay" | "homnay" | "hom nay" => return Some(Day::Today),
        "yesterday" | "hom-qua" | "homqua" | "hom qua" => return Some(Day::Yesterday),
        _ => {}
    }
    let number = |s: &str| s.parse::<u32>().ok();
    let (year, month, day) = if let Some((d, rest)) = value.split_once('/') {
        let (m, y) = rest.split_once('/')?;
        (y, number(m)?, number(d)?)
    } else {
        let (y, rest) = value.split_once('-')?;
        let (m, d) = rest.split_once('-')?;
        (y, number(m)?, number(d)?)
    };
    let year = (year.len() == 4).then(|| year.parse().ok()).flatten()?;
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some(Day::Date { year, month, day })
}

fn op(key: Key, value: &str) -> Option<Op> {
    let folded = fold_vietnamese(value);
    Some(match key {
        Key::From => Op::From(value.to_owned()),
        Key::In => Op::In(value.to_owned()),
        Key::Type => Op::Kind(Kind::parse(&folded)?),
        Key::Has => Op::Kind(Kind::parse(&folded)?),
        Key::Before => Op::Before(day(&folded)?),
        Key::After => Op::After(day(&folded)?),
        Key::On => Op::On(day(&folded)?),
        Key::Is => match folded.as_str() {
            "unread" | "chua-doc" | "chuadoc" => Op::Unread,
            _ => return None,
        },
        Key::Mentions => match folded.as_str() {
            "me" | "toi" | "minh" => Op::MentionsMe,
            _ => return None,
        },
    })
}

/// Takes `text` apart. A filter that is not finished or not understood stays a word.
pub fn parse(text: &str) -> Parsed {
    let mut parsed = Parsed::default();
    let mut words = Vec::new();
    for piece in pieces(text) {
        let term = piece.split_once(':').and_then(|(k, v)| {
            let v = v.trim_matches('"').trim();
            (!v.is_empty()).then(|| op(key(k)?, v)).flatten()
        });
        match term {
            Some(op) => parsed.terms.push(Term {
                op,
                raw: piece.to_owned(),
            }),
            None => words.push(piece),
        }
    }
    parsed.words = words.join(" ");
    parsed
}

/// `text` without the piece `raw`.
pub fn without(text: &str, raw: &str) -> String {
    let mut taken = false;
    pieces(text)
        .into_iter()
        .filter(|p| {
            taken || *p != raw || {
                taken = true;
                false
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_are_taken_out_of_the_words() {
        let p = parse("báo cáo from:\"Nguyễn An\" loại:tệp before:1/12/2026 is:unread");
        assert_eq!(p.words, "báo cáo");
        let ops: Vec<_> = p.terms.into_iter().map(|t| t.op).collect();
        assert!(ops[0] == Op::From("Nguyễn An".into()));
        assert!(ops[1] == Op::Kind(Kind::File));
        assert!(
            ops[2]
                == Op::Before(Day::Date {
                    year: 2026,
                    month: 12,
                    day: 1
                })
        );
        assert!(ops[3] == Op::Unread);
    }

    #[test]
    fn what_is_not_understood_stays_a_word() {
        let p = parse("https://a.vn/x giờ 10:30 type:xyz from: on:31/13/2026");
        assert!(p.terms.is_empty());
        assert_eq!(
            p.words,
            "https://a.vn/x giờ 10:30 type:xyz from: on:31/13/2026"
        );
    }

    #[test]
    fn a_term_is_taken_out_again() {
        assert_eq!(without("a from:\"b c\" d", "from:\"b c\""), "a d");
    }
}
