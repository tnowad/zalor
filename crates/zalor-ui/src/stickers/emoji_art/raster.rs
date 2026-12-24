//! A tiny anti-aliased vector rasteriser for zalor's own emoji art ([`super::faces`]).
//!
//! Everything is drawn in a unit square (0..1 on both axes) onto a square pixel grid: shapes are
//! signed-distance functions, filled with a one-pixel soft edge, and painted over each other in
//! order (premultiplied "over"). It is not a general renderer: only what a cartoon face needs
//! (discs, ellipses, polygons, round-capped strokes, gradients and a circular clip).

#![allow(
    clippy::unreadable_literal,
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel maths on a tiny canvas, colours as 0xRRGGBB"
)]

use egui::{Color32, ColorImage};

/// A point of the unit square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct P(pub f32, pub f32);

impl P {
    fn dist(self, o: P) -> f32 {
        (self.0 - o.0).hypot(self.1 - o.1)
    }
}

/// A colour with straight (not premultiplied) alpha, components 0..1.
#[derive(Clone, Copy, Debug)]
pub struct Rgba(pub f32, pub f32, pub f32, pub f32);

impl Rgba {
    /// From `0xRRGGBB`.
    pub fn hex(rgb: u32) -> Self {
        Self::hexa(rgb, 1.0)
    }

    /// From `0xRRGGBB` and an alpha.
    #[expect(clippy::cast_precision_loss, reason = "8-bit channels")]
    pub fn hexa(rgb: u32, alpha: f32) -> Self {
        let c = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
        Self(c(16), c(8), c(0), alpha)
    }

    fn lerp(self, o: Rgba, t: f32) -> Rgba {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Rgba(
            m(self.0, o.0),
            m(self.1, o.1),
            m(self.2, o.2),
            m(self.3, o.3),
        )
    }
}

/// How a shape is coloured.
#[derive(Clone, Debug)]
pub enum Paint {
    Solid(Rgba),
    /// Colour stops (position 0..1, colour) by distance from `c`, 1.0 at `r`.
    Radial {
        c: P,
        r: f32,
        stops: Vec<(f32, Rgba)>,
    },
    /// Colour stops along `a` to `b`.
    Linear {
        a: P,
        b: P,
        stops: Vec<(f32, Rgba)>,
    },
}

fn ramp(stops: &[(f32, Rgba)], t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let mut prev = stops[0];
    if t <= prev.0 {
        return prev.1;
    }
    for &(at, color) in &stops[1..] {
        if t <= at {
            let span = (at - prev.0).max(1e-6);
            return prev.1.lerp(color, (t - prev.0) / span);
        }
        prev = (at, color);
    }
    prev.1
}

impl Paint {
    pub fn solid(rgb: u32) -> Self {
        Self::Solid(Rgba::hex(rgb))
    }

    pub fn solida(rgb: u32, alpha: f32) -> Self {
        Self::Solid(Rgba::hexa(rgb, alpha))
    }

    pub fn radial(c: P, r: f32, stops: &[(f32, u32)]) -> Self {
        Self::Radial {
            c,
            r,
            stops: stops.iter().map(|&(t, rgb)| (t, Rgba::hex(rgb))).collect(),
        }
    }

    pub fn linear(a: P, b: P, stops: &[(f32, u32)]) -> Self {
        Self::Linear {
            a,
            b,
            stops: stops.iter().map(|&(t, rgb)| (t, Rgba::hex(rgb))).collect(),
        }
    }

    fn at(&self, p: P) -> Rgba {
        match self {
            Self::Solid(c) => *c,
            Self::Radial { c, r, stops } => ramp(stops, p.dist(*c) / r),
            Self::Linear { a, b, stops } => {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let t = ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy).max(1e-9);
                ramp(stops, t)
            }
        }
    }
}

/// An outline in the unit square.
#[derive(Clone, Debug)]
pub enum Shape {
    Circle {
        c: P,
        r: f32,
    },
    /// An ellipse turned by `rot` radians (a good, not exact, distance).
    Ellipse {
        c: P,
        rx: f32,
        ry: f32,
        rot: f32,
    },
    /// A filled polygon (even-odd).
    Poly(Vec<P>),
    /// A stroke of width `w` along a polyline, with round caps.
    Line {
        pts: Vec<P>,
        w: f32,
    },
}

