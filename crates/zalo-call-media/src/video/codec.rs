//! H.264 through `OpenH264` (Cisco, BSD-2-Clause), built from source by `openh264-sys2`.
//!
//! What goes out matches what Zalo's PC engine sends (`docs/re/calls.md` §9): Constrained
//! Baseline, level 3.0 up to 640 pixels on the long side and 4.0 above, Annex-B with SPS and PPS
//! in front of every IDR, a fixed bitrate for real-time camera video. The phone sends High
//! profile (progressive, CABAC), which the `OpenH264` decoder reads too.

use openh264::OpenH264API;
use openh264::decoder::{Decoder, DecoderConfig};
use openh264::encoder::{
    BitRate, Encoder, EncoderConfig, FrameRate, FrameType, Level, Profile, RateControlMode,
    UsageType,
};
use openh264::formats::{YUVSlices, YUVSource};

use super::frame::I420Frame;
use super::limits::stream_allowed;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum VideoError {
    #[error("H.264 encoder: {0}")]
    Encoder(String),
    #[error("H.264 decoder: {0}")]
    Decoder(String),
    /// Over [`super::limits`]; the decoder was not given it.
    #[error("H.264 decoder: the picture is too large")]
    TooLarge,
    #[error("picture is {got:?}, the encoder was set up for {want:?}")]
    Size { got: (u32, u32), want: (u32, u32) },
    #[error("camera: {0}")]
    Camera(String),
}

/// How to encode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderSettings {
    /// Even.
    pub width: u32,
    /// Even.
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u32,
}

/// One encoded access unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedFrame {
    /// Annex-B.
    pub data: Vec<u8>,
    /// An IDR (with SPS and PPS).
    pub key: bool,
    pub width: u32,
    pub height: u32,
}

/// An H.264 encoder for one picture size.
pub struct H264Encoder {
    inner: Encoder,
    settings: EncoderSettings,
    frames: u64,
}

impl std::fmt::Debug for H264Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("H264Encoder")
            .field("settings", &self.settings)
            .field("frames", &self.frames)
            .finish_non_exhaustive()
    }
}

impl H264Encoder {
    pub fn new(settings: EncoderSettings) -> Result<Self, VideoError> {
        let level = if settings.width.max(settings.height) <= 640 {
            Level::Level_3_0
        } else {
            Level::Level_4_0
        };
        let config = EncoderConfig::new()
            .usage_type(UsageType::CameraVideoRealTime)
            .profile(Profile::Baseline)
            .level(level)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(settings.bitrate_bps.max(50_000)))
            .max_frame_rate(FrameRate::from_hz(f32::from(
                settings.fps.clamp(1, 240) as u16
            )))
            // Rate control holds the bitrate only when it may skip a frame now and then (a skipped
            // frame sends nothing; the RTP sequence has no hole).
            .skip_frames(true)
            .num_threads(1);
        let inner = Encoder::with_api_config(OpenH264API::from_source(), config)
            .map_err(|e| VideoError::Encoder(e.to_string()))?;
        Ok(Self {
            inner,
            settings,
            frames: 0,
        })
    }

    pub fn settings(&self) -> EncoderSettings {
        self.settings
    }

    /// Encodes one picture of the configured size. `force_key` makes it an IDR (the first one is
    /// always one). `None` when the encoder produced nothing for this picture.
    pub fn encode(
        &mut self,
        frame: &I420Frame,
        force_key: bool,
    ) -> Result<Option<EncodedFrame>, VideoError> {
        let want = (self.settings.width, self.settings.height);
        let got = (frame.width(), frame.height());
        if got != want {
            return Err(VideoError::Size { got, want });
        }
        if force_key {
            self.inner.force_intra_frame();
        }
        let cw = frame.chroma_width() as usize;
        let src = YUVSlices::new(
            (frame.y(), frame.u(), frame.v()),
            (frame.width() as usize, frame.height() as usize),
            (frame.width() as usize, cw, cw),
        );
        let bs = self
            .inner
            .encode(&src)
            .map_err(|e| VideoError::Encoder(e.to_string()))?;
        let kind = bs.frame_type();
        let data = bs.to_vec();
        self.frames += 1;
        if data.is_empty() || matches!(kind, FrameType::Skip | FrameType::Invalid) {
            return Ok(None);
        }
        Ok(Some(EncodedFrame {
            key: kind == FrameType::IDR,
            data,
            width: got.0,
            height: got.1,
        }))
    }
}

/// An H.264 decoder, for streams within [`super::limits`].
pub struct H264Decoder {
    inner: Decoder,
}

impl std::fmt::Debug for H264Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("H264Decoder").finish_non_exhaustive()
    }
}

impl H264Decoder {
    pub fn new() -> Result<Self, VideoError> {
        let inner = Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new())
            .map_err(|e| VideoError::Decoder(e.to_string()))?;
        Ok(Self { inner })
    }

    /// Decodes one access unit (Annex-B). `None` when it gave no picture (yet).
    pub fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
        if !stream_allowed(annexb) {
            return Err(VideoError::TooLarge);
        }
        let Some(yuv) = self
            .inner
            .decode(annexb)
            .map_err(|e| VideoError::Decoder(e.to_string()))?
        else {
            return Ok(None);
        };
        let (w, h) = yuv.dimensions();
        let frame = I420Frame::from_strided(
            w as u32,
            h as u32,
            (yuv.y(), yuv.u(), yuv.v()),
            yuv.strides(),
        )
        .ok_or_else(|| VideoError::Decoder("decoded planes are too short".into()))?;
        Ok(Some(frame))
    }

    /// The pictures still held back for reordering (B-frames) at the end of a stream. Calls
    /// never need it; the video message player does.
    pub fn flush(&mut self) -> Result<Vec<I420Frame>, VideoError> {
        let rest = self
            .inner
            .flush_remaining()
            .map_err(|e| VideoError::Decoder(e.to_string()))?;
        Ok(rest
            .iter()
            .filter_map(|yuv| {
                let (w, h) = yuv.dimensions();
                I420Frame::from_strided(
                    w as u32,
                    h as u32,
                    (yuv.y(), yuv.u(), yuv.v()),
                    yuv.strides(),
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;
    use crate::video::limits::testing::sps_nal;

    #[test]
    fn the_decoder_is_not_given_a_picture_over_the_limits() {
        let mut decoder = H264Decoder::new().unwrap();
        let huge = [&[0, 0, 0, 1][..], &sps_nal(8192, 8192, 1)].concat();
        assert_eq!(decoder.decode(&huge).err(), Some(VideoError::TooLarge));
    }
}
