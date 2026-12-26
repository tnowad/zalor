//! What the keyboard or the clipboard put into zalor: private copies of pictures and files. One
//! still picture becomes a chip in the composer, as a pasted picture does. Anything else goes to
//! the chat in view and waits behind the "Send?" question: an animation keeps moving (a GIF goes
//! as one, an animated WebP is made into one, anything else goes as a file).

use std::io::Read as _;
use std::path::{Path, PathBuf};

use image::AnimationDecoder as _;
use image::codecs::gif::{GifEncoder, Repeat};

/// The largest GIF sent as a picture (`attach::photo::GIF_MAX_BYTES` of the backend).
const GIF_MAX_BYTES: u64 = 3 * 1024 * 1024;
/// Animations larger than this are not converted: a sticker or a short clip is far below it.
const CONVERT_MAX_SIDE: u32 = 640;
const CONVERT_MAX_FRAMES: usize = 150;
/// How long what was inserted waits for its chat, in milliseconds.
pub(crate) const INSERTED_WAIT_MS: i64 = 10_000;

/// What a file is, read from its first bytes rather than its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A still picture that can be a chip in the composer.
    Still,
    /// A GIF, small enough to go as a picture.
    Gif,
    AnimatedWebp,
    /// Moving or too large to be a picture: goes as a file, unchanged.
    AsFile,
    /// Not a picture.
    Other,
}

fn head(path: &Path) -> Vec<u8> {
    let mut head = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        // Enough for every chunk that stands before a picture's pixels.
        let _ = file.take(64 * 1024).read_to_end(&mut head);
    }
    head
}

pub(crate) fn kind(path: &Path) -> Kind {
    let head = head(path);
    let length = std::fs::metadata(path).map_or(0, |m| m.len());
    match image::guess_format(&head) {
        Ok(image::ImageFormat::Gif) if length <= GIF_MAX_BYTES => Kind::Gif,
        Ok(image::ImageFormat::Gif) => Kind::AsFile,
        Ok(image::ImageFormat::WebP) if animated_webp(&head) => Kind::AnimatedWebp,
        Ok(image::ImageFormat::Png) if animated_png(&head) => Kind::AsFile,
        Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP)
            if length <= super::MAX_PASTED_IMAGE_BYTES as u64 =>
        {
            Kind::Still
        }
        _ => Kind::Other,
    }
}

/// The animation bit of an extended WebP's header.
fn animated_webp(head: &[u8]) -> bool {
    head.get(12..16) == Some(b"VP8X") && head.get(20).is_some_and(|flags| flags & 0x02 != 0)
}

/// An `acTL` chunk before the pixels.
fn animated_png(head: &[u8]) -> bool {
    let mut at = 8;
    while let Some(chunk) = head.get(at..at + 8) {
        let length = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as usize;
        match &chunk[4..8] {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => at = at.saturating_add(length).saturating_add(12),
        }
    }
    false
}

/// The animation of a WebP as a GIF, within the limits of one that is sent as a picture.
fn webp_to_gif(bytes: &[u8]) -> Option<Vec<u8>> {
    let decoder = crate::picture::webp(bytes, CONVERT_MAX_SIDE).ok()?;
    let mut out = Vec::new();
    {
        let mut encoder = GifEncoder::new_with_speed(&mut out, 10);
        encoder.set_repeat(Repeat::Infinite).ok()?;
        for (i, frame) in decoder.into_frames().enumerate() {
            if i >= CONVERT_MAX_FRAMES {
                return None;
            }
            encoder.encode_frame(frame.ok()?).ok()?;
        }
    }
    (out.len() as u64 <= GIF_MAX_BYTES).then_some(out)
}

/// Makes each animated WebP among `files` a GIF next to it, where that is within the limits.
/// What is returned takes the place of `files`.
pub(crate) fn prepare(files: Vec<PathBuf>) -> Vec<PathBuf> {
    files
        .into_iter()
        .map(|file| {
            if kind(&file) != Kind::AnimatedWebp {
                return file;
            }
            // Someone else's picture: a failure inside the decoder only leaves it as it is.
            let gif =
                zalo_redact::catching(|| std::fs::read(&file).ok().and_then(|b| webp_to_gif(&b)));
            let made = file.with_extension("gif");
            match gif {
                Ok(Some(gif)) if std::fs::write(&made, &gif).is_ok() => made,
                _ => file,
            }
        })
        .collect()
}

/// Whether `file` is sent unchanged as a file rather than as a picture or a video.
pub(crate) fn goes_as_file(file: &Path) -> bool {
    matches!(kind(file), Kind::AnimatedWebp | Kind::AsFile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Frame, Rgba, RgbaImage};
    use std::io::Cursor;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn still(format: image::ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]))
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    fn gif() -> Vec<u8> {
        let mut out = Vec::new();
        let frame = |shade| {
            let image = RgbaImage::from_pixel(4, 4, Rgba([shade, 0, 0, 255]));
            Frame::from_parts(image, 0, 0, Delay::from_numer_denom_ms(100, 1))
        };
        GifEncoder::new(&mut out)
            .encode_frames([frame(0), frame(255)])
            .unwrap();
        out
    }

    #[test]
    fn what_a_file_is_comes_from_its_bytes() {
        let d = dir();
        let kind_of = |name, bytes: &[u8]| kind(&file(d.path(), name, bytes));
        assert_eq!(
            kind_of("a.gif", &still(image::ImageFormat::Png)),
            Kind::Still
        );
        assert_eq!(kind_of("b.png", &gif()), Kind::Gif);
        assert_eq!(
            kind_of("c.webp", &still(image::ImageFormat::WebP)),
            Kind::Still
        );
        assert_eq!(kind_of("d.jpg", b"not a picture"), Kind::Other);

        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02".to_vec();
        webp.resize(64, 0);
        assert_eq!(kind_of("e.webp", &webp), Kind::AnimatedWebp);
        assert!(goes_as_file(&d.path().join("e.webp")));
        // A broken one stays what it was.
        let broken = d.path().join("e.webp");
        assert_eq!(prepare(vec![broken.clone()]), [broken]);

        let mut apng = b"\x89PNG\r\n\x1a\n".to_vec();
        apng.extend_from_slice(b"\0\0\0\x08acTL\0\0\0\x02\0\0\0\0\0\0\0\0");
        assert_eq!(kind_of("f.png", &apng), Kind::AsFile);
    }

    #[test]
    fn a_large_gif_goes_as_a_file() {
        let d = dir();
        let mut bytes = gif();
        bytes.resize(GIF_MAX_BYTES as usize + 1, 0);
        let big = file(d.path(), "big.gif", &bytes);
        assert!(goes_as_file(&big));
        assert!(!goes_as_file(&file(d.path(), "small.gif", &gif())));
    }
}
