//! Pictures of text drawn here, and how far what was read is from it.

#![allow(
    dead_code,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "a few hundred pixels; not every test uses every helper"
)]

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};

const FONT: &[u8] = include_bytes!("../../../zalor-ui/assets/fonts/Inter-Regular.ttf");

struct Pen<'a> {
    path: &'a mut PathBuilder,
    at: (f32, f32),
}

/// Font outlines point up; pictures down.
impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.at.0 + x, self.at.1 - y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.at.0 + x, self.at.1 - y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (ox, oy) = self.at;
        self.path.quad_to(ox + cx, oy - cy, ox + x, oy - y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (ox, oy) = self.at;
        self.path
            .cubic_to(ox + ax, oy - ay, ox + bx, oy - by, ox + x, oy - y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

/// `lines` in `size` pixel letters, dark on light.
pub fn draw(lines: &[&str], size: f32, width: u32) -> (Vec<u8>, u32, u32) {
    paint(lines, size, width, (255, 20, 0.0))
}

/// The same with the greys of paper and ink, and the page turned by `degrees`.
pub fn paint(
    lines: &[&str],
    size: f32,
    width: u32,
    (paper, ink, degrees): (u8, u8, f32),
) -> (Vec<u8>, u32, u32) {
    let font = FontRef::new(FONT).unwrap();
    let outlines = font.outline_glyphs();
    let metrics = font.glyph_metrics(Size::new(size), LocationRef::default());
    let charmap = font.charmap();
    let step = size * 1.6;
    let height = (step * (lines.len() as f32 + 0.6)) as u32;
    let mut picture = Pixmap::new(width, height).unwrap();
    picture.fill(Color::from_rgba8(paper, paper, paper, 255));
    let mut path = PathBuilder::new();
    for (i, line) in lines.iter().enumerate() {
        let mut x = size;
        let y = step * (i as f32 + 1.0);
        for c in line.chars() {
            let glyph = charmap.map(c).unwrap();
            if let Some(outline) = outlines.get(glyph) {
                let settings = DrawSettings::unhinted(Size::new(size), LocationRef::default());
                let mut pen = Pen {
                    path: &mut path,
                    at: (x, y),
                };
                outline.draw(settings, &mut pen).unwrap();
            }
            x += metrics.advance_width(glyph).unwrap_or(size / 2.0);
        }
        assert!(x < width as f32, "the line does not fit");
    }
    let mut paint = Paint::default();
    paint.set_color_rgba8(ink, ink, ink, 255);
    paint.anti_alias = true;
    picture.fill_path(
        &path.finish().unwrap(),
        &paint,
        FillRule::Winding,
        Transform::from_rotate_at(degrees, width as f32 / 2.0, height as f32 / 2.0),
        None,
    );
    (picture.take(), width, height)
}

/// How many characters of `want` are not read back, of 1000: the edit distance.
pub fn errors_per_thousand(want: &str, got: &str) -> usize {
    let (want, got): (Vec<char>, Vec<char>) = (want.chars().collect(), got.chars().collect());
    let mut row: Vec<usize> = (0..=got.len()).collect();
    for (i, a) in want.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, b) in got.iter().enumerate() {
            let next = (corner + usize::from(a != b))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            corner = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[got.len()] * 1000 / want.len().max(1)
}
