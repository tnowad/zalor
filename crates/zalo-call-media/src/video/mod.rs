//! Video for Zalo 1-1 calls (`docs/re/calls.md` §9): H.264 Constrained Baseline out, Baseline /
//! Main / High in, carried by [`zalo_call::relay`] and [`zalo_call::video`].
//!
//! - [`frame`] has [`I420Frame`] (what the codec reads and writes), scaling, and conversion to
//!   and from RGBA, YUYV and NV12 (cameras) for the screen and the encoder.
//! - [`codec`] has [`H264Encoder`] and [`H264Decoder`] over `OpenH264` (built from source,
//!   BSD-2-Clause).
//! - [`limits`] is what a stream may ask the decoder for; [`H264Decoder`] refuses more.
//! - [`pipeline`] has [`VideoSender`] (frame rate gate, scaling to the rung, key frames on
//!   request) and [`VideoReceiver`] (frame assembly, decoding, when to ask the peer for a key
//!   frame).
//! - [`pattern`] is a synthetic test pattern, for tests and the fake backend.
//! - `camera` (feature `camera`) captures through nokhwa.

pub mod codec;
pub mod frame;
pub mod limits;
pub mod pattern;
pub mod pipeline;
pub mod yuv420;

#[cfg(feature = "camera")]
pub mod camera;
#[cfg(all(target_os = "linux", feature = "camera"))]
pub mod portal;
#[cfg(feature = "camera")]
pub mod raw;

pub use codec::{EncodedFrame, EncoderSettings, H264Decoder, H264Encoder, VideoError};
pub use frame::{I420Frame, RgbaImage};
pub use pattern::TestPattern;
pub use pipeline::{VideoReceiver, VideoSender};
