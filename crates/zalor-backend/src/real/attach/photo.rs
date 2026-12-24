//! Photo preparation before upload, as Zalo PC does it (`docs/re/attachments.md` §3):
//! fit into 2560×2560, re-encode as JPEG starting at quality 0.9 and lowering it by ×0.9 until
//! the result is at most 5 MB (at most 100 tries), and drop the metadata (re-encoding does).
//! GIFs keep their pictures (PC sends them as they are, up to 3 MB, outside albums) but lose
//! their comments and XMP.
//!
//! "HD" is Zalo Android's choice: a larger box and size cap ([`HD_MAX_DIMENSION`],
//! [`HD_MAX_BYTES`], the upper ends of its server-tuned `photoHDSize` / `maxHDSize`). It is not
//! PC's paid ORIGINAL mode: the picture is still re-encoded and its metadata dropped.

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageFormat};
use zalo_client::api::upload::{
    PHOTO_MAX_BYTES, PHOTO_MAX_DIMENSION, PHOTO_MAX_INPUT_BYTES, PHOTO_MAX_INPUT_DIMENSION,
    PHOTO_QUALITY_STEP, PHOTO_START_QUALITY,
};

/// The box an HD photo is fitted into (Android `photoHDSize`, 1024..=4096).
pub const HD_MAX_DIMENSION: u32 = 4096;
/// The size cap of an HD photo (Android `maxHDSize`, 5..=10 MB).
pub const HD_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// `maxLoopResize` (PC).
const MAX_QUALITY_STEPS: usize = 100;
/// `maxGifSize` (PC).
pub const GIF_MAX_BYTES: u64 = 3 * 1024 * 1024;

/// A photo ready to upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub data: Vec<u8>,
    pub file_name: String,
    pub width: u32,
    pub height: u32,
    /// A GIF, sent as is and never part of an album.
    pub gif: bool,
}

/// The most pixels of a picture to send: its samples are held whole while it is resized, and an
/// allocation that fails aborts the app, whatever a file of a few bytes claims.
const MAX_INPUT_PIXELS: u64 = 200_000_000;

/// Prepares `bytes` (any format `image` reads) named `name`, at HD size with `hd`.
pub fn prepare(bytes: &[u8], name: &str, hd: bool) -> Result<Prepared, String> {
    if bytes.len() as u64 > PHOTO_MAX_INPUT_BYTES {
        return Err(zalor_ui::i18n::t("err.photo_bytes").to_owned());
    }
    let format = image::guess_format(bytes).ok();
    let mut decoder =
        zalor_ui::picture::decoder_within(bytes, zalor_ui::picture::OWN).map_err(|e| match e {
            zalor_ui::picture::Error::TooLarge { .. } => {
                zalor_ui::i18n::t("err.photo_pixels").to_owned()
            }
            zalor_ui::picture::Error::Bad(e) => e.to_string(),
        })?;
    let orientation = decoder.orientation().ok();
    let (w, h) = decoder.dimensions();
    if w > PHOTO_MAX_INPUT_DIMENSION
        || h > PHOTO_MAX_INPUT_DIMENSION
        || u64::from(w) * u64::from(h) > MAX_INPUT_PIXELS
    {
        return Err(zalor_ui::i18n::t("err.photo_pixels").to_owned());
    }
    if format == Some(ImageFormat::Gif) {
        if bytes.len() as u64 > GIF_MAX_BYTES {
            return Err("GIFs over 3 MB cannot be sent as photos; send it as a file".into());
        }
        // As it is, without its comments and XMP, which may say where it was made.
        let mut data = bytes.to_vec();
        zalor_video::scrub::scrub(&mut data).map_err(|e| e.to_string())?;
        return Ok(Prepared {
            data,
            file_name: name.to_owned(),
            width: w,
            height: h,
            gif: true,
        });
    }
    // `image` 0.25 has no decode-time scaling, so the source is decoded at full size. `fit`
    // drops it as soon as the resized image exists and caps the resize intermediate.
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let (src_w, src_h) = (img.width(), img.height());
    let (max_side, max_bytes) = if hd {
        (HD_MAX_DIMENSION, HD_MAX_BYTES)
    } else {
        (PHOTO_MAX_DIMENSION, PHOTO_MAX_BYTES)
    };
    let img = fit(img, max_side);
    let data = encode_jpeg_under(&img, max_bytes)?;
    log::debug!(
        "photo prepared: {format:?} {} bytes {src_w}x{src_h} {:?} -> jpeg {} bytes {}x{}",
        bytes.len(),
        img.color(),
        data.len(),
        img.width(),
        img.height(),
    );
    Ok(Prepared {
        data,
        file_name: jpeg_name(name),
        width: img.width(),
        height: img.height(),
        gif: false,
    })
}

