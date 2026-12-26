//! Zalo's emoji sprite sheet, decoded, as the client hands it to the UI (docs/re/emoji.md).
//!
//! The client finds the sheet on Zalo's web CDN at runtime and caches it; nothing of it is
//! bundled with zalor. When it cannot get the sheet the UI keeps drawing emoji with its fonts.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// Where the decoded sheet comes from. Every window draws with a texture of its own, so the
/// model keeps this, not the pixels: each loads them when it needs them and lets them go once
/// they are uploaded.
#[derive(Clone)]
pub struct EmojiSheetSource(Arc<Loader>);

type Loader = dyn Fn() -> Result<EmojiSheet, String> + Send + Sync;

impl EmojiSheetSource {
    pub fn new(load: impl Fn() -> Result<EmojiSheet, String> + Send + Sync + 'static) -> Self {
        Self(Arc::new(load))
    }

    /// Decodes the sheet. Slow (~34 MB of pixels): not for the UI thread.
    pub fn load(&self) -> Result<EmojiSheet, String> {
        (self.0)()
    }
}

impl PartialEq for EmojiSheetSource {
    /// The same delivery of the client's, not the same pixels.
    fn eq(&self, other: &Self) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(&self.0), Arc::as_ptr(&other.0))
    }
}

impl Eq for EmojiSheetSource {}

impl fmt::Debug for EmojiSheetSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EmojiSheetSource")
    }
}

/// A decoded sheet: RGBA pixels and the cell of every key.
#[derive(Clone, PartialEq, Eq)]
pub struct EmojiSheet {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, unmultiplied RGBA, row-major.
    pub rgba: Arc<[u8]>,
    /// Cells across the sheet (cells are square: `width / columns` pixels).
    pub columns: u32,
    /// `key -> (column, row)`, 1-based. Keys are Unicode emoji sequences and the classic
    /// emoticons (`:)`, `/-heart`).
    pub cells: Arc<HashMap<String, (u16, u16)>>,
}

impl EmojiSheet {
    /// Side of one cell in pixels.
    pub fn cell_px(&self) -> u32 {
        self.width / self.columns.max(1)
    }

    /// The cell of `key`: exactly, else without variation selectors (U+FE0F), else with one
    /// after the first character (`❤` is stored as `❤️` by some sheets and the other way round).
    pub fn cell(&self, key: &str) -> Option<(u16, u16)> {
        if let Some(c) = self.cells.get(key) {
            return Some(*c);
        }
        let bare: String = key.chars().filter(|c| *c != '\u{fe0f}').collect();
        if let Some(c) = self.cells.get(&bare) {
            return Some(*c);
        }
        if bare.is_ascii() && bare.bytes().any(|b| b.is_ascii_uppercase()) {
            // The official client looks emoticons up in lower case (`:D` is `:d`).
            return self.cells.get(&bare.to_ascii_lowercase()).copied();
        }
        let mut chars = bare.chars();
        let first = chars.next()?;
        let with: String = std::iter::once(first)
            .chain(std::iter::once('\u{fe0f}'))
            .chain(chars)
            .collect();
        self.cells.get(&with).copied()
    }
}

impl fmt::Debug for EmojiSheet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmojiSheet")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("columns", &self.columns)
            .field("cells", &self.cells.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(keys: &[(&str, (u16, u16))]) -> EmojiSheet {
        EmojiSheet {
            width: 102,
            height: 4,
            rgba: vec![0; 102 * 4 * 4].into(),
            columns: 51,
            cells: Arc::new(keys.iter().map(|(k, c)| ((*k).to_owned(), *c)).collect()),
        }
    }

    #[test]
    fn lookup_tolerates_variation_selectors() {
        let s = sheet(&[
            ("\u{2764}", (5, 6)),
            ("\u{263a}\u{fe0f}", (7, 8)),
            (":)", (42, 8)),
            (":d", (42, 1)),
        ]);
        assert_eq!(s.cell_px(), 2);
        assert_eq!(s.cell(":)"), Some((42, 8)));
        assert_eq!(s.cell("\u{2764}\u{fe0f}"), Some((5, 6)));
        assert_eq!(s.cell("\u{263a}"), Some((7, 8)));
        assert_eq!(s.cell(":D"), Some((42, 1)));
        assert_eq!(s.cell(":X"), None);
        assert_eq!(s.cell("x"), None);
        assert_eq!(s.cell(""), None);
        assert!(format!("{s:?}").contains("cells: 4"));
    }
}
