//! Geometry of the virtualised, bottom-pinned message log, without egui.
//!
//! Rows have variable heights, measured once and cached by the widget. From those heights this
//! module computes row tops (a prefix sum), the rows that intersect the viewport, and the scroll
//! correction that keeps the viewport still when older history is prepended above it.

use std::ops::Range;

/// Row tops and the total content height.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    /// `tops[i]` is the y of row `i` relative to the content top. One extra entry holds the end.
    tops: Vec<f32>,
}

impl Geometry {
    /// `header` is space reserved above the first row (for the "loading older" line); `gap`
    /// is the space between rows.
    pub fn new(header: f32, heights: impl IntoIterator<Item = f32>, gap: f32) -> Self {
        let mut tops = vec![header];
        let mut y = header;
        for h in heights {
            y += h + gap;
            tops.push(y);
        }
        Self { tops }
    }

    pub fn len(&self) -> usize {
        self.tops.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn total_height(&self) -> f32 {
        *self.tops.last().unwrap_or(&0.0)
    }

    pub fn top(&self, row: usize) -> f32 {
        self.tops[row]
    }

    /// Height of `row` including its gap.
    pub fn height(&self, row: usize) -> f32 {
        self.tops[row + 1] - self.tops[row]
    }

    /// Rows that intersect `min_y..max_y`.
    pub fn visible(&self, min_y: f32, max_y: f32) -> Range<usize> {
        if self.is_empty() {
            return 0..0;
        }
        // First row whose bottom is below min_y.
        let start = self.tops[1..].partition_point(|&bottom| bottom <= min_y);
        // First row whose top is at or below max_y.
        let end = self.tops[..self.len()].partition_point(|&top| top < max_y);
        start..end.max(start)
    }
}

/// The row at the top of the viewport and how far into it the viewport starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub uid: u64,
    /// The row's top when the anchor was taken.
    pub top: f32,
    /// `viewport.min.y - top`.
    pub delta: f32,
}

impl Anchor {
    /// Takes the anchor for a viewport starting at `min_y`.
    pub fn take(geometry: &Geometry, uids: &[u64], min_y: f32) -> Option<Self> {
        let row = geometry.visible(min_y, min_y + 1.0).start;
        let uid = *uids.get(row)?;
        let top = geometry.top(row);
        Some(Self {
            uid,
            top,
            delta: min_y - top,
        })
    }

    /// The scroll offset that keeps this anchor in place in the new `geometry`, if the anchor row
    /// moved (for example because older rows were inserted above it). `None` means "leave the
    /// scroll offset alone".
    pub fn correction(&self, geometry: &Geometry, uids: &[u64]) -> Option<f32> {
        let row = uids.iter().position(|&u| u == self.uid)?;
        let top = geometry.top(row);
        ((top - self.top).abs() > 0.5).then_some(top + self.delta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "{a} != {b}");
    }

    #[test]
    fn prefix_sums() {
        let g = Geometry::new(10.0, [20.0, 30.0, 40.0], 2.0);
        assert_eq!(g.len(), 3);
        close(g.top(0), 10.0);
        close(g.top(1), 32.0);
        close(g.top(2), 64.0);
        close(g.total_height(), 106.0);
        close(g.height(1), 32.0);
    }

    #[test]
    fn visible_range() {
        // Rows: [0,10) [10,20) [20,30) [30,40)
        let g = Geometry::new(0.0, [10.0; 4], 0.0);
        assert_eq!(g.visible(0.0, 10.0), 0..1);
        assert_eq!(g.visible(5.0, 25.0), 0..3);
        assert_eq!(g.visible(10.0, 20.0), 1..2);
        assert_eq!(g.visible(35.0, 100.0), 3..4);
        assert_eq!(g.visible(100.0, 200.0), 4..4);
        assert_eq!(Geometry::new(0.0, [], 0.0).visible(0.0, 10.0), 0..0);
    }

    #[test]
    fn prepend_keeps_viewport_on_the_same_row() {
        let uids = [7, 8, 9];
        let before = Geometry::new(0.0, [10.0, 20.0, 30.0], 0.0);
        // Viewport starts 5px into row 8.
        let anchor = Anchor::take(&before, &uids, 15.0).unwrap();
        assert_eq!(anchor.uid, 8);
        close(anchor.delta, 5.0);
        assert_eq!(anchor.correction(&before, &uids), None, "nothing moved");

        // Two older rows (uids 5 and 6, 25px each) arrive above.
        let uids_after = [5, 6, 7, 8, 9];
        let after = Geometry::new(0.0, [25.0, 25.0, 10.0, 20.0, 30.0], 0.0);
        assert_eq!(anchor.correction(&after, &uids_after), Some(65.0));
    }

    #[test]
    fn appending_below_does_not_move_the_anchor() {
        let anchor = Anchor::take(&Geometry::new(0.0, [10.0, 10.0], 0.0), &[1, 2], 12.0).unwrap();
        let after = Geometry::new(0.0, [10.0, 10.0, 50.0], 0.0);
        assert_eq!(anchor.correction(&after, &[1, 2, 3]), None);
    }

    #[test]
    fn anchor_row_removed() {
        let anchor = Anchor::take(&Geometry::new(0.0, [10.0], 0.0), &[1], 0.0).unwrap();
        assert_eq!(
            anchor.correction(&Geometry::new(0.0, [10.0], 0.0), &[2]),
            None
        );
    }
}
