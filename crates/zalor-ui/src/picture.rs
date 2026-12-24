//! Decoding pictures that come from outside: received photos, avatars, stickers, thumbnails,
//! pasted and picked files. A few bytes can declare a picture of any size, and an allocation
//! that fails aborts the app (it cannot be caught), so the declared size is read first and
//! nothing is allocated for a picture past these limits. Every such decoder goes through here.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageError, ImageReader, ImageResult, Limits};

/// The largest width or height.
pub const MAX_SIDE: u32 = 16_384;
/// The most pixels: more than a 50 megapixel camera's.
pub const MAX_PIXELS: u64 = 64_000_000;
/// The most memory one decoded picture, or a decoder's own buffers, may take.
pub const MAX_ALLOC: u64 = 256 * 1024 * 1024;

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

/// What every decoder of a picture from outside is told it may use.
pub fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

/// Whether a picture of this declared size is decoded.
pub fn check(width: u32, height: u32) -> Result<(), Error> {
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(Error::TooLarge { width, height });
    }
    Ok(())
}

fn reader(bytes: &[u8]) -> ImageResult<ImageReader<Cursor<&[u8]>>> {
    Ok(ImageReader::new(Cursor::new(bytes)).with_guessed_format()?)
}

/// A decoder of `bytes`, whose declared size has been checked.
pub fn decoder(bytes: &[u8]) -> Result<impl ImageDecoder + '_, Error> {
    // The header alone, before any limit of the crate hides the size from the message.
    let (width, height) = reader(bytes)?.into_dimensions()?;
    check(width, height)?;
    let mut reader = reader(bytes)?;
    reader.limits(limits());
    let decoder = reader.into_decoder()?;
    // 16-bit samples take twice what the pixel limit allows for.
    if decoder.total_bytes() > MAX_ALLOC {
        return Err(Error::TooLarge { width, height });
    }
    Ok(decoder)
}

/// The picture in `bytes` (the first frame of an animation).
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, Error> {
    Ok(DynamicImage::from_decoder(decoder(bytes)?)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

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
        assert!(check(8160, 6120).is_ok());
        assert!(check(16_000, 16_000).is_err());
    }
}
