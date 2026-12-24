//! The pixel operations of the photo editor ([`super::editor`]): rotate, flip, mosaic, colour
//! filters and typed text.

use egui::{Color32, Context, FontId};
use image::{Rgba, RgbaImage, imageops};

use super::annotate::Point;
use super::capture::PixelRect;

/// Largest side of the picture being edited: the HD upload box, so nothing sendable is lost.
pub const WORK_MAX: u32 = 4096;

/// A still-photo filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Gray,
    Sepia,
    Brighter,
    Contrast,
    Warm,
    Cool,
}

impl Filter {
    pub const ALL: [Self; 6] = [
        Self::Gray,
        Self::Sepia,
        Self::Brighter,
        Self::Contrast,
        Self::Warm,
        Self::Cool,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Gray => "editor.filter_gray",
            Self::Sepia => "editor.filter_sepia",
            Self::Brighter => "editor.filter_brighter",
            Self::Contrast => "editor.filter_contrast",
            Self::Warm => "editor.filter_warm",
            Self::Cool => "editor.filter_cool",
        }
    }

    fn pixel(self, [r, g, b]: [f32; 3]) -> [f32; 3] {
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        match self {
            Self::Gray => [luma; 3],
            Self::Sepia => [luma * 1.07 + 18.0, luma * 0.98 + 8.0, luma * 0.82],
            Self::Brighter => [r * 1.08 + 12.0, g * 1.08 + 12.0, b * 1.08 + 12.0],
            Self::Contrast => [r, g, b].map(|c| (c - 128.0) * 1.25 + 128.0),
            Self::Warm => [r * 1.08 + 6.0, g * 1.02, b * 0.9],
            Self::Cool => [r * 0.9, g * 1.01, b * 1.08 + 6.0],
        }
    }

    /// `img` with the filter applied; alpha is kept.
    pub fn apply(self, img: &RgbaImage) -> RgbaImage {
        let mut out = img.clone();
        for p in out.pixels_mut() {
            let [r, g, b, a] = p.0;
            let rgb = self.pixel([f32::from(r), f32::from(g), f32::from(b)]);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to 0..=255 first"
            )]
            let [r, g, b] = rgb.map(|c| c.clamp(0.0, 255.0).round() as u8);
            p.0 = [r, g, b, a];
        }
        out
    }
}

/// `img` shrunk (never enlarged) to the editor's working size.
pub fn working_copy(img: RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    if w.max(h) <= WORK_MAX {
        return img;
    }
    image::DynamicImage::ImageRgba8(img)
        .resize(WORK_MAX, WORK_MAX, imageops::FilterType::Triangle)
        .into_rgba8()
}

/// Decodes a picked photo, upright (EXIF) and at the working size.
pub fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    use image::ImageDecoder as _;
    let mut decoder = crate::picture::decoder_within(bytes, crate::picture::OWN).map_err(|e| {
        match e {
            crate::picture::Error::TooLarge { width, height } => crate::i18n::tf(
                "editor.too_large",
                &[("size", &format!("{width} x {height}"))],
            ),
            crate::picture::Error::Bad(e) => e.to_string(),
        }
    })?;
    let orientation = decoder.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    // Smaller first, so that a second copy at the full size is never made.
    if img.width().max(img.height()) > 2 * WORK_MAX {
        img = img.thumbnail(2 * WORK_MAX, 2 * WORK_MAX);
    }
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(working_copy(img.into_rgba8()))
}

/// The part of `img` in `rect`.
pub fn crop(img: &RgbaImage, r: PixelRect) -> RgbaImage {
    imageops::crop_imm(img, r.x, r.y, r.width, r.height).to_image()
}

/// Turns the part of `img` in `rect` into a mosaic (for hiding faces or numbers).
pub fn pixelate(img: &RgbaImage, r: PixelRect) -> RgbaImage {
    let mut out = img.clone();
    // Coarse enough that text under it cannot be read back at any selection size.
    let block = (img.width().max(img.height()) / 60).max(8);
    let (right, bottom) = (
        (r.x + r.width).min(img.width()),
        (r.y + r.height).min(img.height()),
    );
    for y0 in (r.y..bottom).step_by(block as usize) {
        for x0 in (r.x..right).step_by(block as usize) {
            let (x1, y1) = ((x0 + block).min(right), (y0 + block).min(bottom));
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    for (s, c) in sum.iter_mut().zip(img.get_pixel(x, y).0) {
                        *s += u64::from(c);
                    }
                }
            }
            let n = u64::from((x1 - x0) * (y1 - y0)).max(1);
            let average = Rgba(sum.map(|s| u8::try_from(s / n).unwrap_or(u8::MAX)));
            for y in y0..y1 {
                for x in x0..x1 {
                    out.put_pixel(x, y, average);
                }
            }
        }
    }
    out
}

/// The text height used on a picture of this size, in image pixels.
pub fn text_height(width: u32, height: u32) -> u32 {
    (width.min(height) / 14).clamp(12, 160)
}

