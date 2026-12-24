//! The picture work of a sticker being made: cropping, removing a background by colour or by
//! hand, a white outline and the PNG that is kept. Plain pixel rules, no model of any kind.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    reason = "pixel coordinates of a picture at most a few hundred wide"
)]

use std::io::Cursor;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage, imageops};
use zalor_model::my_stickers::MAX_OWN_BYTES;

/// The longer side of the picture being worked on.
pub const WORK_SIDE: u32 = 512;
/// The longer side of the sticker that is kept, its outline included.
pub const OUT_SIDE: u32 = 384;
/// Fainter than this is nothing.
const FAINT: u8 = 8;

/// The picture to work on.
pub fn working(image: &DynamicImage) -> RgbaImage {
    if image.width() > WORK_SIDE || image.height() > WORK_SIDE {
        image.thumbnail(WORK_SIDE, WORK_SIDE).to_rgba8()
    } else {
        image.to_rgba8()
    }
}

fn near(a: Rgba<u8>, b: Rgba<u8>, tolerance: u8) -> bool {
    (0..3).all(|i| a[i].abs_diff(b[i]) <= tolerance)
}

/// Clears the area around `at` whose colour is within `tolerance` of the one pressed. Returns
/// whether anything changed.
pub fn remove_colour(image: &mut RgbaImage, at: (u32, u32), tolerance: u8) -> bool {
    let (w, h) = image.dimensions();
    if at.0 >= w || at.1 >= h {
        return false;
    }
    let seed = *image.get_pixel(at.0, at.1);
    if seed[3] == 0 {
        return false;
    }
    let mut visited = vec![false; (w * h) as usize];
    let mut stack = vec![at];
    visited[(at.1 * w + at.0) as usize] = true;
    while let Some((x, y)) = stack.pop() {
        image.get_pixel_mut(x, y)[3] = 0;
        let next = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in next {
            if nx >= w || ny >= h || std::mem::replace(&mut visited[(ny * w + nx) as usize], true) {
                continue;
            }
            let p = *image.get_pixel(nx, ny);
            if p[3] > 0 && near(p, seed, tolerance) {
                stack.push((nx, ny));
            }
        }
    }
    true
}

/// Clears what is within `radius` of the line from `from` to `to`. Returns whether anything
/// changed.
pub fn erase(image: &mut RgbaImage, from: (f32, f32), to: (f32, f32), radius: f32) -> bool {
    let (w, h) = image.dimensions();
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length2 = dx * dx + dy * dy;
    let low = |a: f32, b: f32| (a.min(b) - radius).floor().max(0.0) as u32;
    let high = |a: f32, b: f32, side: u32| ((a.max(b) + radius).ceil().max(0.0) as u32).min(side);
    let mut changed = false;
    for y in low(from.1, to.1)..high(from.1, to.1, h) {
        for x in low(from.0, to.0)..high(from.0, to.0, w) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let along = if length2 > 0.0 {
                (((px - from.0) * dx + (py - from.1) * dy) / length2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (ex, ey) = (px - from.0 - along * dx, py - from.1 - along * dy);
            if ex * ex + ey * ey <= radius * radius {
                let p = image.get_pixel_mut(x, y);
                changed |= p[3] != 0;
                p[3] = 0;
            }
        }
    }
    changed
}

/// A part of a picture, as fractions of its sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        }
    }
}

impl Crop {
    /// The box between two corners, as fractions.
    pub fn between(a: (f32, f32), b: (f32, f32)) -> Self {
        let f = |v: f32| v.clamp(0.0, 1.0);
        Self {
            left: f(a.0.min(b.0)),
            top: f(a.1.min(b.1)),
            right: f(a.0.max(b.0)),
            bottom: f(a.1.max(b.1)),
        }
    }

    /// Whether the box is large enough to be meant (a press without a drag is not).
    pub fn usable(self) -> bool {
        self.right - self.left > 0.03 && self.bottom - self.top > 0.03
    }

