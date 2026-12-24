//! A plain-text table: left-aligned columns, a header row, one space-padded
//! line per row. Cells are flattened to one line and long ones truncated.

use std::fmt::Write as _;

/// Longest cell before truncation.
pub const MAX_CELL: usize = 40;
/// Longest last-column cell (message text) before truncation.
pub const MAX_LAST_CELL: usize = 200;

pub struct Table {
    headers: Vec<&'static str>,
    rows: Vec<Vec<String>>,
}

impl Table {
    pub fn new(headers: &[&'static str]) -> Self {
        Self {
            headers: headers.to_vec(),
            rows: Vec::new(),
        }
    }

    /// Adds a row. The last column may be longer ([`MAX_LAST_CELL`]).
    pub fn row(&mut self, cells: Vec<String>) {
        let n = cells.len();
        self.rows.push(
            cells
                .into_iter()
                .enumerate()
                .map(|(i, c)| clean(&c, if i + 1 == n { MAX_LAST_CELL } else { MAX_CELL }))
                .collect(),
        );
    }

    pub fn render(&self) -> String {
        let mut widths: Vec<usize> = self.headers.iter().map(|h| h.chars().count()).collect();
        for row in &self.rows {
            for (w, cell) in widths.iter_mut().zip(row) {
                *w = (*w).max(cell.chars().count());
            }
        }
        let mut out = String::new();
        let header: Vec<String> = self.headers.iter().map(|h| (*h).to_owned()).collect();
        for row in std::iter::once(&header).chain(&self.rows) {
            let mut line = String::new();
            for (i, (cell, w)) in row.iter().zip(&widths).enumerate() {
                if i + 1 == row.len() {
                    line.push_str(cell);
                } else {
                    let pad = w - cell.chars().count();
                    let _ = write!(line, "{cell}{:pad$}  ", "");
                }
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }
}

/// Whether a terminal acts on `c` or lets it reorder the line: DEL, the C1 controls and the
/// bidirectional marks.
pub fn steers(c: char) -> bool {
    matches!(c, '\u{7f}'..='\u{9f}' | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// One line, control characters replaced by spaces, at most `max` chars.
pub fn clean(s: &str, max: usize) -> String {
    let flat: String = s
        .chars()
        .map(|c| if c.is_control() || steers(c) { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        let mut cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        cut.push('…');
        cut
    } else {
        flat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_and_cleans() {
        let mut t = Table::new(&["ID", "NAME"]);
        t.row(vec!["1".into(), "Nguyễn\nVăn A".into()]);
        t.row(vec!["12345".into(), "B".into()]);
        assert_eq!(t.render(), "ID     NAME\n1      Nguyễn Văn A\n12345  B\n");
        assert_eq!(clean("abcdef", 4), "abc…");
        assert_eq!(clean("a\u{1b}[2J\u{9b}b\u{202e}c", 40), "a [2J b c");
    }
}
