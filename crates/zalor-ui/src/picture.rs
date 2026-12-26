//! Decoding pictures that come from outside: received photos, avatars, stickers, thumbnails,
//! pasted and picked files. A few bytes can declare a picture of any size, and an allocation
//! that fails aborts the app (it cannot be caught), so the declared size is read first and
//! nothing is allocated for a picture past these limits. Every such decoder goes through here.

use std::io::Cursor;

use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::{DynamicImage, ImageDecoder, ImageError, ImageReader, ImageResult, Limits};

/// How large a picture may be before it is not decoded.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// The largest width or height.
    pub side: u32,
    /// The most pixels.
    pub pixels: u64,
    /// The most memory one decoded picture, or a decoder's own buffers, may take.
    pub alloc: u64,
}

/// For what others send: more than a 50 megapixel camera's.
pub const RECEIVED: Bounds = Bounds {
    side: 16_384,
    pixels: 64_000_000,
    alloc: 256 * 1024 * 1024,
};

/// For a file the user picked: 200 megapixel phone photos, panoramas and long screenshots, as
/// sending a photo allows (`zalor-backend`, `attach::photo`).
#[cfg(not(target_os = "android"))]
pub const OWN: Bounds = Bounds {
    side: 30_000,
    pixels: 200_000_000,
    alloc: 1024 * 1024 * 1024,
};
/// On a phone, decoding 200 megapixels takes up to 970 MB and the app is killed: 108 megapixel
/// photos and long screenshots still open.
#[cfg(target_os = "android")]
pub const OWN: Bounds = Bounds {
    side: 30_000,
    pixels: 110_000_000,
    alloc: 512 * 1024 * 1024,
};

/// The largest width or height of a received picture.
pub const MAX_SIDE: u32 = RECEIVED.side;

/// Why a picture was not decoded.
#[derive(Debug)]
pub enum Error {
    /// It declares more than this app decodes.
    TooLarge {
        width: u32,
        height: u32,
    },
    Bad(ImageError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { width, height } => {
                write!(f, "the picture is too large: {width} x {height}")
            }
            Self::Bad(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<ImageError> for Error {
    fn from(e: ImageError) -> Self {
        Self::Bad(e)
    }
}

impl Bounds {
    /// What a decoder is told it may use.
    pub fn limits(self) -> Limits {
        let mut limits = Limits::default();
        limits.max_image_width = Some(self.side);
        limits.max_image_height = Some(self.side);
        limits.max_alloc = Some(self.alloc);
        limits
    }

    /// Whether a picture of this declared size is decoded.
    pub fn check(self, width: u32, height: u32) -> Result<(), Error> {
        let pixels = u64::from(width) * u64::from(height);
        if width > self.side || height > self.side || pixels > self.pixels {
            return Err(Error::TooLarge { width, height });
        }
        Ok(())
    }
}

/// What every decoder of a received picture is told it may use.
pub fn limits() -> Limits {
    RECEIVED.limits()
}

/// The sizes of the pictures inside a WebP file. Its header names a canvas, and the decoder
/// allocates for what the frames inside say, which can be far larger.
fn webp_frames(bytes: &[u8]) -> Vec<(u32, u32)> {
    let mut found = Vec::new();
    if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WEBP") {
        return found;
    }
    let mut at = 12;
    while let Some(head) = bytes.get(at..at + 8) {
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let body = &bytes[at + 8..];
        match &head[..4] {
            // An animation frame: 16 bytes of its own, then chunks like the file's.
            b"ANMF" => {
                at += 24;
                continue;
            }
            b"VP8 " => {
                if let Some(h) = body.get(..10)
                    && h[3..6] == [0x9d, 0x01, 0x2a]
                {
                    let side = |a: u8, b: u8| u32::from(u16::from_le_bytes([a, b]) & 0x3fff);
                    found.push((side(h[6], h[7]), side(h[8], h[9])));
                }
            }
            b"VP8L" => {
                if let Some(h) = body.get(..5)
                    && h[0] == 0x2f
                {
                    let bits = u32::from_le_bytes([h[1], h[2], h[3], h[4]]);
                    found.push(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1));
                }
            }
            _ => {}
        }
        // Chunks start at even offsets.
        at = at.saturating_add(8 + len + (len & 1));
    }
    found
}

fn reader(bytes: &[u8]) -> ImageResult<ImageReader<Cursor<&[u8]>>> {
    Ok(ImageReader::new(Cursor::new(bytes)).with_guessed_format()?)
}

/// A decoder of a received picture, whose declared size has been checked.
pub fn decoder(bytes: &[u8]) -> Result<impl ImageDecoder + '_, Error> {
    // Only the formats Zalo sends: a sender does not choose among all the parsers that other
    // features have built in.
    if let Some(format) = reader(bytes)?.format()
        && !is_received_format(format)
    {
        return Err(Error::Bad(image::ImageError::Unsupported(
            image::error::ImageFormatHint::Exact(format).into(),
        )));
    }
    decoder_within(bytes, RECEIVED)
}

