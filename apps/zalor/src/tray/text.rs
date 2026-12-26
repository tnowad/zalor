//! A small CPU canvas with text, for the menu of the `XEmbed` tray: that protocol has no menus,
//! so zalor draws its own. Text is set in the bundled Inter (it covers Vietnamese), unshaped:
//! one glyph per character, and a letter Inter lacks (CJK, emoji) shows as its "missing" box.

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};

/// Sub-rows per pixel row, for smooth edges.
const SUB: u16 = 4;
/// Straight pieces per curve: plenty at menu sizes.
const STEPS: u16 = 8;

/// An opaque picture, one `0x00RRGGBB` value a pixel.
pub struct Canvas {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u32>,
}

/// One straight piece of a glyph's outline, in canvas pixels.
type Edge = (f32, f32, f32, f32);

struct Outline {
    edges: Vec<Edge>,
    /// Where the glyph's origin goes.
    origin: (f32, f32),
    start: (f32, f32),
    at: (f32, f32),
}

impl Outline {
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        // Fonts count upwards, pixels downwards.
        (self.origin.0 + x, self.origin.1 - y)
    }

    fn edge_to(&mut self, to: (f32, f32)) {
        self.edges.push((self.at.0, self.at.1, to.0, to.1));
        self.at = to;
    }
}

// The names of Bezier points.
#[expect(clippy::many_single_char_names)]
impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.place(x, y);
        self.start = self.at;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let to = self.place(x, y);
        self.edge_to(to);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (from, c, to) = (self.at, self.place(cx, cy), self.place(x, y));
        for i in 1..=STEPS {
            let t = f32::from(i) / f32::from(STEPS);
            let u = 1.0 - t;
            let at = |a: f32, b: f32, d: f32| u * u * a + 2.0 * u * t * b + t * t * d;
            self.edge_to((at(from.0, c.0, to.0), at(from.1, c.1, to.1)));
        }
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let from = self.at;
        let (b, c, to) = (self.place(cx0, cy0), self.place(cx1, cy1), self.place(x, y));
        for i in 1..=STEPS {
            let t = f32::from(i) / f32::from(STEPS);
            let u = 1.0 - t;
            let at = |a: f32, b: f32, c: f32, d: f32| {
                u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
            };
            self.edge_to((at(from.0, b.0, c.0, to.0), at(from.1, b.1, c.1, to.1)));
        }
    }

    fn close(&mut self) {
        let start = self.start;
        self.edge_to(start);
    }
}

fn font() -> Option<FontRef<'static>> {
    FontRef::new(zalor_ui::fonts::INTER_REGULAR).ok()
}

fn glyph(font: &FontRef<'_>, c: char) -> GlyphId {
    font.charmap().map(c).unwrap_or(GlyphId::NOTDEF)
}

fn advance(font: &FontRef<'_>, id: GlyphId, size: f32) -> f32 {
    font.glyph_metrics(Size::new(size), LocationRef::default())
        .advance_width(id)
        .unwrap_or(0.0)
}

/// The width of `text` at `size` pixels.
pub fn width(text: &str, size: f32) -> f32 {
    font().map_or(0.0, |f| {
        text.chars().map(|c| advance(&f, glyph(&f, c), size)).sum()
    })
}

/// `color` over `under` with the given coverage.
fn blend(under: u32, color: u32, coverage: f32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16] {
        let (a, b) = (((under >> shift) & 0xff), ((color >> shift) & 0xff));
        // A byte each.
        #[expect(clippy::cast_precision_loss)]
        let (a, b) = (a as f32, b as f32);
        // Between two bytes, so it fits.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mixed = (a + (b - a) * coverage.clamp(0.0, 1.0)).round() as u32;
        out |= mixed << shift;
    }
    out
}

