//! The one tokenizer every text surface shares: Unicode emoji clusters ([`super::clusters`]) and
//! Zalo's classic emoticons ([`crate::composer::shortcuts::find`]), in order, plus the helpers
//! built on it: appending a text with emoji to a layout job ([`append_text`], [`append_marked`]),
//! the big-emoji rule ([`only_emoji`]) and the way back from a laid-out galley to the text it
//! was made from ([`decode`], for copying and search highlights).

use std::ops::Range;

use egui::text::{LayoutJob, TextFormat};

use super::{append_cluster, append_emoticon, emoticon_chars, emoticon_index, is_marker};
use crate::composer::shortcuts::{self, EMOTICONS};

/// A piece of a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    /// Plain text.
    Text(Range<usize>),
    /// A Unicode emoji cluster (ZWJ sequence, skin tone, flag, keycap, VS16).
    Emoji(Range<usize>),
    /// A classic emoticon (`:)`, `/-heart`); `index` is its row of [`EMOTICONS`].
    Emoticon { range: Range<usize>, index: usize },
}

impl Piece {
    pub fn range(&self) -> &Range<usize> {
        match self {
            Piece::Text(r) | Piece::Emoji(r) | Piece::Emoticon { range: r, .. } => r,
        }
    }
}

/// `text` split into plain text, emoji clusters and emoticons, covering it exactly.
pub fn tokenize(text: &str) -> Vec<Piece> {
    let mut found: Vec<Piece> = super::clusters(text)
        .into_iter()
        .map(Piece::Emoji)
        .collect();
    for (range, _) in shortcuts::find(text) {
        let key = &text[range.clone()];
        let Some(index) = EMOTICONS.iter().position(|(k, _)| *k == key) else {
            continue;
        };
        found.push(Piece::Emoticon { range, index });
    }
    found.sort_by_key(|p| p.range().start);
    let mut out = Vec::with_capacity(found.len() * 2 + 1);
    let mut at = 0;
    for piece in found {
        let r = piece.range().clone();
        if r.start < at {
            continue; // overlaps the previous piece
        }
        if r.start > at {
            out.push(Piece::Text(at..r.start));
        }
        at = r.end;
        out.push(piece);
    }
    if at < text.len() {
        out.push(Piece::Text(at..text.len()));
    }
    out
}

/// Appends `text` to `job` with its Unicode emoji and emoticons in hidden sections for
/// [`super::paint`]. Unlike [`super::append`] (which keeps characters one to one with `text`),
/// an emoticon adds a marker and its fallback emoji: use [`decode`] to get the source back.
pub fn append_text(job: &mut LayoutJob, text: &str, leading: f32, format: &TextFormat) {
    append_marked(job, text, &[], leading, format, format);
}

/// [`append_text`] where the bytes of `text` inside `marks` take `hot` and the rest `format`.
/// Emoji and emoticons are found in the whole text, then cut at the marks, so a mark never
/// changes what counts as an emoticon.
pub fn append_marked(
    job: &mut LayoutJob,
    text: &str,
    marks: &[Range<usize>],
    leading: f32,
    format: &TextFormat,
    hot: &TextFormat,
) {
    let mut leading = leading;
    let mut first = true;
    let pick = |at: usize| {
        if marks.iter().any(|m| m.contains(&at)) {
            hot
        } else {
            format
        }
    };
    for piece in tokenize(text) {
        match piece {
            Piece::Text(range) => {
                // Cut at every mark edge inside.
                let mut at = range.start;
                while at < range.end {
                    let f = pick(at);
                    let mut end = range.end;
                    for m in marks {
                        if m.start > at && m.start < end {
                            end = m.start;
                        }
                        if m.end > at && m.end < end {
                            end = m.end;
                        }
                    }
                    while !text.is_char_boundary(end) {
                        end += 1;
                    }
                    job.append(&text[at..end], leading, f.clone());
                    leading = 0.0;
                    first = false;
                    at = end;
                }
            }
            Piece::Emoji(range) => {
                append_cluster(job, &text[range.clone()], leading, pick(range.start));
                leading = 0.0;
                first = false;
            }
            Piece::Emoticon { range, index } => {
                if first && leading > 0.0 {
                    job.append("", leading, format.clone());
                }
                leading = 0.0;
                first = false;
                append_emoticon(job, index, EMOTICONS[index].1, pick(range.start));
            }
        }
    }
    if first && leading > 0.0 {
        job.append("", leading, format.clone());
    }
}

/// The big-emoji rule of the official client (`MessageTextContent._countEmoji`, PC bundle offset
/// 3251613): a message whose tokens are all emoji (Unicode or emoticon), with nothing but
/// whitespace between them, is drawn large (`.emoji-sizer.larger`, 40 px). There is no upper
/// limit on how many. Returns how many emoji there are, `None` when the message is not emoji-only.
pub fn only_emoji(text: &str) -> Option<usize> {
    let mut count = 0;
    for piece in tokenize(text) {
        match piece {
            Piece::Text(r) if text[r.clone()].trim().is_empty() => {}
            Piece::Text(_) => return None,
            _ => count += 1,
        }
    }
    (count > 0).then_some(count)
}

/// A galley's text mapped back to the text it was made from.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Decoded {
    /// The source text: each emoticon marker with its fallback emoji replaced by the emoticon.
    pub text: String,
    /// For each char of `text`, the char index in the galley it stands on (all of an emoticon's
    /// chars stand on its picture).
    pub at: Vec<usize>,
}

zalo_redact::redacted_debug!(
    struct Decoded {}
);

/// Maps the characters of a galley made with [`append_text`] / [`append_emoticon`] back to the
/// source text. Text without markers decodes to itself, one to one.
pub fn decode(galley_text: &str) -> Decoded {
    let mut out = Decoded::default();
    let mut chars = galley_text.chars().enumerate();
    while let Some((i, c)) = chars.next() {
        if let Some(n) = emoticon_index(c) {
            let (key, emoji) = EMOTICONS[n];
            for k in key.chars() {
                out.text.push(k);
                out.at.push(i + 1);
            }
            // Skip the fallback emoji drawn from the emoticon's cell.
            for _ in 1..emoticon_chars(emoji) {
                chars.next();
            }
        } else if !is_marker(c) {
            out.text.push(c);
            out.at.push(i);
        }
    }
    out
}

/// The source text of the galley characters `lo..hi` (what copying a selection gives): an
/// emoticon comes back as its spelling, an emoji as its code points, never as the marker or the
/// fallback it was laid out with.
pub fn source_slice(galley_text: &str, lo: usize, hi: usize) -> String {
    let d = decode(galley_text);
    d.text
        .chars()
        .zip(&d.at)
        .filter(|(_, at)| (lo..hi).contains(at))
        .map(|(c, _)| c)
        .collect()
}
