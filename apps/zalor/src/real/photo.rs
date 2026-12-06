//! Photo preparation before upload, as Zalo PC does it (`docs/re/attachments.md` §3):
//! fit into 2560×2560, re-encode as JPEG starting at quality 0.9 and lowering it by ×0.9 until
//! the result is at most 5 MB (at most 100 tries), and drop the metadata (re-encoding does).
//! GIFs are sent unchanged (PC keeps them, up to 3 MB, outside albums).

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use zalo_client::api::upload::{
    PHOTO_MAX_BYTES, PHOTO_MAX_DIMENSION, PHOTO_MAX_INPUT_BYTES, PHOTO_MAX_INPUT_DIMENSION,
    PHOTO_QUALITY_STEP, PHOTO_START_QUALITY,
};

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

/// Prepares `bytes` (any format `image` reads) named `name`. With `original`, the bytes are sent
/// as they are (PC's ORIGINAL mode, only offered to paid cloud accounts there).
pub fn prepare(bytes: &[u8], name: &str, original: bool) -> Result<Prepared, String> {
    if bytes.len() as u64 > PHOTO_MAX_INPUT_BYTES {
        return Err("the photo is over 100 MB; send it as a file".into());
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let format = reader.format();
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().ok();
    let (w, h) = decoder.dimensions();
    if w > PHOTO_MAX_INPUT_DIMENSION || h > PHOTO_MAX_INPUT_DIMENSION {
        return Err("the photo is over 30000 pixels; send it as a file".into());
    }
    if format == Some(ImageFormat::Gif) {
        if bytes.len() as u64 > GIF_MAX_BYTES {
            return Err("GIFs over 3 MB cannot be sent as photos; send it as a file".into());
        }
        return Ok(Prepared {
            data: bytes.to_vec(),
            file_name: name.to_owned(),
            width: w,
            height: h,
            gif: true,
        });
    }
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    if original {
        return Ok(Prepared {
            data: bytes.to_vec(),
            file_name: name.to_owned(),
            width: img.width(),
            height: img.height(),
            gif: false,
        });
    }
    let (src_w, src_h) = (img.width(), img.height());
    let img = fit(img, PHOTO_MAX_DIMENSION);
    let data = encode_jpeg_under(&img, PHOTO_MAX_BYTES)?;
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
        img
    } else {
        img.resize(max, max, image::imageops::FilterType::Lanczos3)
    }
}

/// JPEG at quality 0.9, then ×0.9 per try until it fits in `limit` bytes.
pub fn encode_jpeg_under(img: &DynamicImage, limit: u64) -> Result<Vec<u8>, String> {
    // JPEG has no alpha: transparent pixels are flattened onto white. What PC's resize worker
    // does with alpha was not checked.
    let rgb = flatten(img);
    let mut quality = PHOTO_START_QUALITY;
    let mut out = Vec::new();
    for _ in 0..MAX_QUALITY_STEPS {
        out.clear();
        #[expect(clippy::cast_sign_loss, reason = "clamped to 1..=100 first")]
        let q = (quality * 100.0).round().clamp(1.0, 100.0) as u8;
        JpegEncoder::new_with_quality(&mut out, q)
            .encode_image(&rgb)
            .map_err(|e| e.to_string())?;
        if out.len() as u64 <= limit || q <= 1 {
            break;
        }
        quality *= PHOTO_QUALITY_STEP;
    }
    Ok(out)
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn originals_and_gifs_pass_through() {
        let src = png(5, 5, false);
        let p = prepare(&src, "a.png", true).unwrap();
        assert_eq!(p.data, src);
        assert_eq!(p.file_name, "a.png");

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