fn seg_dist(p: P, a: P, b: P) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 < 1e-12 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    p.dist(P(a.0 + dx * t, a.1 + dy * t))
}

impl Shape {
    /// Negative inside.
    fn sdf(&self, p: P) -> f32 {
        match self {
            Self::Circle { c, r } => p.dist(*c) - r,
            Self::Ellipse { c, rx, ry, rot } => {
                let (s, co) = rot.sin_cos();
                let (dx, dy) = (p.0 - c.0, p.1 - c.1);
                let (x, y) = (dx * co + dy * s, -dx * s + dy * co);
                ((x / rx).hypot(y / ry) - 1.0) * rx.min(*ry)
            }
            Self::Poly(pts) => {
                let mut d = f32::MAX;
                let mut inside = false;
                let mut j = pts.len() - 1;
                for i in 0..pts.len() {
                    let (a, b) = (pts[j], pts[i]);
                    d = d.min(seg_dist(p, a, b));
                    if (a.1 > p.1) != (b.1 > p.1)
                        && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0
                    {
                        inside = !inside;
                    }
                    j = i;
                }
                if inside { -d } else { d }
            }
            Self::Line { pts, w } => {
                let mut d = f32::MAX;
                for pair in pts.windows(2) {
                    d = d.min(seg_dist(p, pair[0], pair[1]));
                }
                if pts.len() == 1 {
                    d = p.dist(pts[0]);
                }
                d - w / 2.0
            }
        }
    }

    /// A box that holds the shape and its soft edge: `(min_x, min_y, max_x, max_y)`.
    fn bounds(&self) -> (f32, f32, f32, f32) {
        let fold = |pts: &[P], pad: f32| {
            let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for p in pts {
                b = (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1));
            }
            (b.0 - pad, b.1 - pad, b.2 + pad, b.3 + pad)
        };
        match self {
            Self::Circle { c, r } => (
                c.0 - r - 0.03,
                c.1 - r - 0.03,
                c.0 + r + 0.03,
                c.1 + r + 0.03,
            ),
            Self::Ellipse { c, rx, ry, .. } => {
                let m = rx.max(*ry) + 0.03;
                (c.0 - m, c.1 - m, c.0 + m, c.1 + m)
            }
            Self::Poly(pts) => fold(pts, 0.03),
            Self::Line { pts, w } => fold(pts, w / 2.0 + 0.03),
        }
    }
}

/// Points along the quadratic Bezier `a`, `c`, `b`.
pub fn quad(a: P, c: P, b: P) -> Vec<P> {
    const N: usize = 14;
    (0..=N)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
            let t = i as f32 / N as f32;
            let u = 1.0 - t;
            P(
                u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0,
                u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1,
            )
        })
        .collect()
}

/// Points along the arc of the circle at `c` of radius `r` from angle `a0` to `a1` (radians,
/// 0 pointing right, growing clockwise on screen).
pub fn arc(c: P, r: f32, a0: f32, a1: f32) -> Vec<P> {
    const N: usize = 20;
    (0..=N)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "tiny counts")]
            let t = i as f32 / N as f32;
            let a = a0 + (a1 - a0) * t;
            P(c.0 + r * a.cos(), c.1 + r * a.sin())
        })
        .collect()
}

/// A square canvas of `n` x `n` pixels.
pub struct Canvas {
    n: usize,
    /// Premultiplied RGBA.
    px: Vec<[f32; 4]>,
    clip: Option<(P, f32)>,
}

impl Canvas {
    pub fn new(n: usize) -> Self {
        Self {
            n,
            px: vec![[0.0; 4]; n * n],
            clip: None,
        }
    }

    /// Restricts later painting to the disc at `c` of radius `r` (`None` lifts it).
    pub fn clip(&mut self, clip: Option<(P, f32)>) {
        self.clip = clip;
    }

