//! What an engine read: lines of words with their places in the picture.

/// A place in a picture, as fractions of its width and height.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// From pixels of a `width` x `height` picture, kept inside it.
    pub(crate) fn pixels(x: f64, y: f64, w: f64, h: f64, width: u32, height: u32) -> Self {
        let unit = |v: f64, of: u32| (v / f64::from(of.max(1))).clamp(0.0, 1.0) as f32;
        let (x0, y0) = (unit(x, width), unit(y, height));
        Self {
            x: x0,
            y: y0,
            w: unit(x + w, width) - x0,
            h: unit(y + h, height) - y0,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub rect: Rect,
}

/// The words of one printed line, in reading order.
#[derive(Clone, PartialEq, Default)]
pub struct Line {
    pub words: Vec<Word>,
}

/// Everything read in one picture. Its words are numbered through the lines from 0.
#[derive(Clone, PartialEq, Default)]
pub struct Page {
    pub lines: Vec<Line>,
}

// What was read is message content: never in a log.
zalo_redact::redacted_debug!(
    struct Word {}
);
zalo_redact::redacted_debug!(
    struct Line {}
);
zalo_redact::redacted_debug!(
    struct Page {}
);

impl Page {
    pub fn words(&self) -> impl Iterator<Item = &Word> {
        self.lines.iter().flat_map(|l| &l.words)
    }

    pub fn len(&self) -> usize {
        self.lines.iter().map(|l| l.words.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.words.is_empty())
    }

    /// The whole text, one line per printed line.
    pub fn text(&self) -> String {
        self.text_of(|_| true)
    }

    /// The text of the words `keep` says yes to, by number. Lines without one leave nothing.
    pub fn text_of(&self, keep: impl Fn(usize) -> bool) -> String {
        let mut out = String::new();
        let mut at = 0;
        for line in &self.lines {
            let mut first = true;
            for word in &line.words {
                if keep(at) {
                    if first && !out.is_empty() {
                        out.push('\n');
                    } else if !first {
                        out.push(' ');
                    }
                    first = false;
                    out.push_str(&word.text);
                }
                at += 1;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_words_keep_their_lines() {
        let line = |words: &[&str]| Line {
            words: words
                .iter()
                .map(|w| Word {
                    text: (*w).to_owned(),
                    rect: Rect::default(),
                })
                .collect(),
        };
        let page = Page {
            lines: vec![
                line(&["Xin", "chào"]),
                line(&["các", "bạn"]),
                line(&["hết"]),
            ],
        };
        assert_eq!(page.text(), "Xin chào\ncác bạn\nhết");
        assert_eq!(page.text_of(|i| i == 1 || i == 4), "chào\nhết");
        assert_eq!(page.len(), 5);
        assert!(!format!("{page:?}").contains("chào"));
    }
}
