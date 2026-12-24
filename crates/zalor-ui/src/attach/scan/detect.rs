//! Finding a sheet of paper in a photo: edges on a small copy, a Hough transform for the straight
//! lines, then the four-sided figure whose sides lie best on edges. No model and no C library.

#![allow(clippy::many_single_char_names, reason = "coordinates and channels")]

use image::{GrayImage, RgbaImage, imageops};

/// A corner as fractions of the picture's width and height.
pub type Corner = (f32, f32);

/// The corners of a page: top left, top right, bottom right, bottom left.
pub type Quad = [Corner; 4];

/// The long side of the copy the search runs on.
const WORK: u32 = 360;
/// Lines of each direction that are tried.
const LINES: usize = 10;
const ANGLES: usize = 180;
/// A sheet smaller than this part of the picture is not taken for the page.
const MIN_AREA: f32 = 0.12;

/// The whole picture, a little inside its border: what the user drags when nothing is found.
pub const INSET: Quad = [(0.04, 0.04), (0.96, 0.04), (0.96, 0.96), (0.04, 0.96)];

/// The page in `img`, if one stands out.
pub fn find_corners(img: &RgbaImage) -> Option<Quad> {
    let (w, h) = img.dimensions();
    if w < 16 || h < 16 {
        return None;
    }
    let long = w.max(h).min(WORK);
    let (sw, sh) = ((w * long / w.max(h)).max(16), (h * long / w.max(h)).max(16));
    let gray = imageops::grayscale(&imageops::thumbnail(img, sw, sh));
    let edges = edges(&imageops::blur(&gray, 1.2));
    let lines = hough(&edges);
    let quad = best_quad(&edges, &lines)?;
    #[allow(clippy::cast_precision_loss, reason = "a small picture")]
    Some(quad.map(|(x, y)| {
        (
            (x / (sw - 1) as f32).clamp(0.0, 1.0),
            (y / (sh - 1) as f32).clamp(0.0, 1.0),
        )
    }))
}

/// A black and white edge map.
struct Edges {
    w: usize,
    h: usize,
    on: Vec<bool>,
    /// The direction of the gradient at each edge pixel, in whole degrees from 0 to 179.
    angle: Vec<u8>,
}

impl Edges {
    /// Whether there is an edge at `(x, y)` or next to it.
    fn near(&self, x: f32, y: f32) -> bool {
        #[allow(clippy::cast_possible_truncation, reason = "a small picture")]
        let (x, y) = (x.round() as isize, y.round() as isize);
        (-2..=2).any(|dy| {
            (-2..=2).any(|dx| {
                let (x, y) = (x + dx, y + dy);
                usize::try_from(x)
                    .ok()
                    .zip(usize::try_from(y).ok())
                    .is_some_and(|(x, y)| x < self.w && y < self.h && self.on[y * self.w + x])
            })
        })
    }
}

