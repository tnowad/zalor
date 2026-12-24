//! Call devices a platform provides itself, where cpal and nokhwa will not do: Android needs its
//! own audio session (echo canceller, routing) and has no nokhwa camera. The app installs them
//! once at start-up; without them the desktop's devices are used (`real::call`, [`crate::video`]).

use std::sync::OnceLock;

use zalo_call_media::PcmQueue;

/// Where a device reports that it failed or stopped (from any thread).
pub type ErrorSink = Box<dyn Fn(String) + Send + Sync>;

/// Opens capture and playback on the call's 16 kHz mono queues; dropping the result closes both.
pub type AudioOpener = fn(mic: PcmQueue, speaker: PcmQueue, errors: ErrorSink) -> Box<dyn Send>;

static AUDIO: OnceLock<AudioOpener> = OnceLock::new();

/// Installs the platform's call audio; call it once, before the backend starts.
pub fn set_audio(opener: AudioOpener) {
    if AUDIO.set(opener).is_err() {
        log::warn!("the platform's call audio was already set");
    }
}

pub(crate) fn audio() -> Option<AudioOpener> {
    AUDIO.get().copied()
}
