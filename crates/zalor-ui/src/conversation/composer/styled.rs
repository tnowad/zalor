//! Formatted text as egui layout jobs: received messages ([`message_job`], called by the
//! message log) and the composer's input ([`editor_job`]).
//!
//! Rendering follows the official client (docs/re/rich-text.md §2):
//! - bold is the semibold face (PC uses weight 500);
//! - italic is egui's skewed `italics`;
//! - underline and strike are strokes;
//! - colours are drawn as sent;
//! - sizes are clamped to 12..=20 px;
//! - list lines get a `•` or `n.` marker, and indent adds [`INDENT_STEP`] per level;
//! - mentions are drawn in the mention colour, links in the accent colour, underlined.
//!
//! Classic emoticons (`:)`, `/-heart`) are drawn as emoji in messages ([`super::shortcuts`]).

use std::ops::Range;

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, Stroke};
use zalor_model::compose::utf16_to_byte;
use zalor_model::{MessageBody, RichText, StyleKind};

use super::draft::{CharStyle, LineStyle, ListKind, MAX_INDENT, MentionSpan, SIZE_DEFAULT};
use crate::theme::{self, Palette};

/// Points of indent per level.
pub const INDENT_STEP: f32 = 16.0;
/// Width kept for a list marker.
pub const MARKER_WIDTH: f32 = 18.0;

/// The mention colour: `#0068FF` light, `#66A6FF` dark (PC `--text-mention`).
pub fn mention_color(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(0x66, 0xa6, 0xff)
    } else {
        Color32::from_rgb(0x00, 0x68, 0xff)
    }
}