/// Sobel gradients, thinned across the edge, with the strongest kept and their weaker neighbours.
fn edges(gray: &GrayImage) -> Edges {
    let (w, h) = (gray.width() as usize, gray.height() as usize);
    let raw = gray.as_raw();
    let at = |x: usize, y: usize| i32::from(raw[y * w + x]);
    let mut mag = vec![0_u32; w * h];
    let mut angle = vec![0_u8; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let gx = at(x + 1, y - 1) + 2 * at(x + 1, y) + at(x + 1, y + 1)
                - at(x - 1, y - 1)
                - 2 * at(x - 1, y)
                - at(x - 1, y + 1);
            let gy = at(x - 1, y + 1) + 2 * at(x, y + 1) + at(x + 1, y + 1)
                - at(x - 1, y - 1)
                - 2 * at(x, y - 1)
                - at(x + 1, y - 1);
            mag[y * w + x] = gx.unsigned_abs() + gy.unsigned_abs();
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "an angle from 0 to 179"
            )]
            let degrees = (gy as f32).atan2(gx as f32).to_degrees().rem_euclid(180.0) as u8;
            angle[y * w + x] = degrees;
        }
    }
    // The threshold follows the picture: the strongest few percent, but never faint noise.
    let mut sorted: Vec<u32> = mag.iter().copied().filter(|m| *m > 0).collect();
    sorted.sort_unstable();
    let high = sorted
        .get(sorted.len() * 90 / 100)
        .copied()
        .unwrap_or(0)
        .clamp(60, 240);
    let low = high / 2;
    let mut thin = vec![0_u32; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let (dx, dy): (isize, isize) = match angle[i] {
                23..68 => (1, 1),
                68..113 => (0, 1),
                113..158 => (-1, 1),
                _ => (1, 0),
            };
            let step = dy * w.cast_signed() + dx;
            let a = mag[i.wrapping_add_signed(step)];
            let b = mag[i.wrapping_add_signed(-step)];
            if mag[i] >= low && mag[i] >= a && mag[i] >= b {
                thin[i] = mag[i];
            }
        }
    }
    let mut on = vec![false; w * h];
    let mut stack: Vec<usize> = (0..w * h).filter(|&i| thin[i] >= high).collect();
    for &i in &stack {
        on[i] = true;
    }
    while let Some(i) = stack.pop() {
        for step in [1, w - 1, w, w + 1] {
            for j in [i.checked_sub(step), Some(i + step)].into_iter().flatten() {
                if j < w * h && !on[j] && thin[j] > 0 {
                    on[j] = true;
                    stack.push(j);
                }
            }
        }
    }
    Edges { w, h, on, angle }
}

/// A straight line: `x * cos(theta) + y * sin(theta) = rho`.
#[derive(Clone, Copy, Debug)]
struct Line {
    cos: f32,
    sin: f32,
    rho: f32,
    /// Nearer to horizontal than to vertical.
    horizontal: bool,
}

/// The strongest lines of each direction, at most [`LINES`] of each.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a small picture"
)]
fn hough(edges: &Edges) -> Vec<Line> {
    let diag = ((edges.w * edges.w + edges.h * edges.h) as f32)
        .sqrt()
        .ceil() as usize;
    let rhos = 2 * diag + 1;
    let mut votes = vec![0_u32; ANGLES * rhos];
    let trig: Vec<(f32, f32)> = (0..ANGLES)
        .map(|t| {
            let (s, c) = (t as f32).to_radians().sin_cos();
            (c, s)
        })
        .collect();
    for y in 0..edges.h {
        for x in 0..edges.w {
            let i = y * edges.w + x;
            if !edges.on[i] {
                continue;
            }
            // Only the angles near the edge's own direction.
            let around = usize::from(edges.angle[i]) + ANGLES;
            for t in around - 8..=around + 8 {
                let t = t % ANGLES;
                let (c, s) = trig[t];
                let rho = (x as f32 * c + y as f32 * s).round() as isize + diag.cast_signed();
                if let Ok(rho) = usize::try_from(rho)
                    && rho < rhos
                {
                    votes[t * rhos + rho] += 1;
                }
            }
        }
    }
    let least = (edges.w.min(edges.h) / 6) as u32;
    let mut peaks: Vec<(u32, usize, usize)> = (0..ANGLES)
        .flat_map(|t| (0..rhos).map(move |r| (t, r)))
        .filter_map(|(t, r)| {
            let v = votes[t * rhos + r];
            (v >= least).then_some((v, t, r))
        })
        .collect();
    peaks.sort_unstable_by(|a, b| b.cmp(a));
    let mut lines: Vec<Line> = Vec::new();
    let mut counts = [0_usize; 2];
    for (_, t, r) in peaks {
        let (cos, sin) = trig[t];
        let rho = r as f32 - diag as f32;
        // The same line again, seen a few degrees or pixels off.
        let same = lines.iter().any(|l| {
            let dot = l.cos * cos + l.sin * sin;
            dot.abs() > 0.97 && (l.rho - rho * dot.signum()).abs() < 12.0
        });
        if same {
            continue;
        }
        let horizontal = sin.abs() >= cos.abs();
        let count = &mut counts[usize::from(horizontal)];
        if *count < LINES {
            *count += 1;
            lines.push(Line {
                cos,
                sin,
                rho,
                horizontal,
            });
        }
        if counts == [LINES, LINES] {
            break;
        }
    }
    lines
}