fn is_received_format(format: image::ImageFormat) -> bool {
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};
    matches!(format, Gif | Jpeg | Png | WebP)
}

/// A decoder of `bytes`, whose declared sizes are within `bounds`.
pub fn decoder_within(bytes: &[u8], bounds: Bounds) -> Result<impl ImageDecoder + '_, Error> {
    // The header alone, before any limit of the crate hides the size from the message.
    let (width, height) = reader(bytes)?.into_dimensions()?;
    bounds.check(width, height)?;
    for (width, height) in webp_frames(bytes) {
        bounds.check(width, height)?;
    }
    let mut reader = reader(bytes)?;
    reader.limits(bounds.limits());
    let decoder = reader.into_decoder()?;
    // 16-bit samples take twice what the pixel limit allows for.
    if decoder.total_bytes() > bounds.alloc {
        return Err(Error::TooLarge { width, height });
    }
    Ok(decoder)
}

/// A decoder of the frames of a received GIF with no side over `side`. A GIF names its canvas,
/// and the decoder has no limits of its own.
pub fn gif(bytes: &[u8], side: u32) -> Result<GifDecoder<Cursor<&[u8]>>, Error> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
    let mut limits = limits();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    decoder.set_limits(limits)?;
    Ok(decoder)
}

/// A decoder of the frames of a received animated WebP with no side over `side`, its canvas
/// and every frame.
pub fn webp(bytes: &[u8], side: u32) -> Result<WebPDecoder<Cursor<&[u8]>>, Error> {
    let bounds = Bounds { side, ..RECEIVED };
    let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
    let (width, height) = decoder.dimensions();
    bounds.check(width, height)?;
    for (width, height) in webp_frames(bytes) {
        bounds.check(width, height)?;
    }
    decoder.set_limits(bounds.limits())?;
    Ok(decoder)
}

/// The picture in a file the user picked, upright or not as the decoder gives it.
pub fn decode_own(bytes: &[u8]) -> Result<DynamicImage, Error> {
    Ok(DynamicImage::from_decoder(decoder_within(bytes, OWN)?)?)
}