/// Scales `img` down (never up) to fit in `max`×`max`, keeping the aspect ratio.
pub fn fit(img: DynamicImage, max: u32) -> DynamicImage {
    if img.width() <= max && img.height() <= max {
        return img;
    }
    let (width, height) = fitted_dimensions(img.width(), img.height(), max);
    // A Lanczos3 pass keeps a full-size `Rgba32F` intermediate (16 bytes per pixel of the longer
    // source side) beside the decoded image. Shrink very large sources with a cheap box filter
    // first, so the Lanczos3 pass runs on at most twice the target and that intermediate is
    // bounded by the target, not by the input (a 12000×9000 photo: ~370 MB -> ~160 MB).
    let img = shrink_before_lanczos(img, max);
    img.resize_exact(width, height, image::imageops::FilterType::Lanczos3)
}

/// Takes `img` by value so the full-resolution buffer is dropped on return, before the caller
/// allocates the Lanczos3 intermediate.
fn shrink_before_lanczos(img: DynamicImage, max: u32) -> DynamicImage {
    if img.width() > max.saturating_mul(2) || img.height() > max.saturating_mul(2) {
        img.thumbnail(max.saturating_mul(2), max.saturating_mul(2))
    } else {
        img
    }
}

/// The size [`DynamicImage::resize`] would pick for `w`×`h` inside `max`×`max` (same rounding as
/// the `image` crate's internal `resize_dimensions`), so the two-step resize keeps the exact
/// dimensions of a single pass.
fn fitted_dimensions(w: u32, h: u32, max: u32) -> (u32, u32) {
    let ratio = (f64::from(max) / f64::from(w)).min(f64::from(max) / f64::from(h));
    #[expect(
        clippy::cast_sign_loss,
        reason = "ratio is positive: both sides are at least 1 and max >= 1"
    )]
    let (nw, nh) = (
        (f64::from(w) * ratio).round() as u32,
        (f64::from(h) * ratio).round() as u32,
    );
    (nw.max(1), nh.max(1))
}

/// A zero-copy RGB view of an RGBA image: transparent pixels are flattened onto white.
struct Flattened<'a> {
    rgba: &'a image::RgbaImage,
}

impl GenericImageView for Flattened<'_> {
    type Pixel = image::Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.rgba.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let src = self.rgba.get_pixel(x, y);
        let a = u16::from(src[3]);
        let mut dst = [0u8; 3];
        for c in 0..3 {
            let v = (u16::from(src[c]) * a + 255 * (255 - a)) / 255;
            dst[c] = u8::try_from(v).unwrap_or(u8::MAX);
        }
        image::Rgb(dst)
    }
}

