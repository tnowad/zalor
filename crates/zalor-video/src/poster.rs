//! The poster picture of a clip: its first decoded frame, for the thumbnail of a video message
//! that is about to be sent (`/api/message/video/thumb/upload`).

use crate::clip::{Clip, ClipError, upright};
use crate::pipeline::VideoStream;

/// The first picture of `clip` as RGBA, with its size.
pub fn first_frame(clip: &mut Clip) -> Result<(u32, u32, Vec<u8>), ClipError> {
    let mut stream = VideoStream::new()?;
    let frame = stream
        .next_frame(clip)?
        .ok_or(ClipError::Damaged("no picture could be decoded"))?;
    let rgba = frame.image.to_rgba();
    Ok(upright(clip.turn, rgba.width, rgba.height, rgba.pixels))
}

/// The picture shown at `ms`, as RGBA with its size: the first at or after it, else the last.
pub fn frame_at(clip: &mut Clip, ms: u64) -> Result<(u32, u32, Vec<u8>), ClipError> {
    if ms == 0 {
        return first_frame(clip);
    }
    let mut stream = VideoStream::new()?;
    stream.seek(clip, ms)?;
    let mut last = None;
    while let Some(frame) = stream.next_frame(clip)? {
        let there = frame.pts_ms >= ms;
        last = Some(frame.image);
        if there {
            break;
        }
    }
    let rgba = last
        .ok_or(ClipError::Damaged("no picture could be decoded"))?
        .to_rgba();
    Ok(upright(clip.turn, rgba.width, rgba.height, rgba.pixels))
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
    fn a_later_picture_can_be_the_cover() {
        use crate::testing::picture_number_of_rgb;
        let file = TempClip::new(&sample_clip(20, 10, 5, false));
        let mut clip = Clip::open(file.path()).unwrap();
        for (ms, want) in [(0, 0), (700, 7), (1_250, 13), (60_000, 19)] {
            let (_, _, rgba) = frame_at(&mut clip, ms).unwrap();
            assert_eq!(picture_number_of_rgb(rgba[0]), want, "at {ms}");
        }
    }

    #[test]
    fn a_file_that_is_not_mp4_does_not_open() {
        let file = TempClip::new(b"not a video at all");
        assert!(Clip::open(file.path()).is_err());
    }
}
