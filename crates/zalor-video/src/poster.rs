//! The poster picture of a clip: its first decoded frame, for the thumbnail of a video message
//! that is about to be sent (`/api/message/video/thumb/upload`).

use crate::clip::{Clip, ClipError};
use crate::pipeline::VideoStream;

/// The first picture of `clip` as RGBA, with its size.
pub fn first_frame(clip: &mut Clip) -> Result<(u32, u32, Vec<u8>), ClipError> {
    let mut stream = VideoStream::new()?;
    let frame = stream
        .next_frame(clip)?
        .ok_or(ClipError::Damaged("no picture could be decoded"))?;
    let rgba = frame.image.to_rgba();
    Ok((rgba.width, rgba.height, rgba.pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{HEIGHT, TempClip, WIDTH, sample_clip};

    #[test]
    fn the_first_frame_has_the_clips_size() {
        let file = TempClip::new(&sample_clip(6, 10, 3, false));
        let mut clip = Clip::open(file.path()).unwrap();
        let (w, h, rgba) = first_frame(&mut clip).unwrap();
        assert_eq!((w, h), (WIDTH, HEIGHT));
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert_eq!(clip.info.width, WIDTH);
    }

    #[test]
    fn a_file_that_is_not_mp4_does_not_open() {
        let file = TempClip::new(b"not a video at all");
        assert!(Clip::open(file.path()).is_err());
    }
}