    fn pixels(self, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let x = ((self.left * w as f32).round() as u32).min(w.saturating_sub(1));
        let y = ((self.top * h as f32).round() as u32).min(h.saturating_sub(1));
        let right = ((self.right * w as f32).round() as u32).clamp(x + 1, w.max(x + 1));
        let bottom = ((self.bottom * h as f32).round() as u32).clamp(y + 1, h.max(y + 1));
        (x, y, right - x, bottom - y)
    }
}

/// The smallest box holding everything that can be seen.
fn seen_bounds(image: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for (x, y, p) in image.enumerate_pixels() {
        if p[3] > FAINT {
            let b = found.get_or_insert((x, y, x, y));
            *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
        }
    }
    found.map(|(l, t, r, b)| (l, t, r - l + 1, b - t + 1))
}

/// The distance of every pixel from the nearest solid one, in thirds of a pixel (a 3-4
/// chamfer: two passes).
fn distances(image: &RgbaImage) -> Vec<u32> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let mut d: Vec<u32> = image
        .pixels()
        .map(|p| if p[3] >= 128 { 0 } else { u32::MAX / 2 })
        .collect();
    let relax = |d: &mut Vec<u32>, x: usize, y: usize, forward: bool| {
        let step: [(isize, isize, u32); 4] = [(-1, 0, 3), (0, -1, 3), (-1, -1, 4), (1, -1, 4)];
        let sign = if forward { 1 } else { -1 };
        for (dx, dy, cost) in step {
            let (nx, ny) = (x as isize + dx * sign, y as isize + dy * sign);
            if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                let through = d[ny as usize * w + nx as usize] + cost;
                let here = &mut d[y * w + x];
                *here = (*here).min(through);
            }
        }
    };
    for y in 0..h {
        for x in 0..w {
            relax(&mut d, x, y, true);
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            relax(&mut d, x, y, false);
        }
    }
    d
}

/// The outline's width for a sticker `side` wide.
fn outline_width(side: u32) -> u32 {
    (side / 40).max(2)
}

/// Puts a white edge `width` pixels wide around what can be seen, which must have that much
/// room around it.
fn outline(image: &mut RgbaImage, width: u32) {
    let d = distances(image);
    for (p, d) in image.pixels_mut().zip(d) {
        // How much of the white edge covers this pixel: one pixel of fade at its outside.
        let edge = (width as f32 + 1.0 - d as f32 / 3.0).clamp(0.0, 1.0);
        if edge <= 0.0 {
            continue;
        }
        let top = f32::from(p[3]) / 255.0;
        let alpha = top + edge * (1.0 - top);
        for i in 0..3 {
            let mixed = (f32::from(p[i]) * top + 255.0 * edge * (1.0 - top)) / alpha;
            p[i] = mixed.round() as u8;
        }
        p[3] = (alpha * 255.0).round() as u8;
    }
}

/// The sticker: the cropped part, trimmed to what can be seen, fitted to `side` and outlined.
/// `None` when nothing can be seen.
pub fn render(image: &RgbaImage, crop: Crop, outlined: bool, side: u32) -> Option<RgbaImage> {
    let (x, y, w, h) = crop.pixels(image.width(), image.height());
    let part = imageops::crop_imm(image, x, y, w, h).to_image();
    let (x, y, w, h) = seen_bounds(&part)?;
    let part = imageops::crop_imm(&part, x, y, w, h).to_image();
    let edge = if outlined { outline_width(side) } else { 0 };
    let room = side.saturating_sub(2 * (edge + 1)).max(1);
    let part = if w > room || h > room {
        DynamicImage::ImageRgba8(part)
            .resize(room, room, imageops::FilterType::Triangle)
            .to_rgba8()
    } else {
        part
    };
    if edge == 0 {
        return Some(part);
    }
    let pad = edge + 1;
    let mut framed = RgbaImage::new(part.width() + 2 * pad, part.height() + 2 * pad);
    imageops::replace(&mut framed, &part, i64::from(pad), i64::from(pad));
    outline(&mut framed, edge);
    Some(framed)
}

