//! The composer's draft: text plus per-character styles, per-line list/indent styles and atomic
//! mention tokens, kept in step with the text as the user (or the IME) edits it.
//!
//! The text widget edits only the `String`. After each frame [`Draft::sync`] diffs the new text
//! against the last one (common prefix and suffix, in characters) and splices the style vectors
//! and mention ranges to match. All positions here are **character** indices; [`Draft::to_rich`]
//! converts to the UTF-16 units of the wire.

use std::ops::Range;

use zalor_model::compose::utf16_len;

use super::action::PastedImage;
use zalor_model::{Mention, MentionKind, Quote, RichText, StyleKind, TextStyle};

/// The official sizes (px): small, medium (the default, never sent), large, extra large.
pub const SIZE_SMALL: u8 = 13;
pub const SIZE_DEFAULT: u8 = 15;
pub const SIZE_LARGE: u8 = 18;
pub const SIZE_XLARGE: u8 = 20;

/// The official text colours, in picker order: red, orange, yellow, green. Black (the default,
/// `#050a19`) is "no colour".
pub const COLORS: [(u32, &str); 4] = [
    (0x00db_342e, "color.red"),
    (0x00f2_7806, "color.orange"),
    (0x00f7_b503, "color.yellow"),
    (0x0015_a85f, "color.green"),
];

/// Most indent levels (`ind_10` .. `ind_50`).
pub const MAX_INDENT: u8 = 5;

/// Character styles.
#[allow(clippy::struct_excessive_bools)] // independent toggles
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CharStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// `0xRRGGBB`; `None` is the default colour.
    pub color: Option<u32>,
    /// Pixels; `None` is the default size.
    pub size: Option<u8>,
}

impl CharStyle {
    /// The wire style kinds of this style.
    pub fn kinds(&self) -> Vec<StyleKind> {
        let mut out = Vec::new();
        if self.bold {
            out.push(StyleKind::Bold);
        }
        if self.italic {
            out.push(StyleKind::Italic);
        }
        if self.underline {
            out.push(StyleKind::Underline);
        }
        if self.strike {
            out.push(StyleKind::Strike);
        }
        if let Some(c) = self.color {
            out.push(StyleKind::Color(c));
        }
        if let Some(s) = self.size.filter(|s| *s != SIZE_DEFAULT) {
            out.push(StyleKind::Size(s));
        }
        out
    }

    /// Adds a received style kind (line kinds are ignored here).
    pub fn apply(&mut self, kind: StyleKind) {
        match kind {
            StyleKind::Bold => self.bold = true,
            StyleKind::Italic => self.italic = true,
            StyleKind::Underline => self.underline = true,
            StyleKind::Strike => self.strike = true,
            StyleKind::Color(c) => self.color = Some(c),
            StyleKind::Size(s) => self.size = Some(s),
            StyleKind::BulletList | StyleKind::NumberedList | StyleKind::Indent(_) => {}
        }
    }
}

/// A list kind of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListKind {
    Bullet,
    Numbered,
}

/// Line (block) styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LineStyle {
    pub list: Option<ListKind>,
    /// 0..=[`MAX_INDENT`].
    pub indent: u8,
}

/// An atomic `@name` token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionSpan {
    /// Characters of the text, the `@` included.
    pub range: Range<usize>,
    pub uid: String,
    pub kind: MentionKind,
}

/// A character toggle of the format bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Bold,
    Italic,
    Underline,
    Strike,
}

impl Toggle {
    fn get(self, s: &CharStyle) -> bool {
        match self {
            Self::Bold => s.bold,
            Self::Italic => s.italic,
            Self::Underline => s.underline,
            Self::Strike => s.strike,
        }
    }

