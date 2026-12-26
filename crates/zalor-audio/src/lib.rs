//! Voice message playback.
//!
//! ```text
//! bytes -> detect -> decode (WAV, MP3, AAC, M4A, Ogg Opus) -> Pcm -> Player -> Output (cpal, or a fake in tests)
//! ```
//!
//! - [`format`]: what a file is, from its first bytes.
//! - [`decode`]: [`Pcm`] from WAV, MP3, AAC (ADTS and MP4/M4A, AAC-LC through symphonia),
//!   and Opus in Ogg (`ogg` + `opus-pure`). AMR (no permissive decoder), Ogg Vorbis, HE-AAC and
//!   surround come back as [`DecodeError::Unsupported`] and the app opens them in the
//!   system's player (`docs/re/message-actions.md` §7).
//! - `player`: [`Player`] keeps the position, play/pause and seeking, and hands samples to an
//!   [`Output`] resampled to the device's rate.
//! - `cpal_out` (feature `cpal`): the real [`Output`].
//! - `record`: voice recording (capture buffer, level meter, MP3 encoder); `cpal_in` is the
//!   microphone.

mod aac;
mod decode;
pub mod devices;
mod format;
mod mic_access;
mod mp4_guard;
mod ogg_opus;
mod player;
mod record;
mod remote;
mod stream;
mod stretch;

#[cfg(feature = "cpal")]
mod cpal_in;
#[cfg(feature = "cpal")]
mod cpal_out;

pub use aac::{AacFrameDecoder, audio_specific_config};
pub use decode::{DecodeError, Pcm, decode, peaks};
pub use format::{Format, detect};
pub use mic_access::{MicAccess, MicGate, set_mic_gate};
pub use mp4_guard::{MAX_SAMPLES, check_mp4};
pub use player::{FakeOutput, Feed, Output, OutputError, Player};
pub use remote::{Remote, Tap};

pub use record::{
    Capture, MAX_DURATION_MS, METER_BARS, MIN_DURATION_MS, Meter, MicOpener, RecordError, Recorded,
    Recorder, Source, input_devices, release_microphones, set_mic_opener, start_recording,
};

#[cfg(feature = "cpal")]
pub use cpal_out::CpalOutput;

/// The output the app plays through: the sound card with the `cpal` feature, otherwise none.
pub fn default_output() -> Box<dyn Output> {
    #[cfg(feature = "cpal")]
    {
        Box::new(CpalOutput::default())
    }
    #[cfg(not(feature = "cpal"))]
    {
        Box::new(player::NullOutput)
    }
}