/// Paints `text` in `color` on `img`, its top left corner at `at`, with the UI's own fonts
/// (colour emoji keep their colours).
pub fn draw_text(ctx: &Context, img: &mut RgbaImage, text: &str, at: Point, color: Color32) {
    let (width, height) = img.dimensions();
    let ppp = ctx.pixels_per_point();
    #[expect(clippy::cast_precision_loss, reason = "picture sizes are small")]
    let (size, origin) = (
        text_height(width, height) as f32 / ppp,
        (at.0 * width as f32, at.1 * height as f32),
    );
    let (galley, atlas) = ctx.fonts_mut(|f| {
        let galley = f.layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
        (galley, f.image())
    });
    for row in &galley.rows {
        for glyph in &row.row.glyphs {
            let uv = glyph.uv_rect;
            let corner = row.pos.to_vec2() + glyph.pos.to_vec2() + uv.offset;
            #[expect(clippy::cast_possible_truncation, reason = "inside the picture")]
            let (left, top) = (
                (origin.0 + corner.x * ppp).round() as i64,
                (origin.1 + corner.y * ppp).round() as i64,
            );
            for v in uv.min[1]..uv.max[1] {
                for u in uv.min[0]..uv.max[0] {
                    let index = usize::from(v) * atlas.size[0] + usize::from(u);
                    let Some(texel) = atlas.pixels.get(index) else {
                        continue;
                    };
                    let (x, y) = (
                        left + i64::from(u - uv.min[0]),
                        top + i64::from(v - uv.min[1]),
                    );
                    let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
                        continue;
                    };
                    if x < width && y < height {
                        let src = if glyph.is_color {
                            *texel
                        } else {
                            tint(color, texel.a())
                        };
                        blend(img.get_pixel_mut(x, y), src);
                    }
                }
            }
        }
    }
}

/// `color` at `coverage`, premultiplied.
fn tint(color: Color32, coverage: u8) -> Color32 {
    let scale = |c: u8| u8::try_from(u16::from(c) * u16::from(coverage) / 255).unwrap_or(u8::MAX);
    Color32::from_rgba_premultiplied(
        scale(color.r()),
        scale(color.g()),
        scale(color.b()),
        coverage,
    )
}

/// Premultiplied `src` over the straight-alpha `dst`.
fn blend(dst: &mut Rgba<u8>, src: Color32) {
    let keep = 255 - u16::from(src.a());
    let [r, g, b, a] = dst.0;
    let over =
        |s: u8, d: u8| u8::try_from(u16::from(s) + u16::from(d) * keep / 255).unwrap_or(u8::MAX);
    dst.0 = [
        over(src.r(), r),
        over(src.g(), g),
        over(src.b(), b),
        over(src.a(), a),
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = if (x + y) % 2 == 0 { 255 } else { 0 };
            Rgba([v, v, v, 255])
        })
    }

    #[test]
    fn a_mosaic_covers_only_the_selection() {
        let img = checker(64, 64);
        let out = pixelate(
            &img,
            PixelRect {
                x: 0,
                y: 0,
                width: 32,
                height: 32,
            },
        );
        assert_eq!(out.get_pixel(0, 0), out.get_pixel(1, 0));
        assert!(out.get_pixel(0, 0).0[0].abs_diff(127) <= 1);
        assert_eq!(out.get_pixel(40, 40), img.get_pixel(40, 40));
    }

    #[test]
    fn filters_keep_alpha_and_gray_has_one_channel() {
        let img = RgbaImage::from_pixel(2, 2, Rgba([200, 100, 50, 77]));
        for f in Filter::ALL {
            assert_eq!(f.apply(&img).get_pixel(0, 0).0[3], 77, "{f:?}");
        }
        let [r, g, b, _] = Filter::Gray.apply(&img).get_pixel(0, 0).0;
        assert!(r == g && g == b);
    }

    #[test]
    fn big_pictures_are_shrunk_to_the_working_size_and_decoded() {
        assert_eq!(
            working_copy(RgbaImage::new(8192, 1024)).dimensions(),
            (4096, 512)
        );
        let mut png = Vec::new();
        checker(5, 3)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode(&png).unwrap().dimensions(), (5, 3));
        assert!(decode(b"nope").is_err());
    }

    #[test]
    fn text_is_painted_at_its_place() {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut img = RgbaImage::from_pixel(400, 200, Rgba([0, 0, 0, 255]));
            draw_text(ui.ctx(), &mut img, "MM", (0.5, 0.25), Color32::RED);
            let lit: Vec<(u32, u32)> = img
                .enumerate_pixels()
                .filter(|(_, _, p)| p.0[0] > 128)
                .map(|(x, y, _)| (x, y))
                .collect();
            assert!(!lit.is_empty());
            assert!(lit.iter().all(|&(x, y)| x >= 195 && (45..100).contains(&y)));
            assert!(img.pixels().all(|p| p.0[1] == 0 && p.0[2] == 0));
        });
        out.textures_delta.clear();
    }
}