/// JPEG at quality 0.9, then ×0.9 per try until it fits in `limit` bytes.
pub fn encode_jpeg_under(img: &DynamicImage, limit: u64) -> Result<Vec<u8>, String> {
    // JPEG has no alpha: transparent pixels are flattened onto white. What PC's resize worker
    // does with alpha was not checked. The common RGB8/RGBA8 cases are encoded straight from
    // the decoded buffer (RGBA8 through the streaming `Flattened` view), so no full-image copy
    // is made just to feed the encoder.
    let converted = match img {
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgba8(_) => None,
        other => Some(flatten(other)),
    };
    let mut quality = PHOTO_START_QUALITY;
    let mut out = Vec::new();
    for _ in 0..MAX_QUALITY_STEPS {
        out.clear();
        #[expect(clippy::cast_sign_loss, reason = "clamped to 1..=100 first")]
        let q = (quality * 100.0).round().clamp(1.0, 100.0) as u8;
        let mut encoder = JpegEncoder::new_with_quality(&mut out, q);
        let outcome = match img {
            DynamicImage::ImageRgb8(rgb) => encoder.encode_image(rgb),
            DynamicImage::ImageRgba8(rgba) => encoder.encode_image(&Flattened { rgba }),
            _ => encoder.encode_image(converted.as_ref().expect("converted above")),
        };
        outcome.map_err(|e| e.to_string())?;
        if out.len() as u64 <= limit || q <= 1 {
            break;
        }
        quality *= PHOTO_QUALITY_STEP;
    }
    Ok(out)
}

/// Whole-image fallback for the color types the encoder cannot take directly.
fn flatten(img: &DynamicImage) -> DynamicImage {
    if !img.color().has_alpha() {
        return DynamicImage::ImageRgb8(img.to_rgb8());
    }
    let rgba = img.to_rgba8();
    let mut rgb = image::RgbImage::new(rgba.width(), rgba.height());
    for (dst, src) in rgb.pixels_mut().zip(rgba.pixels()) {
        let a = u16::from(src[3]);
        for c in 0..3 {
            let v = (u16::from(src[c]) * a + 255 * (255 - a)) / 255;
            dst[c] = u8::try_from(v).unwrap_or(u8::MAX);
        }
    }
    DynamicImage::ImageRgb8(rgb)
}

/// `name` with a `.jpg` extension (PC uploads the JPEG under the picked name).
fn jpeg_name(name: &str) -> String {
    let stem = match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    };
    format!("{stem}.jpg")
}

/// The longest side of an encrypted photo's own thumbnail.
const THUMB_MAX_SIDE: u32 = 360;
const THUMB_MAX_BYTES: u64 = 200 * 1024;