    fn set(self, s: &mut CharStyle, on: bool) {
        match self {
            Self::Bold => s.bold = on,
            Self::Italic => s.italic = on,
            Self::Underline => s.underline = on,
            Self::Strike => s.strike = on,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Snapshot {
    text: String,
    styles: Vec<CharStyle>,
    lines: Vec<LineStyle>,
    mentions: Vec<MentionSpan>,
}

zalo_redact::redacted_debug!(
    struct Snapshot {}
);

/// What [`Draft::sync`] changed beyond the styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncOutcome {
    /// The text is as the widget left it.
    Kept,
    /// A deletion touched a mention, so the whole mention went too: the text changed and the
    /// cursor belongs at this character.
    Rewritten { cursor: usize },
}

/// Most undo steps kept.
const UNDO_LIMIT: usize = 100;

/// One conversation's draft.
#[derive(Clone, Default)]
pub struct Draft {
    pub text: String,
    styles: Vec<CharStyle>,
    lines: Vec<LineStyle>,
    mentions: Vec<MentionSpan>,
    /// The style for the next typed characters, set by a toggle with no selection. Cleared by
    /// [`Draft::caret_moved`].
    pending: Option<CharStyle>,
    pub quote: Option<Quote>,
    pub attachments: Vec<PastedImage>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

zalo_redact::redacted_debug!(
    struct Draft {}
);

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn byte_at(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map_or(s.len(), |(b, _)| b)
}

impl Draft {
    /// Whether there is nothing to send (blank text, no attachment).
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.attachments.is_empty()
    }

    pub fn styles(&self) -> &[CharStyle] {
        &self.styles
    }

    pub fn line_styles(&self) -> &[LineStyle] {
        &self.lines
    }

    pub fn mentions(&self) -> &[MentionSpan] {
        &self.mentions
    }

    /// The style typing would use at character `at`.
    pub fn typing_style(&self, at: usize) -> CharStyle {
        self.pending.unwrap_or_else(|| {
            at.checked_sub(1)
                .and_then(|i| self.styles.get(i))
                .copied()
                .unwrap_or_default()
        })
    }

    /// The caret moved without an edit: a pending toggle no longer applies.
    pub fn caret_moved(&mut self) {
        self.pending = None;
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            styles: self.styles.clone(),
            lines: self.lines.clone(),
            mentions: self.mentions.clone(),
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.text = s.text;
        self.styles = s.styles;
        self.lines = s.lines;
        self.mentions = s.mentions;
        self.pending = None;
    }

    fn push_undo(&mut self, s: Snapshot) {
        if self.undo.last() != Some(&s) {
            self.undo.push(s);
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
    }

    /// Records the current state as an undo step (call before a toolbar change).
    pub fn checkpoint(&mut self) {
        let s = self.snapshot();
        self.push_undo(s);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Undoes one step. Returns whether anything changed.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        let now = self.snapshot();
        self.redo.push(now);
        self.restore(prev);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let now = self.snapshot();
        self.undo.push(now);
        self.restore(next);
        true
    }

    /// Makes the style vectors match the text after a load or an outside change.
    fn normalize(&mut self) {
        let n = char_len(&self.text);
        self.styles.resize(n, CharStyle::default());
        let lines = self.text.split('\n').count();
        self.lines.resize(lines, LineStyle::default());
        self.mentions.retain(|m| m.range.end <= n);
    }

    /// Brings styles and mentions in step with `self.text` after the widget edited it.
    /// `old` is the text before the edit (what the styles describe).
    pub fn sync(&mut self, old: &str) -> SyncOutcome {
        if old == self.text {
            self.normalize();
            return SyncOutcome::Kept;
        }
        let old_chars: Vec<char> = old.chars().collect();
        let new_chars: Vec<char> = self.text.chars().collect();
        let prefix = old_chars
            .iter()
            .zip(&new_chars)
            .take_while(|(a, b)| a == b)
            .count();
        let max_suffix = old_chars.len().min(new_chars.len()) - prefix;
        let suffix = old_chars
            .iter()
            .rev()
            .zip(new_chars.iter().rev())
            .take(max_suffix)
            .take_while(|(a, b)| a == b)
            .count();
        let mut removed = prefix..old_chars.len() - suffix;
        let inserted: String = new_chars[prefix..new_chars.len() - suffix].iter().collect();

        // Undo step: the state before this edit. Typing coalesces: a plain one-character
        // insertion after another does not add a step unless it starts a word.
        let before = Snapshot {
            text: old.to_owned(),
            styles: self.styles.clone(),
            lines: self.lines.clone(),
            mentions: self.mentions.clone(),
        };
        let word_start = inserted.chars().any(char::is_whitespace) || !removed.is_empty();
        if word_start || self.undo.is_empty() {
            self.push_undo(before);
        } else {
            self.redo.clear();
        }

        // A deletion that touches a mention removes all of it; an insertion inside one turns
        // it back into plain text.
        let mut rewritten = false;
        if !removed.is_empty() {
            for m in &self.mentions {
                if m.range.start < removed.end && removed.start < m.range.end {
                    removed.start = removed.start.min(m.range.start);
                    removed.end = removed.end.max(m.range.end);
                    rewritten = true;
                }
            }
        }
        if rewritten {
            let start = byte_at(old, removed.start);
            let end = byte_at(old, removed.end);
            self.text = format!("{}{}{}", &old[..start], inserted, &old[end..]);
        }
        let inserted_len = char_len(&inserted);
        let delta = inserted_len.cast_signed() - removed.len().cast_signed();
        self.mentions.retain_mut(|m| {
            if m.range.end <= removed.start {
                // Before the edit: unchanged. (Typing right after a mention stays outside it.)
                return true;
            }
            if m.range.start >= removed.end {
                m.range.start = m.range.start.saturating_add_signed(delta);
                m.range.end = m.range.end.saturating_add_signed(delta);
                return true;
            }
            false
        });

        // Character styles.
        let style = self.typing_style(removed.start.min(self.styles.len()));
        let end = removed.end.min(self.styles.len());
        let start = removed.start.min(end);
        self.styles
            .splice(start..end, std::iter::repeat_n(style, inserted_len));

        // Line styles: lines merged by removed newlines go; new lines copy their line's style.
        let removed_text: String = old_chars[removed.clone()].iter().collect();
        let line = old_chars[..removed.start]
            .iter()
            .filter(|c| **c == '\n')
            .count();
        let removed_nl = removed_text.matches('\n').count();
        let inserted_nl = inserted.matches('\n').count();
        let base = self.lines.get(line).copied().unwrap_or_default();
        let from = (line + 1).min(self.lines.len());
        let to = (line + 1 + removed_nl).min(self.lines.len());
        self.lines
            .splice(from..to, std::iter::repeat_n(base, inserted_nl));
        self.normalize();
        if rewritten {
            SyncOutcome::Rewritten {
                cursor: removed.start + inserted_len,
            }
        } else {
            SyncOutcome::Kept
        }
    }

    /// Replaces characters `range` with a mention token `@name` and a space after it. Returns the
    /// caret position after the space.
    pub fn insert_mention(
        &mut self,
        range: Range<usize>,
        name: &str,
        uid: &str,
        kind: MentionKind,
    ) -> usize {
        let token = format!("@{name}");
        let caret = self.replace(range.clone(), &format!("{token} "));
        let len = char_len(&token);
        self.mentions.push(MentionSpan {
            range: range.start..range.start + len,
            uid: uid.to_owned(),
            kind,
        });
        self.mentions.sort_by_key(|m| m.range.start);
        caret
    }

    /// Replaces characters `range` with `text` (keeping styles in step). Returns the caret after it.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> usize {
        self.normalize();
        let old = self.text.clone();
        let n = char_len(&old);
        let range = range.start.min(n)..range.end.min(n).max(range.start.min(n));
        let start = byte_at(&old, range.start);
        let end = byte_at(&old, range.end);
        self.text = format!("{}{}{}", &old[..start], text, &old[end..]);
        self.sync(&old);
        range.start + char_len(text)
    }

    /// Toggles a character style on `sel` (characters), or for the next typed text when `sel` is
    /// empty.
    pub fn toggle(&mut self, sel: Range<usize>, what: Toggle) {
        self.normalize();
        if sel.is_empty() {
            let mut s = self.typing_style(sel.start);
            let on = !what.get(&s);
            what.set(&mut s, on);
            self.pending = Some(s);
            return;
        }
        self.checkpoint();
        let range = sel.start.min(self.styles.len())..sel.end.min(self.styles.len());
        let on = !self.styles[range.clone()].iter().all(|s| what.get(s));
        for s in &mut self.styles[range] {
            what.set(s, on);
        }
    }

    /// Whether `what` is on for `sel` (all of it), or for typing at an empty `sel`.
    pub fn is_on(&self, sel: Range<usize>, what: Toggle) -> bool {
        if sel.is_empty() {
            return what.get(&self.typing_style(sel.start));
        }
        let range = sel.start.min(self.styles.len())..sel.end.min(self.styles.len());
        !range.is_empty() && self.styles[range].iter().all(|s| what.get(s))
    }

    /// Sets (or clears, `None`) the colour of `sel`, or for typing.
    pub fn set_color(&mut self, sel: Range<usize>, color: Option<u32>) {
        self.edit_style(sel, |s| s.color = color);
    }

    /// Sets the size of `sel`, or for typing. The default size is stored as `None`.
    pub fn set_size(&mut self, sel: Range<usize>, size: u8) {
        let size = (size != SIZE_DEFAULT).then_some(size);
        self.edit_style(sel, |s| s.size = size);
    }

    /// Clears character and line styles of `sel` (all lines it touches).
    pub fn clear_format(&mut self, sel: Range<usize>) {
        self.edit_style(sel.clone(), |s| *s = CharStyle::default());
        for line in self.lines_of(&sel) {
            self.lines[line] = LineStyle::default();
        }
    }

    fn edit_style(&mut self, sel: Range<usize>, f: impl Fn(&mut CharStyle)) {
        self.normalize();
        if sel.is_empty() {
            let mut s = self.typing_style(sel.start);
            f(&mut s);
            self.pending = Some(s);
            return;
        }
        self.checkpoint();
        let range = sel.start.min(self.styles.len())..sel.end.min(self.styles.len());
        for s in &mut self.styles[range] {
            f(s);
        }
    }

    /// The style at the start of `sel` (for the toolbar's current colour/size).
    pub fn style_at(&self, sel: &Range<usize>) -> CharStyle {
        if sel.is_empty() {
            self.typing_style(sel.start)
        } else {
            self.styles.get(sel.start).copied().unwrap_or_default()
        }
    }

    /// Line indices touched by `sel`.
    pub fn lines_of(&self, sel: &Range<usize>) -> Range<usize> {
        let line_of = |ch: usize| self.text.chars().take(ch).filter(|c| *c == '\n').count();
        let first = line_of(sel.start);
        let last = line_of(sel.end.max(sel.start));
        first..(last + 1).min(self.lines.len().max(1))
    }

    /// Toggles a list on the lines of `sel`.
    pub fn toggle_list(&mut self, sel: &Range<usize>, kind: ListKind) {
        self.normalize();
        self.checkpoint();
        let lines = self.lines_of(sel);
        let on = !self.lines[lines.clone()]
            .iter()
            .all(|l| l.list == Some(kind));
        for l in &mut self.lines[lines] {
            l.list = on.then_some(kind);
        }
    }

    /// Changes the indent of the lines of `sel` by `step` levels.
    pub fn indent(&mut self, sel: &Range<usize>, step: i8) {
        self.normalize();
        self.checkpoint();
        for line in self.lines_of(sel) {
            let l = &mut self.lines[line];
            l.indent = l.indent.saturating_add_signed(step).min(MAX_INDENT);
        }
    }

    /// The list kind of the lines of `sel`, if they all share one.
    pub fn list_of(&self, sel: &Range<usize>) -> Option<ListKind> {
        let lines = self.lines_of(sel);
        let first = self.lines.get(lines.start)?.list?;
        self.lines
            .get(lines)
            .is_some_and(|ls| ls.iter().all(|l| l.list == Some(first)))
            .then_some(first)
    }

    /// The draft as the model's [`RichText`]: offsets in UTF-16 units, one style entry per run
    /// of equal character style and kind, line styles over each non-empty line.
    pub fn to_rich(&self) -> RichText {
        let mut d = self.clone();
        d.normalize();
        let text = d.text.clone();
        // UTF-16 offset of each character boundary.
        let mut u16_at = Vec::with_capacity(d.styles.len() + 1);
        let mut acc = 0u32;
        for c in text.chars() {
            u16_at.push(acc);
            acc += u32::try_from(c.len_utf16()).unwrap_or(2);
        }
        u16_at.push(acc);

        let mut styles = Vec::new();
        let mut i = 0;
        while i < d.styles.len() {
            let s = d.styles[i];
            let mut j = i + 1;
            while j < d.styles.len() && d.styles[j] == s {
                j += 1;
            }
            for kind in s.kinds() {
                styles.push(TextStyle {
                    start: u16_at[i],
                    len: u16_at[j] - u16_at[i],
                    kind,
                });
            }
            i = j;
        }
        let mut line_start = 0usize;
        for (n, line) in text.split('\n').enumerate() {
            let len = char_len(line);
            let l = d.lines.get(n).copied().unwrap_or_default();
            if len > 0 {
                let (start, end) = (u16_at[line_start], u16_at[line_start + len]);
                let mut push = |kind| {
                    styles.push(TextStyle {
                        start,
                        len: end - start,
                        kind,
                    });
                };
                match l.list {
                    Some(ListKind::Bullet) => push(StyleKind::BulletList),
                    Some(ListKind::Numbered) => push(StyleKind::NumberedList),
                    None => {}
                }
                if l.indent > 0 {
                    push(StyleKind::Indent(u16::from(l.indent) * 10));
                }
            }
            line_start += len + 1;
        }
        let mentions = d
            .mentions
            .iter()
            .map(|m| Mention {
                uid: m.uid.clone(),
                pos: u16_at[m.range.start],
                len: u16_at[m.range.end] - u16_at[m.range.start],
                kind: m.kind,
            })
            .collect();
        debug_assert_eq!(acc, utf16_len(&text));
        RichText {
            quick_replies: Vec::new(),
            text,
            styles,
            mentions,
            quote: None,
            urgency: None,
        }
    }

    /// A draft filled from a stored [`RichText`] (a saved draft): styles, list lines and
    /// mentions are put back from the UTF-16 offsets of the wire form.
    pub fn from_rich(rich: &RichText, quote: Option<Quote>) -> Self {
        let mut d = Self {
            text: rich.text.clone(),
            quote,
            ..Self::default()
        };
        let n = char_len(&d.text);
        // The character index at each UTF-16 offset (a surrogate pair's second half maps to the
        // character itself).
        let mut at: Vec<usize> = Vec::with_capacity(n + 1);
        for (i, c) in d.text.chars().enumerate() {
            at.extend(std::iter::repeat_n(i, c.len_utf16()));
        }
        at.push(n);
        let char_at = |u: u32| at.get(u as usize).copied().unwrap_or(n);
        d.styles = vec![CharStyle::default(); n];
        d.lines = vec![LineStyle::default(); d.text.split('\n').count()];
        let mut line = 0;
        let line_of: Vec<usize> = d
            .text
            .chars()
            .map(|c| {
                let l = line;
                if c == '\n' {
                    line += 1;
                }
                l
            })
            .collect();
        for st in &rich.styles {
            let from = char_at(st.start).min(n);
            let to = char_at(st.start.saturating_add(st.len)).min(n);
            if st.kind.is_line_style() {
                for &l in &line_of[from..to] {
                    let Some(l) = d.lines.get_mut(l) else {
                        continue;
                    };
                    match st.kind {
                        StyleKind::BulletList => l.list = Some(ListKind::Bullet),
                        StyleKind::NumberedList => l.list = Some(ListKind::Numbered),
                        StyleKind::Indent(v) => {
                            l.indent = u8::try_from(v / 10).unwrap_or(MAX_INDENT).min(MAX_INDENT);
                        }
                        _ => {}
                    }
                }
            } else {
                for style in &mut d.styles[from..to] {
                    style.apply(st.kind);
                }
            }
        }
        d.mentions = rich
            .mentions
            .iter()
            .filter_map(|m| {
                let range = char_at(m.pos)..char_at(m.pos.saturating_add(m.len));
                (range.start < range.end).then(|| MentionSpan {
                    range,
                    uid: m.uid.clone(),
                    kind: m.kind,
                })
            })
            .collect();
        d.normalize();
        d
    }

    /// Takes what is to be sent and leaves an empty draft (the undo history goes too).
    pub fn take(&mut self) -> (RichText, Option<Quote>, Vec<PastedImage>) {
        let rich = self.to_rich();
        let quote = self.quote.take();
        let attachments = std::mem::take(&mut self.attachments);
        *self = Self::default();
        (rich, quote, attachments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types `s` at the end, one character at a time, as the widget would.
    fn type_text(d: &mut Draft, s: &str) {
        for c in s.chars() {
            let old = d.text.clone();
            d.text.push(c);
            assert_eq!(d.sync(&old), SyncOutcome::Kept);
        }
    }

    #[test]
    fn a_stored_draft_comes_back_with_styles_lists_and_mentions() {
        let mut d = Draft::default();
        type_text(&mut d, "Chào 😀 An\nhai");
        d.toggle(0..4, Toggle::Bold);
        d.set_color(5..6, Some(0x00db_342e));
        d.insert_mention(7..9, "An", "42", MentionKind::User);
        let last = d.text.chars().count();
        d.toggle_list(&(last..last), ListKind::Bullet);
        d.indent(&(last..last), 1);
        let rich = d.to_rich();
        assert!(
            !rich.mentions.is_empty() && rich.styles.len() >= 3,
            "{rich:?}"
        );
        let back = Draft::from_rich(&rich, None);
        assert_eq!(back.text, d.text);
        assert_eq!(back.to_rich(), rich);
        assert_eq!(back.styles(), d.styles());
        assert_eq!(back.line_styles(), d.line_styles());
        assert_eq!(back.mentions(), d.mentions());
        // Offsets past the text are dropped, not panicked on.
        let mut odd = rich.clone();
        odd.styles.push(TextStyle {
            start: 400,
            len: 9,
            kind: StyleKind::Bold,
        });
        assert_eq!(Draft::from_rich(&odd, None).to_rich(), rich);
    }

    #[test]
    fn typed_text_takes_the_pending_style() {
        let mut d = Draft::default();
        type_text(&mut d, "Xin ");
        d.toggle(4..4, Toggle::Bold);
        type_text(&mut d, "chào");
        d.caret_moved();
        let r = d.to_rich();
        assert_eq!(r.text, "Xin chào");
        assert_eq!(
            r.styles,
            vec![TextStyle {
                start: 4,
                len: 4,
                kind: StyleKind::Bold
            }]
        );
    }

    #[test]
    fn selection_toggles_and_runs_merge() {
        let mut d = Draft::default();
        type_text(&mut d, "một hai ba");
        d.toggle(0..7, Toggle::Bold);
        d.toggle(4..7, Toggle::Italic);
        d.set_color(4..10, Some(0x00db_342e));
        let r = d.to_rich();
        let got: Vec<(u32, u32, String)> = r
            .styles
            .iter()
            .map(|s| (s.start, s.len, s.kind.code()))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, 4, "b".into()),
                (4, 3, "b".into()),
                (4, 3, "i".into()),
                (4, 3, "c_db342e".into()),
                (7, 3, "c_db342e".into()),
            ]
        );
        // Toggling a fully bold range turns it off.
        d.toggle(0..7, Toggle::Bold);
        assert!(!d.is_on(0..7, Toggle::Bold));
    }

    #[test]
    fn mention_offsets_are_utf16_with_vietnamese_and_emoji() {
        let mut d = Draft::default();
        type_text(&mut d, "😀 Chào @ng");
        // "😀 Chào " is 7 chars; the '@' is at char 7.
        let caret = d.insert_mention(7..10, "Nguyễn Văn Ánh", "123", MentionKind::User);
        type_text(&mut d, "ơi 👋");
        let r = d.to_rich();
        assert_eq!(r.text, "😀 Chào @Nguyễn Văn Ánh ơi 👋");
        assert_eq!(caret, 7 + 15 + 1);
        // The emoji is 2 UTF-16 units, so the '@' is at unit 8 although it is char 7.
        assert_eq!(
            r.mentions,
            vec![Mention {
                uid: "123".into(),
                pos: 8,
                len: 15,
                kind: MentionKind::User
            }]
        );
        let at = r.text.find('@').unwrap();
        let end = at + "@Nguyễn Văn Ánh".len();
        assert_eq!(zalor_model::compose::byte_to_utf16(&r.text, at), 8);
        assert_eq!(zalor_model::compose::byte_to_utf16(&r.text, end), 23);
    }

    #[test]
    fn decomposed_vietnamese_counts_each_mark() {
        let mut d = Draft::default();
        // "Việt" with e + combining circumflex + combining dot below: 6 chars, 6 units.
        type_text(&mut d, "Vie\u{0302}\u{0323}t ");
        d.insert_mention(6..6, "All", "-1", MentionKind::All);
        let r = d.to_rich();
        assert_eq!(r.mentions[0].pos, 6);
        assert_eq!(r.mentions[0].len, 4);
        assert_eq!(r.mentions[0].kind, MentionKind::All);
    }

    #[test]
    fn backspace_into_a_mention_removes_it_whole() {
        let mut d = Draft::default();
        type_text(&mut d, "hi @a");
        d.insert_mention(3..5, "An", "1", MentionKind::User);
        assert_eq!(d.text, "hi @An ");
        // Backspace twice: the space, then the 'n' of the mention.
        let old = d.text.clone();
        d.text.pop();
        assert_eq!(d.sync(&old), SyncOutcome::Kept);
        let old = d.text.clone();
        d.text.pop();
        assert_eq!(d.sync(&old), SyncOutcome::Rewritten { cursor: 3 });
        assert_eq!(d.text, "hi ");
        assert!(d.mentions().is_empty());
    }

    #[test]
    fn typing_inside_a_mention_unmakes_it_and_edits_before_shift_it() {
        let mut d = Draft::default();
        type_text(&mut d, "@");
        d.insert_mention(0..1, "An", "1", MentionKind::User);
        let old = d.text.clone();
        d.text.insert(0, 'X');
        d.sync(&old);
        assert_eq!(d.mentions()[0].range, 1..4);
        let old = d.text.clone();
        d.text.insert(2, 'y'); // between '@' and 'A'
        d.sync(&old);
        assert!(d.mentions().is_empty());
    }

    #[test]
    fn ime_composition_replaces_preedit_cleanly() {
        // An IME first inserts the preedit "a", then replaces it with "â", then commits "ấ".
        let mut d = Draft::default();
        type_text(&mut d, "B");
        d.toggle(1..1, Toggle::Underline);
        for step in ["Ba", "Bâ", "Bấ"] {
            let old = d.text.clone();
            d.text = step.to_owned();
            assert_eq!(d.sync(&old), SyncOutcome::Kept);
        }
        assert_eq!(d.styles().len(), 2);
        assert!(d.styles()[1].underline);
        assert!(!d.styles()[0].underline);
    }

    #[test]
    fn lists_indent_and_newlines() {
        let mut d = Draft::default();
        type_text(&mut d, "một");
        d.toggle_list(&(0..0), ListKind::Bullet);
        type_text(&mut d, "\nhai");
        assert_eq!(d.line_styles()[1].list, Some(ListKind::Bullet));
        d.indent(&(4..4), 1);
        let r = d.to_rich();
        let got: Vec<(u32, u32, String)> = r
            .styles
            .iter()
            .map(|s| (s.start, s.len, s.kind.code()))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, 3, "lst_1".into()),
                (4, 3, "lst_1".into()),
                (4, 3, "ind_10".into()),
            ]
        );
        // Joining the lines keeps the first line's style.
        let old = d.text.clone();
        d.text = "mộthai".into();
        d.sync(&old);
        assert_eq!(d.line_styles().len(), 1);
    }

    #[test]
    fn undo_and_redo_restore_styles() {
        let mut d = Draft::default();
        type_text(&mut d, "abc def");
        d.toggle(0..3, Toggle::Bold);
        assert!(!d.to_rich().styles.is_empty());
        assert!(d.undo());
        assert!(d.to_rich().styles.is_empty());
        assert!(d.redo());
        assert!(!d.to_rich().styles.is_empty());
        while d.undo() {}
        assert_eq!(d.text, "");
    }

    #[test]
    fn size_default_is_not_sent() {
        let mut d = Draft::default();
        type_text(&mut d, "ab");
        d.set_size(0..1, SIZE_LARGE);
        d.set_size(1..2, SIZE_DEFAULT);
        let r = d.to_rich();
        assert_eq!(r.styles.len(), 1);
        assert_eq!(r.styles[0].kind, StyleKind::Size(18));
        d.clear_format(0..2);
        assert!(d.to_rich().styles.is_empty());
    }
}
