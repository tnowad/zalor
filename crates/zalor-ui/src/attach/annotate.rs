//! Drawing on a screenshot before it is sent (Zalo PC's capture tool has pen, box and arrow).
//! Marks are kept as fractions of the image and painted into the pixels when it is sent.

use image::{Rgba, RgbaImage};

/// The one mark colour (the capture tool's default red).
pub const COLOR: Rgba<u8> = Rgba([230, 40, 40, 255]);

/// A point as fractions (0..=1) of the image.
pub type Point = (f32, f32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Drag to choose the part to send.
    #[default]
    Select,
    Pen,
    Box,
    Arrow,
    /// A straight line (the photo editor's).
    Line,
    Ellipse,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Pen(Vec<Point>),
    Box(Point, Point),
    Arrow(Point, Point),
    Line(Point, Point),
    /// The ellipse inside the box between the two points.
    Ellipse(Point, Point),
}

impl Mark {
    /// A mark starting at `p` for a drawing tool.
    pub fn start(tool: Tool, p: Point) -> Option<Self> {
        match tool {
            Tool::Select => None,
            Tool::Pen => Some(Self::Pen(vec![p])),
            Tool::Box => Some(Self::Box(p, p)),
            Tool::Arrow => Some(Self::Arrow(p, p)),
            Tool::Line => Some(Self::Line(p, p)),
            Tool::Ellipse => Some(Self::Ellipse(p, p)),
        }
    }

    /// Follows the drag to `p`.
    pub fn drag_to(&mut self, p: Point) {
        match self {
            Self::Pen(points) => points.push(p),
            Self::Box(_, b) | Self::Arrow(_, b) | Self::Line(_, b) | Self::Ellipse(_, b) => *b = p,
        }
    }

    /// The straight segments to stroke, in the coordinates of a `width` x `height` area.
    pub fn segments(&self, width: f32, height: f32) -> Vec<((f32, f32), (f32, f32))> {
        let at = |p: Point| (p.0 * width, p.1 * height);
        match self {
            Self::Pen(points) => points.windows(2).map(|w| (at(w[0]), at(w[1]))).collect(),
            Self::Box(a, b) => {
                let (a, b) = (at(*a), at(*b));
                let (c, d) = ((b.0, a.1), (a.0, b.1));
                vec![(a, c), (c, b), (b, d), (d, a)]
            }
            Self::Line(a, b) => vec![(at(*a), at(*b))],
            Self::Ellipse(a, b) => {
                let (a, b) = (at(*a), at(*b));
                let centre = (f32::midpoint(a.0, b.0), f32::midpoint(a.1, b.1));
                let (rx, ry) = ((b.0 - a.0).abs() / 2.0, (b.1 - a.1).abs() / 2.0);
                let point = |i: u16| {
                    let (sin, cos) = (f32::from(i) * std::f32::consts::TAU / 64.0).sin_cos();
                    (centre.0 + rx * cos, centre.1 + ry * sin)
                };
                (0..64).map(|i| (point(i), point(i + 1))).collect()
            }
            Self::Arrow(a, b) => {
                let (a, b) = (at(*a), at(*b));
                let (dx, dy) = (a.0 - b.0, a.1 - b.1);
                let length = dx.hypot(dy);
                if length < 1.0 {
                    return Vec::new();
                }
                let head = (length * 0.25).min(width.max(height) * 0.03);
                let (ux, uy) = (dx / length, dy / length);
                // The two barbs, 30 degrees either side of the shaft.
                let (sin, cos) = 30f32.to_radians().sin_cos();
                let barb = |s: f32| {
                    (
                        b.0 + head * (ux * cos - uy * s),
                        b.1 + head * (uy * cos + ux * s),
                    )
                };
                vec![(a, b), (b, barb(sin)), (b, barb(-sin))]
            }
        }
    }
}

/// The stroke width for an image of this size, in image pixels.
pub fn stroke_width(width: u32, height: u32) -> u32 {
    (width.max(height) / 400).max(3)
}

/// `img` with the marks painted on it.
pub fn apply(img: &RgbaImage, marks: &[Mark]) -> RgbaImage {
    apply_colored(img, marks, COLOR)
}

/// [`apply`] in a colour of the caller's choice.
pub fn apply_colored(img: &RgbaImage, marks: &[Mark], color: Rgba<u8>) -> RgbaImage {
    let mut out = img.clone();
    let width = stroke_width(img.width(), img.height());
    stroke(&mut out, marks, color, width);
    out
}

/// Paints the marks onto `out` with a stroke `thickness` pixels wide.
pub fn stroke(out: &mut RgbaImage, marks: &[Mark], color: Rgba<u8>, thickness: u32) {
    let (width, height) = out.dimensions();
    #[expect(clippy::cast_precision_loss, reason = "screen sizes are small")]
    let size = (width as f32, height as f32);
    let half = i64::from(thickness / 2).max(1);
    for mark in marks {
        for (a, b) in mark.segments(size.0, size.1) {
            let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.0);
            let mut i = 0.0;
            while i <= steps {
                let t = i / steps;
                #[expect(clippy::cast_possible_truncation, reason = "within the image")]
                let (x, y) = (
                    (a.0 + (b.0 - a.0) * t).round() as i64,
                    (a.1 + (b.1 - a.1) * t).round() as i64,
                );
                dot(out, x, y, half, color);
                i += 1.0;
            }
        }
    }
}

fn dot(img: &mut RgbaImage, x: i64, y: i64, radius: i64, color: Rgba<u8>) {
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            if let (Ok(px), Ok(py)) = (u32::try_from(x + dx), u32::try_from(y + dy))
                && px < img.width()
                && py < img.height()
            {
                img.put_pixel(px, py, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_painted_where_they_were_drawn() {
        let img = RgbaImage::from_pixel(100, 100, Rgba([0, 0, 0, 255]));
        let mut boxed = Mark::start(Tool::Box, (0.1, 0.1)).unwrap();
        boxed.drag_to((0.5, 0.5));
        let out = apply(&img, &[boxed]);
        assert_eq!(*out.get_pixel(30, 10), COLOR);
        assert_eq!(*out.get_pixel(50, 30), COLOR);
        assert_eq!(out.get_pixel(30, 30).0[0], 0);
        // Off the image is clipped, not a panic.
        let mut pen = Mark::start(Tool::Pen, (-1.0, 0.5)).unwrap();
        pen.drag_to((2.0, 0.5));
        assert_eq!(*apply(&img, &[pen]).get_pixel(99, 50), COLOR);
        assert!(Mark::start(Tool::Select, (0.0, 0.0)).is_none());
    }

    #[test]
    fn an_arrow_has_a_head_unless_it_has_no_length() {
        let arrow = Mark::Arrow((0.0, 0.0), (1.0, 1.0));
        assert_eq!(arrow.segments(100.0, 100.0).len(), 3);
        assert!(
            Mark::Arrow((0.5, 0.5), (0.5, 0.5))
                .segments(10.0, 10.0)
                .is_empty()
        );
    }
}