/// A small JPEG of a prepared photo, `None` when it is small already or cannot be made. An
/// encrypted photo needs its own: the server cannot shrink ciphertext.
pub(in crate::real) fn thumbnail(data: &[u8]) -> Option<Vec<u8>> {
    let img = zalor_ui::picture::decode_own(data).ok()?;
    if img.width().max(img.height()) <= THUMB_MAX_SIDE {
        return None;
    }
    encode_jpeg_under(
        &img.thumbnail(THUMB_MAX_SIDE, THUMB_MAX_SIDE),
        THUMB_MAX_BYTES,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// A file received and sent on can claim any size; none of it is allocated.
    #[test]
    fn a_file_that_claims_a_huge_picture_is_refused() {
        // A 1 x 1 GIF whose screen is 20000 x 20000, and one past the side limit.
        for side in [20_000u16, u16::MAX] {
            let mut gif = b"GIF89a".to_vec();
            gif.extend_from_slice(&side.to_le_bytes());
            gif.extend_from_slice(&side.to_le_bytes());
            gif.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
            gif.extend_from_slice(&[0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0, 0x3b]);
            assert!(prepare(&gif, "a.gif", false).is_err(), "{side}");
        }
    }

    fn png(w: u32, h: u32, alpha: bool) -> Vec<u8> {
        let img = if alpha {
            DynamicImage::ImageRgba8(image::RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([(x % 256) as u8, (y % 256) as u8, 7, 0])
            }))
        } else {
            DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
                image::Rgb([(x % 256) as u8, (y % 256) as u8, 7])
            }))
        };
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn large_photos_are_fitted_into_2560_and_become_jpeg() {
        let p = prepare(&png(3000, 1500, false), "shot.png", false).unwrap();
        assert_eq!((p.width, p.height), (2560, 1280));
        assert_eq!(p.file_name, "shot.jpg");
        assert!(!p.gif);
        assert_eq!(image::guess_format(&p.data).unwrap(), ImageFormat::Jpeg);
        let back = image::load_from_memory(&p.data).unwrap();
        assert_eq!((back.width(), back.height()), (2560, 1280));
    }

    /// Above twice the target the box-filter pre-pass runs before Lanczos3; the fitted size must
    /// still be the one a single `resize` would have picked.
    #[test]
    fn very_large_photos_are_fitted_into_2560_and_become_jpeg() {
        let p = prepare(&png(6000, 2000, false), "huge.png", false).unwrap();
        assert_eq!((p.width, p.height), (2560, 853));
        assert_eq!(p.file_name, "huge.jpg");
        assert_eq!(image::guess_format(&p.data).unwrap(), ImageFormat::Jpeg);
        let back = image::load_from_memory(&p.data).unwrap();
        assert_eq!((back.width(), back.height()), (2560, 853));
    }

    /// The box-filter pre-pass must not change the fitted size, including the rounding cases
    /// where resizing twice would drift by a pixel.
    #[test]
    fn two_step_fit_keeps_the_single_pass_dimensions() {
        for (w, h) in [(101u32, 37u32), (37, 101), (57, 53), (127, 91), (21, 19)] {
            for max in [7u32, 10, 16] {
                let direct = DynamicImage::new_rgb8(w, h).resize(
                    max,
                    max,
                    image::imageops::FilterType::Lanczos3,
                );
                let fitted = fit(DynamicImage::new_rgb8(w, h), max);
                assert_eq!(
                    fitted.dimensions(),
                    direct.dimensions(),
                    "{w}x{h} in {max}x{max}"
                );
            }
        }
    }

    /// The streaming view must give the encoder exactly the same pixels as the old
    /// `to_rgba8` + `RgbImage` flatten, for every alpha value.
    #[test]
    fn streaming_flatten_matches_an_rgb_copy() {
        let rgba = image::RgbaImage::from_fn(13, 7, |x, y| {
            image::Rgba([
                (x * 17) as u8,
                (y * 31) as u8,
                (x + y) as u8,
                (x * 19) as u8,
            ])
        });
        let flat = DynamicImage::ImageRgba8(rgba.clone());
        let mut rgb = image::RgbImage::new(rgba.width(), rgba.height());
        for (dst, src) in rgb.pixels_mut().zip(rgba.pixels()) {
            let a = u16::from(src[3]);
            for c in 0..3 {
                let v = (u16::from(src[c]) * a + 255 * (255 - a)) / 255;
                dst[c] = u8::try_from(v).unwrap_or(u8::MAX);
            }
        }
        let want = encode_jpeg_under(&DynamicImage::ImageRgb8(rgb), u64::MAX).unwrap();
        let got = encode_jpeg_under(&flat, u64::MAX).unwrap();
        assert_eq!(got, want);
    }

    /// The decoded RGBA buffer is encoded through the streaming view, which still flattens
    /// transparent pixels onto white without making a full-size RGB copy.
    #[test]
    fn large_transparent_photos_are_fitted_and_flattened_white() {
        let p = prepare(&png(3000, 1500, true), "paste.png", false).unwrap();
        assert_eq!((p.width, p.height), (2560, 1280));
        assert_eq!(image::guess_format(&p.data).unwrap(), ImageFormat::Jpeg);
        let back = image::load_from_memory(&p.data).unwrap().to_rgb8();
        assert!(back.get_pixel(1280, 640).0.iter().all(|c| *c > 240));
    }

    #[test]
    fn small_photos_keep_their_size_and_alpha_is_flattened_white() {
        let p = prepare(&png(10, 20, true), "clipboard.png", false).unwrap();
        assert_eq!((p.width, p.height), (10, 20));
        let back = image::load_from_memory(&p.data).unwrap().to_rgb8();
        // Fully transparent pixels become (near) white.
        assert!(back.get_pixel(3, 3).0.iter().all(|c| *c > 240));
    }

    #[test]
    fn quality_drops_until_the_limit_is_met() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(300, 300, |x, y| {
            image::Rgb([
                (x * 7 % 256) as u8,
                (y * 13 % 256) as u8,
                ((x ^ y) % 256) as u8,
            ])
        }));
        let big = encode_jpeg_under(&img, u64::MAX).unwrap();
        let small = encode_jpeg_under(&img, big.len() as u64 / 3).unwrap();
        assert!(
            small.len() < big.len() / 2,
            "{} vs {}",
            small.len(),
            big.len()
        );
    }

    #[test]
    fn hd_keeps_more_pixels_and_is_still_a_clean_jpeg() {
        let src = png(5000, 2500, false);
        let normal = prepare(&src, "a.png", false).unwrap();
        let hd = prepare(&src, "a.png", true).unwrap();
        assert_eq!((normal.width, normal.height), (2560, 1280));
        assert_eq!((hd.width, hd.height), (4096, 2048));
        assert_eq!(hd.file_name, "a.jpg");
        assert_eq!(image::guess_format(&hd.data).unwrap(), ImageFormat::Jpeg);
        // Never upscaled.
        let small = prepare(&png(20, 10, false), "s.png", true).unwrap();
        assert_eq!((small.width, small.height), (20, 10));
    }

    #[test]
    fn gifs_pass_through() {
        let mut gif = Vec::new();
        DynamicImage::ImageRgba8(image::RgbaImage::new(4, 3))
            .write_to(&mut Cursor::new(&mut gif), ImageFormat::Gif)
            .unwrap();
        let p = prepare(&gif, "a.gif", false).unwrap();
        assert!(p.gif);
        assert_eq!((p.width, p.height, p.data.len()), (4, 3, gif.len()));

        assert!(prepare(b"not an image", "x.jpg", false).is_err());
    }

    #[test]
    fn names() {
        assert_eq!(jpeg_name("a.b.png"), "a.b.jpg");
        assert_eq!(jpeg_name("noext"), "noext.jpg");
    }

    /// A pasted image reaches `prepare` as a PNG of its `ColorImage` (odd sides, with alpha):
    /// the JPEG has the same size and colours, the name ends in `.jpg`, and the dimensions
    /// sent with the message are those of the encoded bytes.
    #[test]
    fn pasted_images_become_jpegs_of_the_same_size_and_colours() {
        for (w, h, alpha) in [(37u32, 21u32, 255u8), (1, 1, 255), (33, 17, 0)] {
            let src = image::RgbaImage::from_pixel(w, h, image::Rgba([220, 30, 40, alpha]));
            let mut raw = Vec::new();
            DynamicImage::ImageRgba8(src)
                .write_to(&mut Cursor::new(&mut raw), ImageFormat::Png)
                .unwrap();
            let p = prepare(&raw, "clipboard.png", false).unwrap();
            assert_eq!(p.file_name, "clipboard.jpg");
            assert_eq!(image::guess_format(&p.data).unwrap(), ImageFormat::Jpeg);
            let back = image::load_from_memory(&p.data).unwrap().to_rgb8();
            assert_eq!((back.width(), back.height()), (p.width, p.height));
            assert_eq!((p.width, p.height), (w, h));
            let px = back.get_pixel(w / 2, h / 2).0;
            let want: [u8; 3] = if alpha == 255 {
                [220, 30, 40]
            } else {
                [255; 3]
            };
            for c in 0..3 {
                assert!(px[c].abs_diff(want[c]) <= 12, "{px:?} vs {want:?}");
            }
        }
    }
}
