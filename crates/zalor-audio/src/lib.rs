//! Voice message playback.
//!
//! ```text
//! bytes -> detect -> decode (WAV, MP3) -> Pcm -> Player -> Output (cpal, or a fake in tests)
//! ```
//!
//! - [`format`]: what a file is, from its first bytes.
//! - [`decode`]: [`Pcm`] from WAV and MP3. AAC (Zalo's usual voice format), AMR and Opus in Ogg
//!   need a decoder under a licence `deny.toml` does not allow yet; they come back as
//!   [`DecodeError::Unsupported`] and the app opens them in the system's player
//!   (`docs/re/message-actions.md` §7).
//! - [`player`]: [`Player`] keeps the position, play/pause and seeking, and hands samples to an
//!   [`Output`] resampled to the device's rate.
//! - `cpal_out` (feature `cpal`): the real [`Output`].

mod decode;
mod format;
mod player;

#[cfg(feature = "cpal")]
mod cpal_out;

pub use decode::{DecodeError, Pcm, decode, peaks};
pub use format::{Format, detect};
pub use player::{FakeOutput, Feed, Output, OutputError, Player};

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
