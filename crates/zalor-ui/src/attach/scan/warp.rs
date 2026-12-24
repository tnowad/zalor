//! Flattening a page: the four corners in the photo become the corners of a rectangle.

#![allow(clippy::many_single_char_names, reason = "coordinates and channels")]

use image::{Rgba, RgbaImage};

use super::detect::Quad;

/// The long side of a flattened page at most.
const MAX_SIDE: u32 = 2480;

/// The page between `corners` of `img`, seen from straight above. `None` when the corners are so
/// placed that there is no page (three in a line, two together).
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "picture sizes are small"
)]
pub fn flatten(img: &RgbaImage, corners: &Quad) -> Option<RgbaImage> {
    let (w, h) = img.dimensions();
    if w < 2 || h < 2 {
        return None;
    }
    let p = corners.map(|(x, y)| (x * (w - 1) as f32, y * (h - 1) as f32));
    let length = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1);
    let mut wide = length(p[0], p[1]).max(length(p[3], p[2]));
    let mut tall = length(p[0], p[3]).max(length(p[1], p[2]));
    if wide < 8.0 || tall < 8.0 {
        return None;
    }
    let shrink = (MAX_SIDE as f32 / wide.max(tall)).min(1.0);
    wide *= shrink;
    tall *= shrink;
    let (ow, oh) = (wide.round() as u32 + 1, tall.round() as u32 + 1);
    let m = homography(&p)?;
    Some(RgbaImage::from_fn(ow, oh, |x, y| {
        let u = f64::from(x) / f64::from(ow - 1);
        let v = f64::from(y) / f64::from(oh - 1);
        let d = m[6] * u + m[7] * v + 1.0;
        let sx = (m[0] * u + m[1] * v + m[2]) / d;
        let sy = (m[3] * u + m[4] * v + m[5]) / d;
        sample(img, sx as f32, sy as f32)
    }))
}

/// The projective map from the unit square to `p` (clockwise from the top left), as the first
/// eight numbers of its matrix.
fn homography(p: &[(f32, f32); 4]) -> Option<[f64; 8]> {
    let square = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
    let mut rows = [[0.0_f64; 9]; 8];
    for (i, ((u, v), (x, y))) in square.into_iter().zip(p).enumerate() {
        let (x, y) = (f64::from(*x), f64::from(*y));
        rows[2 * i] = [u, v, 1.0, 0.0, 0.0, 0.0, -u * x, -v * x, x];
        rows[2 * i + 1] = [0.0, 0.0, 0.0, u, v, 1.0, -u * y, -v * y, y];
    }
    // Gaussian elimination with partial pivoting.
    for col in 0..8 {
        let pivot = (col..8).max_by(|&a, &b| rows[a][col].abs().total_cmp(&rows[b][col].abs()))?;
        if rows[pivot][col].abs() < 1e-9 {
            return None;
        }
        rows.swap(col, pivot);
        let top = rows[col];
        for (i, row) in rows.iter_mut().enumerate() {
            if i != col {
                let f = row[col] / top[col];
                for (cell, t) in row.iter_mut().zip(top) {
                    *cell -= f * t;
                }
            }
        }
    }
    Some(std::array::from_fn(|i| rows[i][8] / rows[i][i]))
}

/// The colour at `(x, y)`, between the four nearest pixels.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the picture"
)]
fn sample(img: &RgbaImage, x: f32, y: f32) -> Rgba<u8> {
    let (w, h) = img.dimensions();
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let [a, b, c, d] = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| img.get_pixel(x, y).0);
    Rgba(std::array::from_fn(|i| {
        let top = f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * fx;
        let bottom = f32::from(c[i]) + (f32::from(d[i]) - f32::from(c[i])) * fx;
        (top + (bottom - top) * fy).round() as u8
    }))
}
