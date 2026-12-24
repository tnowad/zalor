//! How a flattened page looks: colour, grey, or black and white. All three take out the
//! shadows: each pixel is measured against the paper around it.

#![allow(clippy::many_single_char_names, reason = "coordinates and channels")]

use image::{Rgba, RgbaImage, imageops};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Colour,
    Grey,
    BlackWhite,
}

impl Look {
    pub const ALL: [Self; 3] = [Self::Colour, Self::Grey, Self::BlackWhite];

    pub fn key(self) -> &'static str {
        match self {
            Self::Colour => "scan.colour",
            Self::Grey => "scan.grey",
            Self::BlackWhite => "scan.black_white",
        }
    }

    pub fn apply(self, img: &RgbaImage) -> RgbaImage {
        let paper = paper(img);
        let mut out = img.clone();
        let (w, h) = img.dimensions();
        for (x, y, px) in out.enumerate_pixels_mut() {
            let light = sample(&paper, x, y, w, h);
            let [r, g, b, a] = px.0;
            // Paper becomes white, ink darker.
            let level = |v: u8, paper: u8| {
                let flat = u32::from(v) * 255 / u32::from(paper.max(32));
                #[allow(clippy::cast_possible_truncation, reason = "at most 255")]
                let flat = (flat.min(255).saturating_sub(24) * 255 / 215).min(255) as u8;
                flat
            };
            *px = match self {
                Self::Colour => Rgba([
                    level(r, light[0]),
                    level(g, light[1]),
                    level(b, light[2]),
                    a,
                ]),
                Self::Grey | Self::BlackWhite => {
                    let v = level(luma([r, g, b]), luma([light[0], light[1], light[2]]));
                    let v = match self {
                        Self::BlackWhite if v < 185 => 0,
                        Self::BlackWhite => 255,
                        _ => v,
                    };
                    Rgba([v, v, v, a])
                }
            };
        }
        out
    }
}

fn luma([r, g, b]: [u8; 3]) -> u8 {
    #[allow(clippy::cast_possible_truncation, reason = "a weighted mean")]
    let l = ((u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000) as u8;
    l
}

/// A very small picture of the paper's own colour and light: the brightest of each block,
/// smoothed, so that writing does not count.
fn paper(img: &RgbaImage) -> RgbaImage {
    const BLOCKS: u32 = 24;
    let (w, h) = img.dimensions();
    let (bw, bh) = (BLOCKS.min(w.max(1)), BLOCKS.min(h.max(1)));
    let mut small = RgbaImage::new(bw, bh);
    for (bx, by, out) in small.enumerate_pixels_mut() {
        let (x0, x1) = (bx * w / bw, (bx + 1) * w / bw);
        let (y0, y1) = (by * h / bh, (by + 1) * h / bh);
        let mut max = [0_u8; 3];
        for y in y0..y1 {
            for x in x0..x1 {
                let px = img.get_pixel(x, y).0;
                for i in 0..3 {
                    max[i] = max[i].max(px[i]);
                }
            }
        }
        *out = Rgba([max[0], max[1], max[2], 255]);
    }
    imageops::blur(&small, 1.0)
}

/// The paper at pixel `(x, y)` of a `w` by `h` picture, between the four nearest blocks.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the small picture"
)]
fn sample(small: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> [u8; 4] {
    let (bw, bh) = small.dimensions();
    let fx = ((x as f32 + 0.5) * bw as f32 / w as f32 - 0.5).clamp(0.0, (bw - 1) as f32);
    let fy = ((y as f32 + 0.5) * bh as f32 / h as f32 - 0.5).clamp(0.0, (bh - 1) as f32);
    let (x0, y0) = (fx as u32, fy as u32);
    let (x1, y1) = ((x0 + 1).min(bw - 1), (y0 + 1).min(bh - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let [a, b, c, d] =
        [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| small.get_pixel(x, y).0);
    std::array::from_fn(|i| {
        let top = f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * tx;
        let bottom = f32::from(c[i]) + (f32::from(d[i]) - f32::from(c[i])) * tx;
        (top + (bottom - top) * ty).round() as u8
    })
}
