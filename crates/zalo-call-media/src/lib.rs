//! Audio and video for Zalo 1-1 calls (`docs/re/calls.md` §5 and §9).
//!
//! Zalo calls carry Opus at 16 kHz mono in 20 ms frames (`opus/16000/1`,
//! RTP payload type 112). This crate is the audio side of a call, between the
//! sound card and [`zalo_call::relay`](../zalo_call/relay/index.html):
//!
//! ```text
//! mic device -> CaptureConverter -> PcmQueue -> AudioSender (Opus) ----> relay
//! relay -> AudioReceiver (jitter buffer, Opus, FEC/PLC) -> PcmQueue -> PlaybackConverter -> speaker
//! ```
//!
//! - [`codec`]: Opus encoder / decoder at the call's format ([`opus_pure`],
//!   pure Rust).
//! - [`jitter`]: an adaptive jitter buffer keyed by the extended RTP sequence.
//! - [`pipeline`]: [`AudioSender`] and [`AudioReceiver`], the per-20 ms steps.
//! - [`device`]: sample-format, channel and rate conversion between a device
//!   callback and the 16 kHz queues, plus [`device::FakeDevice`] for tests.
//! - `cpal_io` (feature `cpal`): real capture and playback.
//!
//! The ported behaviour (frame format, encoder settings, jitter floor) is from
//! the native engine's `audio-io.py` in zalo-for-linux; the code is new.
//!
//! Video is H.264 through `OpenH264` ([`video`]):
//!
//! ```text
//! camera -> I420Frame -> VideoSender (scale, frame rate, key frames, H.264) ----> relay
//! relay -> FrameAssembler -> VideoReceiver (H.264 decode, key frame requests) -> I420Frame -> RGBA
//! ```

pub mod adapt;
pub mod apm;
pub mod codec;
pub mod device;
pub mod jitter;
pub mod loudness;
pub mod pipeline;
pub mod queue;
pub mod resample;
pub mod video;

#[cfg(feature = "cpal")]
pub mod cpal_io;

pub use apm::{ApmConfig, ApmStats, AudioProcessor};
pub use codec::{AudioError, CHANNELS, FRAME_MS, FRAME_SAMPLES, Frame, SAMPLE_RATE};
pub use pipeline::{AudioReceiver, AudioSender};
pub use queue::PcmQueue;
