//! In-app playback of Zalo video messages (MP4: H.264 video, AAC audio).
//!
//! ```text
//! file -> clip (mp4 demux) -> pipeline (H.264 / AAC decode) -> engine thread -> VideoFrame
//!                                                                  |  ^ audio clock
//!                                                                  v  |
//!                                                       zalor_audio::Feed -> Output (cpal)
//! ```
//!
//! - [`clip`]: opens the file, reads its sample tables and hands out the encoded samples.
//! - [`pipeline`]: turns samples into pictures (`OpenH264`, presentation order) and PCM
//!   (symphonia AAC-LC), and seeks to the nearest earlier key frame.
//! - [`trim`]: cuts a part out of a clip without decoding it again.
//! - [`scrub`]: takes location and device details out of a video before it is sent.
//! - [`sync`]: what to do with a decoded picture given the clock (show, wait, drop), and the
//!   master clock that follows the audio while it plays and the wall clock otherwise.
//! - [`player`]: [`VideoPlayer`], a decode thread plus the audio [`zalor_audio::Player`]; the UI
//!   asks it for the newest picture each frame.
//!
//! Nothing here opens a window, a socket or (unless the caller hands it a real
//! [`zalor_audio::Output`]) a sound device.

pub mod clip;
pub mod pipeline;
pub mod player;
pub mod poster;
mod quicktime;
pub mod scrub;
pub mod sync;
#[cfg(feature = "testing")]
pub mod testing;
pub mod trim;

pub use clip::{Clip, ClipError, ClipInfo, Opening};
pub use player::{VideoFrame, VideoPlayer};