/// The PNG that is kept, small enough to keep, and its size.
pub fn encode(image: &RgbaImage, crop: Crop, outlined: bool) -> Option<(Vec<u8>, u32, u32)> {
    let mut side = OUT_SIDE;
    while side >= 64 {
        let picture = render(image, crop, outlined, side)?;
        let mut out = Vec::new();
        picture
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .ok()?;
        if out.len() <= MAX_OWN_BYTES {
            return Some((out, picture.width(), picture.height()));
        }
        side = side * 3 / 4;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba<u8> = Rgba([200, 0, 0, 255]);
    const WHITE: Rgba<u8> = Rgba([250, 250, 250, 255]);

    /// A red square in the middle of a white 40 x 40 picture.
    fn square() -> RgbaImage {
        RgbaImage::from_fn(40, 40, |x, y| {
            if (10..30).contains(&x) && (10..30).contains(&y) {
                RED
            } else {
                WHITE
            }
        })
    }

    #[test]
    fn removing_a_colour_takes_the_connected_area_only() {
        let mut image = square();
        image.put_pixel(20, 20, WHITE);
        assert!(remove_colour(&mut image, (0, 0), 16));
        assert_eq!(image.get_pixel(39, 39)[3], 0);
        assert_eq!(image.get_pixel(15, 15)[3], 255);
        assert_eq!(image.get_pixel(20, 20)[3], 255, "cut off by the square");
        assert!(!remove_colour(&mut image, (0, 0), 16), "already clear");
        assert!(!remove_colour(&mut image, (90, 0), 16));
    }

    #[test]
    fn a_wider_range_takes_near_colours_too() {
        let mut image = square();
        remove_colour(&mut image, (0, 0), 255);
        assert!(image.pixels().all(|p| p[3] == 0));
        assert!(render(&image, Crop::default(), true, 100).is_none());
    }

    #[test]
    fn erasing_follows_the_line() {
        let mut image = square();
        assert!(erase(&mut image, (0.0, 20.0), (40.0, 20.0), 3.0));
        assert_eq!(image.get_pixel(5, 20)[3], 0);
        assert_eq!(image.get_pixel(35, 19)[3], 0);
        assert_eq!(image.get_pixel(20, 10)[3], 255);
        assert!(!erase(&mut image, (0.0, 20.0), (40.0, 20.0), 3.0));
    }

    #[test]
    fn a_sticker_is_trimmed_fitted_and_outlined() {
        let mut image = square();
        remove_colour(&mut image, (0, 0), 16);
        let plain = render(&image, Crop::default(), false, 100).unwrap();
        assert_eq!(plain.dimensions(), (20, 20));
        let edged = render(&image, Crop::default(), true, 100).unwrap();
        // 2 wide at this side, and one pixel of fade.
        assert_eq!(edged.dimensions(), (26, 26));
        assert_eq!(*edged.get_pixel(13, 13), RED);
        assert_eq!(*edged.get_pixel(2, 13), Rgba([255, 255, 255, 255]));
        assert_eq!(edged.get_pixel(0, 0)[3], 0);
        let small = render(&image, Crop::default(), false, 12).unwrap();
        assert!(small.width() <= 10);
    }

    #[test]
    fn a_crop_keeps_the_box_dragged_either_way() {
        let c = Crop::between((0.75, 0.75), (0.25, 0.25));
        assert!(c.usable());
        let out = render(&square(), c, false, 100).unwrap();
        assert_eq!(out.dimensions(), (20, 20));
        assert!(!Crop::between((0.5, 0.5), (0.5, 0.9)).usable());
        assert_eq!(Crop::between((-1.0, 2.0), (2.0, -1.0)), Crop::default());
    }

    #[test]
    fn what_is_kept_is_a_png_within_the_limit() {
        // Noise does not compress: the sticker is made smaller until it fits.
        let mut seed = 1u32;
        let noise = RgbaImage::from_fn(WORK_SIDE, WORK_SIDE, |_, _| {
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            };
            Rgba([next(), next(), next(), 255])
        });
        let (png, w, h) = encode(&noise, Crop::default(), true).unwrap();
        assert!(png.len() <= MAX_OWN_BYTES);
        assert!(w <= OUT_SIDE && h <= OUT_SIDE);
        assert!(png.starts_with(b"\x89PNG"));
    }
}
