//! Samples to pictures and sound. Pictures come out in presentation order with their time:
//! `OpenH264` (no-delay mode) outputs in decode order, so each picture takes the time of the
//! sample it came from and a small buffer sorts B-frame streams. A seek restarts at the key
//! frame before the target, with a fresh decoder (as does every later key frame: `OpenH264`
//! stumbles on a second IDR with B-frames in flight).

use zalo_call_media::video::{H264Decoder, I420Frame, VideoError};
use zalor_audio::AacFrameDecoder;

use crate::clip::{Clip, ClipError};

/// One decoded picture.
#[derive(Debug)]
pub struct DecodedFrame {
    /// Presentation time in milliseconds from the start of the clip.
    pub pts_ms: u64,
    pub image: I420Frame,
}

fn decoder_err(e: &impl std::fmt::Display) -> ClipError {
    ClipError::Decoder(e.to_string())
}

/// The H.264 decoder walking the video samples.
pub struct VideoStream {
    decoder: H264Decoder,
    /// The next sample to feed (0-based, decode order).
    next: usize,
    /// Presentation times of samples fed whose picture has not come out yet, in decode order.
    pending: std::collections::VecDeque<u64>,
    /// Pictures held back for reordering, ascending by time.
    held: Vec<DecodedFrame>,
    /// How many pictures to hold (see [`crate::clip::Timeline::reorder_depth`]).
    depth: usize,
    out: std::collections::VecDeque<DecodedFrame>,
    flushed: bool,
    /// The decoder has not been fed yet (the next sample carries the parameter sets).
    fresh: bool,
    /// Samples the decoder refused since the last seek (a damaged stream still plays).
    pub errors: u32,
}

impl std::fmt::Debug for VideoStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoStream")
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl VideoStream {
    pub fn new() -> Result<Self, ClipError> {
        Ok(Self {
            decoder: H264Decoder::new().map_err(|e| decoder_err(&e))?,
            next: 0,
            pending: std::collections::VecDeque::new(),
            held: Vec::new(),
            depth: 0,
            out: std::collections::VecDeque::new(),
            flushed: false,
            fresh: true,
            errors: 0,
        })
    }

    /// Restarts at the key frame at or before `ms` (clip time). The pictures before `ms` still
    /// come out; the caller skips them.
    pub fn seek(&mut self, clip: &Clip, ms: u64) -> Result<(), ClipError> {
        self.decoder = H264Decoder::new().map_err(|e| decoder_err(&e))?;
        self.next = clip
            .video_times
            .key_before(ms.saturating_add(clip.video_origin_ms));
        self.depth = clip.video_times.reorder_depth();
        self.pending.clear();
        self.held.clear();
        self.out.clear();
        self.flushed = false;
        self.fresh = true;
        self.errors = 0;
        Ok(())
    }

    /// A decoded picture: it takes the time of the oldest sample not yet output, then waits in
    /// the reorder buffer until no earlier picture can still come.
    fn accept(&mut self, image: I420Frame) {
        let pts_ms = self.pending.pop_front().unwrap_or(0);
        let at = self.held.partition_point(|f| f.pts_ms <= pts_ms);
        self.held.insert(at, DecodedFrame { pts_ms, image });
        while self.held.len() > self.depth {
            self.out.push_back(self.held.remove(0));
        }
    }

    /// The next picture in presentation order, `None` at the end.
    pub fn next_frame(&mut self, clip: &mut Clip) -> Result<Option<DecodedFrame>, ClipError> {
        loop {
            if let Some(f) = self.out.pop_front() {
                return Ok(Some(f));
            }
            if self.next < clip.video_times.len() {
                let index = self.next;
                self.next += 1;
                if clip.video_times.sync[index] && !self.fresh {
                    self.decoder = H264Decoder::new().map_err(|e| decoder_err(&e))?;
                    self.fresh = true;
                }
                let pts = clip.video_times.pts_ms[index].saturating_sub(clip.video_origin_ms);
                self.pending.push_back(pts);
                let data = clip.video_sample(index, self.fresh)?;
                self.fresh = false;
                match self.decoder.decode(&data) {
                    Ok(Some(image)) => self.accept(image),
                    Ok(None) => {}
                    // The stream asks for more than its header did: all of it is refused.
                    Err(VideoError::TooLarge) => return Err(ClipError::TooLarge),
                    Err(e) => {
                        // A bad sample: forget its time and carry on with the next one.
                        log::debug!("video sample {index}: {e}");
                        self.errors += 1;
                        self.pending.pop_back();
                    }
                }
            } else if !self.flushed {
                self.flushed = true;
                for image in self.decoder.flush().map_err(|e| decoder_err(&e))? {
                    self.accept(image);
                }
                self.out.extend(self.held.drain(..));
            } else {
                return Ok(None);
            }
        }
    }
}

/// The AAC decoder walking the audio samples.
pub struct AudioStream {
    decoder: AacFrameDecoder,
    asc: [u8; 2],
    next: usize,
}

impl std::fmt::Debug for AudioStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioStream")
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl AudioStream {
    /// `None` when the clip has no AAC-LC track.
    pub fn new(clip: &Clip) -> Option<Self> {
        let asc = clip.audio.as_ref()?.asc;
        Some(Self {
            decoder: AacFrameDecoder::from_config(&asc).ok()?,
            asc,
            next: 0,
        })
    }

    pub fn rate(&self) -> u32 {
        self.decoder.rate()
    }

    pub fn channels(&self) -> u16 {
        self.decoder.channels()
    }

    /// Restarts at the frame at `ms`; returns the time that frame starts at.
    pub fn seek(&mut self, clip: &Clip, ms: u64) -> u64 {
        if let Ok(d) = AacFrameDecoder::from_config(&self.asc) {
            self.decoder = d;
        }
        self.next = clip.audio_times.first_at(ms);
        clip.audio_times
            .pts_ms
            .get(self.next)
            .copied()
            .unwrap_or(ms)
    }

    /// Decodes one frame into `out` (interleaved). `false` at the end of the track.
    pub fn next_chunk(&mut self, clip: &mut Clip, out: &mut Vec<f32>) -> bool {
        while self.next < clip.audio_times.len() {
            let index = self.next;
            self.next += 1;
            let Ok(data) = clip.audio_sample(index) else {
                continue;
            };
            let before = out.len();
            if self.decoder.decode(&data, out).is_ok() && out.len() > before {
                return true;
            }
        }
        false
    }
}