fn meet(a: Line, b: Line) -> Option<(f32, f32)> {
    let det = a.cos * b.sin - a.sin * b.cos;
    (det.abs() > 0.3).then(|| {
        (
            (a.rho * b.sin - b.rho * a.sin) / det,
            (a.cos * b.rho - b.cos * a.rho) / det,
        )
    })
}

/// The area of a convex four-sided figure going clockwise, `None` for anything else.
fn area(q: &[(f32, f32); 4]) -> Option<f32> {
    let mut twice = 0.0;
    for i in 0..4 {
        let (a, b, c) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        let turn = (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0);
        if turn <= 0.0 {
            return None;
        }
        twice += a.0 * b.1 - b.0 * a.1;
    }
    Some(twice / 2.0)
}

/// The part of the side from `a` to `b` that lies on edges.
#[allow(clippy::cast_precision_loss, reason = "a few dozen samples")]
fn support(edges: &Edges, a: (f32, f32), b: (f32, f32)) -> f32 {
    const SAMPLES: usize = 48;
    let hits = (1..SAMPLES)
        .filter(|&i| {
            let f = i as f32 / SAMPLES as f32;
            edges.near(a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
        })
        .count();
    hits as f32 / (SAMPLES - 1) as f32
}

#[allow(clippy::cast_precision_loss, reason = "a small picture")]
fn best_quad(edges: &Edges, lines: &[Line]) -> Option<[(f32, f32); 4]> {
    let (w, h) = (edges.w as f32, edges.h as f32);
    let horizontal: Vec<Line> = lines.iter().copied().filter(|l| l.horizontal).collect();
    let vertical: Vec<Line> = lines.iter().copied().filter(|l| !l.horizontal).collect();
    // Where a line crosses the middle of the picture, to tell top from bottom and left from
    // right.
    let y_mid = |l: &Line| (l.rho - l.cos * w / 2.0) / l.sin;
    let x_mid = |l: &Line| (l.rho - l.sin * h / 2.0) / l.cos;
    let inside = |p: (f32, f32)| p.0 > -6.0 && p.1 > -6.0 && p.0 < w + 5.0 && p.1 < h + 5.0;
    let mut best: Option<(f32, [(f32, f32); 4])> = None;
    for top in &horizontal {
        for bottom in horizontal
            .iter()
            .filter(|b| y_mid(b) > y_mid(top) + h / 5.0)
        {
            for left in &vertical {
                for right in vertical.iter().filter(|r| x_mid(r) > x_mid(left) + w / 5.0) {
                    let (Some(a), Some(b), Some(c), Some(d)) = (
                        meet(*top, *left),
                        meet(*top, *right),
                        meet(*bottom, *right),
                        meet(*bottom, *left),
                    ) else {
                        continue;
                    };
                    let q = [a, b, c, d];
                    if !q.iter().all(|p| inside(*p)) {
                        continue;
                    }
                    let Some(part) = area(&q).map(|a| a / (w * h)).filter(|p| *p >= MIN_AREA)
                    else {
                        continue;
                    };
                    let sides = [0, 1, 2, 3].map(|i| support(edges, q[i], q[(i + 1) % 4]));
                    // Every side must be seen; a big sheet beats a box printed on it.
                    let least = sides.iter().copied().fold(1.0, f32::min);
                    if least < 0.35 {
                        continue;
                    }
                    let mean = sides.iter().sum::<f32>() / 4.0;
                    let score = mean * mean * (0.3 + part);
                    if best.is_none_or(|(s, _)| score > s) {
                        best = Some((score, q));
                    }
                }
            }
        }
    }
    best.map(|(_, q)| q)
}