/// The picture in `bytes` (the first frame of an animation).
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, Error> {
    Ok(DynamicImage::from_decoder(decoder(bytes)?)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The test build has the BMP decoder on, as arboard switches it on for Windows.
    #[test]
    fn a_sender_chooses_among_the_formats_zalo_sends_only() {
        let mut bmp = Vec::new();
        image::RgbImage::new(2, 2)
            .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .expect("written");
        assert!(decoder_within(&bmp, RECEIVED).is_ok(), "it can be decoded");
        assert!(decoder(&bmp).is_err(), "but not as a received picture");
        let mut png = Vec::new();
        image::RgbImage::new(2, 2)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("written");
        assert!(decoder(&png).is_ok());
    }

    fn crc(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |mut c, b| {
            c ^= u32::from(*b);
            for _ in 0..8 {
                c = (c >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(c & 1));
            }
            c
        })
    }

    fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
        out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc(&body).to_be_bytes());
    }

    /// A GIF of a few bytes: a `screen` x `screen` canvas and one frame of `frame` x `frame`.
    pub(crate) fn gif(screen: u16, frame: u16) -> Vec<u8> {
        let mut g = b"GIF89a".to_vec();
        g.extend_from_slice(&screen.to_le_bytes());
        g.extend_from_slice(&screen.to_le_bytes());
        g.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        g.extend_from_slice(&[0x2c, 0, 0, 0, 0]);
        g.extend_from_slice(&frame.to_le_bytes());
        g.extend_from_slice(&frame.to_le_bytes());
        g.extend_from_slice(&[0, 2, 2, 0x44, 0x01, 0, 0x3b]);
        g
    }

    fn png(side: u32, animated: bool) -> Vec<u8> {
        let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = [side.to_be_bytes(), side.to_be_bytes()].concat();
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut p, *b"IHDR", &header);
        if animated {
            chunk(&mut p, *b"acTL", &[0xff, 0xff, 0xff, 0, 0, 0, 0, 0]);
        }
        chunk(&mut p, *b"IDAT", &[0x78, 0x9c, 3, 0, 0, 0, 0, 1]);
        chunk(&mut p, *b"IEND", &[]);
        p
    }

    fn jpeg(side: u16) -> Vec<u8> {
        let mut out = Vec::new();
        let small = DynamicImage::new_rgb8(8, 8);
        small
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Jpeg)
            .unwrap();
        // The frame header: marker, length, precision, then height and width.
        let at = out.windows(2).position(|w| w == [0xff, 0xc0]).unwrap() + 5;
        out[at..at + 2].copy_from_slice(&side.to_be_bytes());
        out[at + 2..at + 4].copy_from_slice(&side.to_be_bytes());
        out
    }

    /// A WebP: still (`VP8L`), or with the extended header of an animation.
    fn webp(side: u32, animated: bool) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        if animated {
            body.extend_from_slice(b"VP8X");
            body.extend_from_slice(&10u32.to_le_bytes());
            body.extend_from_slice(&[0x02, 0, 0, 0]);
            body.extend_from_slice(&(side - 1).to_le_bytes()[..3]);
            body.extend_from_slice(&(side - 1).to_le_bytes()[..3]);
            body.extend_from_slice(b"ANIM");
            body.extend_from_slice(&6u32.to_le_bytes());
            body.extend_from_slice(&[0; 6]);
            // One frame: its place and time, then a lossless picture of 1 x 1.
            body.extend_from_slice(b"ANMF");
            body.extend_from_slice(&30u32.to_le_bytes());
            body.extend_from_slice(&[0; 16]);
            body.extend_from_slice(b"VP8L");
            body.extend_from_slice(&6u32.to_le_bytes());
            body.extend_from_slice(&[0x2f, 0, 0, 0, 0, 0]);
        } else {
            body.extend_from_slice(b"VP8L");
            body.extend_from_slice(&6u32.to_le_bytes());
            let bits = (side - 1) | ((side - 1) << 14);
            body.push(0x2f);
            body.extend_from_slice(&bits.to_le_bytes());
            body.push(0);
        }
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// One file of a few bytes for each format, each declaring far too much.
    pub(crate) fn bombs() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("gif", gif(u16::MAX, 1)),
            ("gif under the side limit", gif(16_000, 1)),
            ("png", png(1_000_000, false)),
            ("png under the side limit", png(16_000, false)),
            ("apng", png(16_000, true)),
            ("jpeg", jpeg(u16::MAX)),
            ("webp", webp(16_383, false)),
            ("animated webp", webp(16_000, true)),
        ]
    }

    #[test]
    fn a_small_file_that_claims_a_huge_picture_is_refused_by_its_header() {
        for (name, bytes) in bombs() {
            assert!(bytes.len() < 1000, "{name}");
            let refused = decode(&bytes);
            assert!(
                matches!(refused, Err(Error::TooLarge { width, .. }) if width >= 16_000),
                "{name}: {:?}",
                refused.map(|i| (i.width(), i.height()))
            );
        }
        // A small canvas with a huge frame: the crate's limit refuses the frame's buffer.
        assert!(decode(&gif(8, u16::MAX)).is_err());
    }

    #[test]
    fn ordinary_pictures_still_decode() {
        let photo = DynamicImage::new_rgb8(4096, 3000);
        for format in [image::ImageFormat::Png, image::ImageFormat::Jpeg] {
            let mut out = Vec::new();
            photo.write_to(&mut Cursor::new(&mut out), format).unwrap();
            assert_eq!(decode(&out).unwrap().width(), 4096);
        }
        assert!(RECEIVED.check(8160, 6120).is_ok());
        assert!(RECEIVED.check(16_000, 16_000).is_err());
    }

    /// Phone photos of 108 and 200 megapixels, panoramas and long screenshots the user picks.
    #[test]
    fn the_users_own_large_pictures_are_allowed() {
        for (w, h) in [
            (12_000, 9_000),
            (16_320, 12_240),
            (30_000, 2_000),
            (1_440, 25_000),
        ] {
            assert!(OWN.check(w, h).is_ok(), "{w} x {h}");
            assert!(RECEIVED.check(w, h).is_err(), "{w} x {h}");
        }
        assert!(OWN.check(30_001, 10).is_err());
        assert!(OWN.check(20_000, 20_000).is_err());
        let long = jpeg_of(20_000, 100);
        assert!(decode(&long).is_err());
        assert_eq!(decode_own(&long).unwrap().width(), 20_000);
    }

    /// The canvas is tiny and the frame inside it is huge.
    #[test]
    fn a_webp_is_judged_by_its_frames_too() {
        let chunk = |out: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
            out.extend_from_slice(kind);
            out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
            out.extend_from_slice(data);
            out.resize(out.len() + data.len() % 2, 0);
        };
        let frame = [0x10, 0, 0, 0x9d, 0x01, 0x2a, 0xff, 0x3f, 0xff, 0x3f];
        for animated in [false, true] {
            let mut body = b"WEBP".to_vec();
            chunk(
                &mut body,
                b"VP8X",
                &[if animated { 2 } else { 0 }, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            );
            if animated {
                chunk(&mut body, b"ANIM", &[0; 6]);
                let mut anmf = vec![0; 16];
                chunk(&mut anmf, b"VP8 ", &frame);
                chunk(&mut body, b"ANMF", &anmf);
            } else {
                chunk(&mut body, b"VP8 ", &frame);
            }
            let mut file = Vec::new();
            chunk(&mut file, b"RIFF", &body);
            assert_eq!(
                webp_frames(&file),
                [(16_383, 16_383)],
                "animated: {animated}"
            );
            assert!(
                matches!(decode(&file), Err(Error::TooLarge { .. })),
                "animated: {animated}"
            );
        }
    }

    fn jpeg_of(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Jpeg)
            .unwrap();
        out
    }

    /// Seeded damage to a small picture of each format: an error or a picture, never a panic.
    #[test]
    fn damaged_pictures_do_not_panic() {
        use image::ImageFormat::{Gif, Jpeg, Png, WebP};
        let picture = DynamicImage::new_rgba8(24, 16);
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            usize::try_from(x % n as u64).unwrap()
        };
        for format in [Png, Jpeg, Gif, WebP] {
            let mut file = Vec::new();
            let picture = if format == Jpeg {
                DynamicImage::ImageRgb8(picture.to_rgb8())
            } else {
                picture.clone()
            };
            picture
                .write_to(&mut Cursor::new(&mut file), format)
                .unwrap();
            for _ in 0..600 {
                let mut damaged = file.clone();
                for _ in 0..=next(6) {
                    let at = next(damaged.len());
                    damaged[at] = [0, 1, 0x7f, 0x80, 0xff, 0x3f][next(6)];
                }
                damaged.truncate(damaged.len() - next(damaged.len() / 4));
                let _ = decode(&damaged);
            }
        }
    }
}