fn rgb(c: u32) -> Color32 {
    let [_, r, g, b] = c.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// The text format for a character style at `base` px.
pub fn format_for(style: &CharStyle, base: f32, color: Color32) -> TextFormat {
    let size = style.size.filter(|s| *s != SIZE_DEFAULT).map_or(base, |s| {
        f32::from(s.clamp(12, 20)) * base / f32::from(SIZE_DEFAULT)
    });
    let font_id = if style.bold {
        theme::semibold(size)
    } else {
        theme::regular(size)
    };
    let color = style.color.map_or(color, rgb);
    TextFormat {
        font_id,
        color,
        italics: style.italic,
        underline: if style.underline {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        strikethrough: if style.strike {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        ..Default::default()
    }
}

/// Per-character styles, per-line styles and mention ranges (in characters) of a received text.
pub fn decode(rich: &RichText) -> (Vec<CharStyle>, Vec<LineStyle>, Vec<Range<usize>>) {
    let text = &rich.text;
    let n = text.chars().count();
    // Character index of each byte offset that starts a char (and the end).
    let char_of = |unit: u32| -> usize {
        let byte = utf16_to_byte(text, unit);
        text[..byte].chars().count()
    };
    let mut chars = vec![CharStyle::default(); n];
    let line_count = text.split('\n').count();
    let mut lines = vec![LineStyle::default(); line_count];
    let line_of = |ch: usize| text.chars().take(ch).filter(|c| *c == '\n').count();
    for s in &rich.styles {
        let start = char_of(s.start);
        let end = char_of(s.start.saturating_add(s.len)).min(n);
        if start >= end {
            continue;
        }
        if s.kind.is_line_style() {
            for line in line_of(start)..=line_of(end - 1) {
                if let Some(l) = lines.get_mut(line) {
                    match s.kind {
                        StyleKind::BulletList => l.list = Some(ListKind::Bullet),
                        StyleKind::NumberedList => l.list = Some(ListKind::Numbered),
                        StyleKind::Indent(v) => {
                            // `ind_<level*10>`; small values are taken as levels.
                            let level = if v >= 10 { v.div_ceil(10) } else { v };
                            l.indent = u8::try_from(level).unwrap_or(MAX_INDENT).min(MAX_INDENT);
                        }
                        _ => {}
                    }
                }
            }
        } else {
            for c in &mut chars[start..end] {
                c.apply(s.kind);
            }
        }
    }
    let mentions = rich
        .mentions
        .iter()
        .map(|m| char_of(m.pos)..char_of(m.pos.saturating_add(m.len)).min(n))
        .filter(|r| !r.is_empty())
        .collect();
    (chars, lines, mentions)
}

/// The layout job of a text body: styles, mentions, links and emoticons. Returns the job and the
/// links' character ranges in the laid-out text with their URLs. `None` for non-text bodies.
/// A laid-out body and its links' character ranges with their URLs.
pub type BodyJob = (LayoutJob, Vec<(Range<usize>, String)>);

#[allow(
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines
)] // indices over one text, one pass
pub fn message_job(body: &MessageBody, p: &Palette, dark: bool, max_width: f32) -> Option<BodyJob> {
    let rich = match body {
        MessageBody::Text(t) => RichText::plain(t.clone()),
        MessageBody::RichText(r) => r.clone().sanitized(),
        _ => return None,
    };
    let (styles, lines, mentions) = decode(&rich);
    let text = rich.text.as_str();
    let links: Vec<Range<usize>> = crate::message_log::find_links(text);
    let emoticons = super::shortcuts::find(text);
    let char_starts: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
    let char_at = |byte: usize| char_starts.partition_point(|b| *b < byte);
    let link_chars: Vec<Range<usize>> = links
        .iter()
        .map(|r| char_at(r.start)..char_at(r.end))
        .collect();

    let mut job = LayoutJob::default();
    let mut out_links: Vec<(Range<usize>, String)> = Vec::new();
    let mut out_chars = 0usize;
    let mut line = 0usize;
    let mut number = 0usize;
    let mut at_line_start = true;
    let mention = mention_color(dark);
    let mut i = 0usize;
    let n = char_starts.len();
    while i < n {
        if at_line_start {
            let l = lines.get(line).copied().unwrap_or_default();
            let indent = f32::from(l.indent) * INDENT_STEP;
            number = match l.list {
                Some(ListKind::Numbered) => number + 1,
                _ => 0,
            };
            let marker = match l.list {
                Some(ListKind::Bullet) => Some("•  ".to_owned()),
                Some(ListKind::Numbered) => Some(format!("{number}. ")),
                None => None,
            };
            let base = format_for(&CharStyle::default(), 15.0, p.text);
            if let Some(m) = marker {
                out_chars += m.chars().count();
                job.append(&m, indent, base);
            } else if indent > 0.0 {
                job.append("", indent, base);
            }
            at_line_start = false;
        }
        let byte = char_starts[i];
        // An emoticon outside mentions and links becomes its emoji.
        if let Some((range, emoji)) = emoticons.iter().find(|(r, _)| r.start == byte) {
            let end = char_at(range.end);
            let inside = |rs: &[Range<usize>]| rs.iter().any(|r| r.start < end && i < r.end);
            if !inside(&mentions) && !inside(&link_chars) {
                let mut f = format_for(&styles[i], 15.0, p.text);
                f.font_id.family = egui::FontFamily::Proportional;
                let key = &text[range.clone()];
                // `find` only returns keys of the table.
                let index = super::shortcuts::EMOTICONS
                    .iter()
                    .position(|(k, _)| *k == key)
                    .unwrap_or_default();
                crate::emoji_art::append_emoticon(&mut job, index, emoji, &f);
                out_chars += crate::emoji_art::emoticon_chars(emoji);
                i = end;
                continue;
            }
        }
        // A run of characters with one format.
        let in_mention = mentions.iter().any(|r| r.contains(&i));
        let link = link_chars.iter().position(|r| r.contains(&i));
        let mut j = i + 1;
        while j < n
            && styles[j] == styles[i]
            && mentions.iter().any(|r| r.contains(&j)) == in_mention
            && link_chars.iter().position(|r| r.contains(&j)) == link
            && !text[char_starts[j - 1]..].starts_with('\n')
            && !emoticons.iter().any(|(r, _)| r.start == char_starts[j])
        {
            j += 1;
        }
        let end_byte = char_starts.get(j).copied().unwrap_or(text.len());
        let piece = &text[byte..end_byte];
        let mut f = format_for(&styles[i], 15.0, p.text);
        if in_mention {
            f.color = mention;
        }
        if let Some(k) = link {
            f.color = p.primary;
            f.underline = Stroke::new(1.0, p.primary);
            let len = j - i;
            let url = crate::message_log::link_url(&text[links[k].clone()]);
            match out_links.last_mut() {
                Some((r, u)) if *u == url && r.end == out_chars => r.end += len,
                _ => out_links.push((out_chars..out_chars + len, url)),
            }
        }
        if link.is_some() {
            job.append(piece, 0.0, f);
        } else {
            crate::emoji_art::append(&mut job, piece, 0.0, &f);
        }
        out_chars += j - i;
        if piece.ends_with('\n') {
            line += 1;
            at_line_start = true;
        }
        i = j;
    }
    job.wrap.max_width = max_width;
    Some((job, out_links))
}

/// The composer input's layout: `text` with the draft's styles, mentions in the mention colour,
/// list lines indented to leave room for their marker (drawn by [`paint_markers`]). Characters
/// map one to one, so the text edit's cursor stays right.
#[allow(clippy::too_many_arguments)]
pub fn editor_job(
    text: &str,
    styles: &[CharStyle],
    lines: &[LineStyle],
    mentions: &[MentionSpan],
    base: f32,
    color: Color32,
    dark: bool,
    wrap: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mention = mention_color(dark);
    let mut line = 0usize;
    let mut at_line_start = true;
    let mut pieces = text.char_indices().peekable();
    let mut i = 0usize;
    while let Some((byte, c)) = pieces.next() {
        let style = styles.get(i).copied().unwrap_or_default();
        let in_mention = mentions.iter().any(|m| m.range.contains(&i));
        let mut end = byte + c.len_utf8();
        let mut j = i + 1;
        if c != '\n' {
            while let Some(&(b, c2)) = pieces.peek() {
                if c2 == '\n'
                    || styles.get(j).copied().unwrap_or_default() != style
                    || mentions.iter().any(|m| m.range.contains(&j)) != in_mention
                {
                    break;
                }
                end = b + c2.len_utf8();
                pieces.next();
                j += 1;
            }
        }
        let lead = if at_line_start {
            let l = lines.get(line).copied().unwrap_or_default();
            f32::from(l.indent) * INDENT_STEP + if l.list.is_some() { MARKER_WIDTH } else { 0.0 }
        } else {
            0.0
        };
        at_line_start = false;
        let mut f = format_for(&style, base, color);
        if in_mention {
            f.color = mention;
        }
        crate::emoji_art::append(&mut job, &text[byte..end], lead, &f);
        if c == '\n' {
            line += 1;
            at_line_start = true;
        }
        i = j;
    }
    // An empty last line (or an empty text) still gets its indent.
    if at_line_start {
        let l = lines.get(line).copied().unwrap_or_default();
        let lead =
            f32::from(l.indent) * INDENT_STEP + if l.list.is_some() { MARKER_WIDTH } else { 0.0 };
        if lead > 0.0 {
            job.append("", lead, format_for(&CharStyle::default(), base, color));
        }
    }
    job.wrap.max_width = wrap;
    job
}

/// Paints the list markers of the composer input, left of each list line's first row.
pub fn paint_markers(
    painter: &egui::Painter,
    galley: &egui::Galley,
    origin: egui::Pos2,
    lines: &[LineStyle],
    base: f32,
    color: Color32,
) {
    if lines.iter().all(|l| l.list.is_none()) {
        return;
    }
    let mut line = 0usize;
    let mut starts_line = true;
    let mut number = 0usize;
    for row in &galley.rows {
        if starts_line {
            let l = lines.get(line).copied().unwrap_or_default();
            number = if l.list == Some(ListKind::Numbered) {
                number + 1
            } else {
                0
            };
            let marker = match l.list {
                Some(ListKind::Bullet) => Some("•".to_owned()),
                Some(ListKind::Numbered) => Some(format!("{number}.")),
                None => None,
            };
            if let Some(m) = marker {
                let x = origin.x + f32::from(l.indent) * INDENT_STEP;
                let y = origin.y + row.pos.y + row.size.y / 2.0;
                painter.text(
                    egui::pos2(x, y),
                    egui::Align2::LEFT_CENTER,
                    m,
                    theme::regular(base),
                    color,
                );
            }
        }
        starts_line = row.ends_with_newline;
        if row.ends_with_newline {
            line += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Mention, MentionKind, TextStyle};

    fn rich() -> RichText {
        // "😀 Chào @An ơi :)" with bold "Chào", a mention and a bullet list.
        RichText {
            quick_replies: Vec::new(),
            text: "😀 Chào @An ơi :)\nhai https://zalo.me".into(),
            styles: vec![
                TextStyle {
                    start: 3,
                    len: 4,
                    kind: StyleKind::Bold,
                },
                TextStyle {
                    start: 3,
                    len: 4,
                    kind: StyleKind::Color(0x00db_342e),
                },
                TextStyle {
                    start: 18,
                    len: 3,
                    kind: StyleKind::BulletList,
                },
            ],
            mentions: vec![Mention {
                uid: "1".into(),
                pos: 8,
                len: 3,
                kind: MentionKind::User,
            }],
            quote: None,
            urgency: None,
        }
    }

    #[test]
    fn decode_maps_utf16_to_chars() {
        let (chars, lines, mentions) = decode(&rich());
        // "😀" is one char but two units: "Chào" starts at char 2.
        assert!(!chars[1].bold);
        assert!(chars[2].bold && chars[5].bold);
        assert_eq!(chars[2].color, Some(0x00db_342e));
        assert!(!chars[6].bold);
        assert_eq!(mentions, vec![7..10]);
        assert_eq!(lines[0].list, None);
        assert_eq!(lines[1].list, Some(ListKind::Bullet));
    }

    fn emoticon_index(key: &str) -> u32 {
        super::super::shortcuts::EMOTICONS
            .iter()
            .position(|(k, _)| *k == key)
            .unwrap() as u32
    }

    #[test]
    fn message_job_renders_styles_mentions_links_and_emoticons() {
        let p = crate::theme::palette_of(false);
        let (job, links) = message_job(&MessageBody::RichText(rich()), p, false, 300.0).unwrap();
        // The emoticon `:)` is a zero-width marker (its own sprite cell) and its fallback emoji.
        assert_eq!(
            job.text,
            "😀 Chào @An ơi \u{f0000}😊\n•  hai https://zalo.me".replace(
                '\u{f0000}',
                &char::from_u32(0xF_0000 + emoticon_index(":)"))
                    .unwrap()
                    .to_string(),
            )
        );
        let bold = job
            .sections
            .iter()
            .find(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0] == "Chào")
            .unwrap();
        assert_eq!(bold.format.color, Color32::from_rgb(0xdb, 0x34, 0x2e));
        let at = job
            .sections
            .iter()
            .find(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0] == "@An")
            .unwrap();
        assert_eq!(at.format.color, mention_color(false));
        assert_eq!(links.len(), 1);
        let chars: Vec<char> = job.text.chars().collect();
        let linked: String = chars[links[0].0.clone()].iter().collect();
        assert_eq!(linked, "https://zalo.me");
        assert_eq!(links[0].1, "https://zalo.me");
    }

    #[test]
    fn plain_text_still_gets_links_and_emoticons() {
        let p = crate::theme::palette_of(false);
        let (job, links) = message_job(
            &MessageBody::Text("xem https://zalo.me /-heart".into()),
            p,
            false,
            300.0,
        )
        .unwrap();
        let marker = char::from_u32(0xF_0000 + emoticon_index("/-heart")).unwrap();
        assert_eq!(job.text, format!("xem https://zalo.me {marker}❤"));
        assert_eq!(links, vec![(4..19, "https://zalo.me".to_owned())]);
        assert!(
            message_job(
                &MessageBody::Call(zalor_model::CallRecord {
                    outgoing: true,
                    video: false,
                    outcome: zalor_model::CallOutcome::Missed,
                    duration_s: 0
                }),
                p,
                false,
                1.0
            )
            .is_none()
        );
    }

    #[test]
    fn editor_job_keeps_characters_one_to_one() {
        let text = "a😀\nb";
        let styles = [
            CharStyle {
                bold: true,
                ..CharStyle::default()
            },
            CharStyle::default(),
            CharStyle::default(),
            CharStyle::default(),
        ];
        let lines = [
            LineStyle::default(),
            LineStyle {
                list: Some(ListKind::Bullet),
                indent: 1,
            },
        ];
        let job = editor_job(
            text,
            &styles,
            &lines,
            &[],
            15.0,
            Color32::BLACK,
            false,
            200.0,
        );
        assert_eq!(job.text, text);
        let last = job.sections.last().unwrap();
        assert!((last.leading_space - (INDENT_STEP + MARKER_WIDTH)).abs() < 0.01);
    }
}