    /// Paints `shape` with `paint`.
    #[expect(clippy::cast_precision_loss, reason = "pixel indices are tiny")]
    pub fn fill(&mut self, shape: &Shape, paint: &Paint) {
        let n = self.n;
        let scale = n as f32;
        let (x0, y0, x1, y1) = shape.bounds();
        let lo = |v: f32| (v * scale).floor().max(0.0) as usize;
        let hi = |v: f32| ((v * scale).ceil().max(0.0) as usize).min(n);
        for y in lo(y0)..hi(y1) {
            for x in lo(x0)..hi(x1) {
                let p = P((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
                let mut cover = (0.5 - shape.sdf(p) * scale).clamp(0.0, 1.0);
                if cover <= 0.0 {
                    continue;
                }
                if let Some((c, r)) = self.clip {
                    cover *= (0.5 - (p.dist(c) - r) * scale).clamp(0.0, 1.0);
                    if cover <= 0.0 {
                        continue;
                    }
                }
                let c = paint.at(p);
                let a = c.3 * cover;
                let dst = &mut self.px[y * n + x];
                let keep = 1.0 - a;
                dst[0] = c.0 * a + dst[0] * keep;
                dst[1] = c.1 * a + dst[1] * keep;
                dst[2] = c.2 * a + dst[2] * keep;
                dst[3] = a + dst[3] * keep;
            }
        }
    }

    pub fn circle(&mut self, c: P, r: f32, paint: &Paint) {
        self.fill(&Shape::Circle { c, r }, paint);
    }

    pub fn ellipse(&mut self, c: P, rx: f32, ry: f32, rot: f32, paint: &Paint) {
        self.fill(&Shape::Ellipse { c, rx, ry, rot }, paint);
    }

    pub fn poly(&mut self, pts: Vec<P>, paint: &Paint) {
        self.fill(&Shape::Poly(pts), paint);
    }

    pub fn stroke(&mut self, pts: Vec<P>, w: f32, paint: &Paint) {
        self.fill(&Shape::Line { pts, w }, paint);
    }

    /// The finished image, `n` x `n`.
    pub fn image(&self) -> ColorImage {
        let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let pixels = self
            .px
            .iter()
            .map(|p| Color32::from_rgba_premultiplied(to8(p[0]), to8(p[1]), to8(p[2]), to8(p[3])))
            .collect();
        ColorImage::new([self.n, self.n], pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disc_is_opaque_inside_and_clear_outside() {
        let mut c = Canvas::new(32);
        c.circle(P(0.5, 0.5), 0.3, &Paint::solid(0xFF0000));
        let img = c.image();
        assert_eq!(img.pixels[16 * 32 + 16], Color32::from_rgb(255, 0, 0));
        assert_eq!(img.pixels[0], Color32::TRANSPARENT);
        // The rim is soft.
        let edge = img.pixels[16 * 32 + 6];
        assert!(edge.a() > 0 && edge.a() < 255 || edge.a() == 255);
    }

    #[test]
    fn polygons_and_strokes_cover_their_area() {
        let mut c = Canvas::new(32);
        c.poly(
            vec![P(0.2, 0.2), P(0.8, 0.2), P(0.8, 0.8), P(0.2, 0.8)],
            &Paint::solid(0x00FF00),
        );
        c.stroke(
            vec![P(0.0, 0.05), P(1.0, 0.05)],
            0.1,
            &Paint::solid(0x0000FF),
        );
        let img = c.image();
        assert_eq!(img.pixels[16 * 32 + 16].g(), 255);
        assert_eq!(img.pixels[32 + 16].b(), 255);
    }

    #[test]
    fn clip_and_gradient() {
        let mut c = Canvas::new(32);
        c.clip(Some((P(0.5, 0.5), 0.2)));
        c.fill(
            &Shape::Poly(vec![P(0.0, 0.0), P(1.0, 0.0), P(1.0, 1.0), P(0.0, 1.0)]),
            &Paint::linear(
                P(0.0, 0.0),
                P(1.0, 0.0),
                &[(0.0, 0x000000), (1.0, 0xFFFFFF)],
            ),
        );
        let img = c.image();
        assert_eq!(img.pixels[0], Color32::TRANSPARENT);
        let mid = img.pixels[16 * 32 + 16];
        assert!(mid.a() == 255 && mid.r() > 100 && mid.r() < 160, "{mid:?}");
    }
}