impl Canvas {
    pub fn new(width: u16, height: u16, color: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![color; usize::from(width) * usize::from(height)],
        }
    }

    pub fn fill(&mut self, x: u16, y: u16, width: u16, height: u16, color: u32) {
        for row in y..y.saturating_add(height).min(self.height) {
            for column in x..x.saturating_add(width).min(self.width) {
                self.pixels[usize::from(row) * usize::from(self.width) + usize::from(column)] =
                    color;
            }
        }
    }

    /// Writes `text` from `x`, its letters standing on `baseline`.
    pub fn text(&mut self, x: f32, baseline: f32, text: &str, size: f32, color: u32) {
        let Some(font) = font() else { return };
        let outlines = font.outline_glyphs();
        let mut pen = x;
        for c in text.chars() {
            let id = glyph(&font, c);
            if let Some(shape) = outlines.get(id) {
                let mut outline = Outline {
                    edges: Vec::new(),
                    origin: (pen, baseline),
                    start: (pen, baseline),
                    at: (pen, baseline),
                };
                let settings = DrawSettings::unhinted(Size::new(size), LocationRef::default());
                if shape.draw(settings, &mut outline).is_ok() {
                    self.paint(&outline.edges, color);
                }
            }
            pen += advance(&font, id, size);
        }
    }

    /// Fills the outline (non-zero winding), row by row.
    fn paint(&mut self, edges: &[Edge], color: u32) {
        let (mut top, mut bottom) = (f32::MAX, f32::MIN);
        for &(_, y0, _, y1) in edges {
            top = top.min(y0).min(y1);
            bottom = bottom.max(y0).max(y1);
        }
        let width = usize::from(self.width);
        let mut coverage = vec![0.0_f32; width];
        let mut crossings: Vec<(f32, i32)> = Vec::new();
        for row in 0..self.height {
            let y = f32::from(row);
            if y + 1.0 <= top || y >= bottom {
                continue;
            }
            coverage.fill(0.0);
            for sub in 0..SUB {
                let line = y + (f32::from(sub) + 0.5) / f32::from(SUB);
                crossings.clear();
                for &(x0, y0, x1, y1) in edges {
                    if (y0 <= line) != (y1 <= line) {
                        let x = x0 + (line - y0) / (y1 - y0) * (x1 - x0);
                        crossings.push((x, if y1 > y0 { 1 } else { -1 }));
                    }
                }
                crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut winding = 0;
                let mut since = 0.0;
                for &(x, turn) in &crossings {
                    if winding == 0 {
                        since = x;
                    }
                    winding += turn;
                    if winding == 0 {
                        cover(&mut coverage, since, x, 1.0 / f32::from(SUB));
                    }
                }
            }
            let start = usize::from(row) * width;
            for (pixel, &amount) in self.pixels[start..start + width].iter_mut().zip(&coverage) {
                if amount > 0.0 {
                    *pixel = blend(*pixel, color, amount);
                }
            }
        }
    }
}

// Columns of a canvas at most 65535 wide.
#[expect(clippy::cast_precision_loss)]
/// Adds `weight` for the part of every pixel between `from` and `to`.
fn cover(row: &mut [f32], from: f32, to: f32, weight: f32) {
    let (from, to) = (from.max(0.0), to.min(row.len() as f32));
    if from >= to {
        return;
    }
    // Not negative, and within the row.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (first, last) = (from as usize, (to.ceil() as usize).min(row.len()));
    for (i, amount) in row.iter_mut().enumerate().take(last).skip(first) {
        let left = i as f32;
        *amount += (to.min(left + 1.0) - from.max(left)).max(0.0) * weight;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink(text: &str) -> usize {
        let mut canvas = Canvas::new(120, 24, 0);
        canvas.text(2.0, 18.0, text, 14.0, 0x00ff_ffff);
        canvas.pixels.iter().filter(|p| **p != 0).count()
    }

    #[test]
    fn vietnamese_letters_are_drawn() {
        assert_eq!(ink(" "), 0);
        // The marks add ink, and Inter has the letters (none is the "missing" box).
        assert!(ink("o") > 0);
        assert!(ink("ổ") > ink("ô"));
        assert!(ink("ô") > ink("o"));
        let f = font().unwrap();
        for c in "Ẩn Thoát Đã tắt thông báo đến ngày mai ữ".chars() {
            assert!(f.charmap().map(c).is_some(), "{c}");
        }
        assert!(width("mm", 14.0) > width("ii", 14.0));
    }

    #[test]
    fn drawing_stays_inside_the_canvas() {
        let mut canvas = Canvas::new(10, 8, 0);
        canvas.text(-5.0, 30.0, "WWW", 40.0, 0x00ff_ffff);
        canvas.fill(8, 6, 100, 100, 1);
        assert_eq!(canvas.pixels.len(), 80);
    }
}
