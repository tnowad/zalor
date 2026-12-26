//! Call devices a platform provides itself, where cpal and nokhwa will not do: Android needs its
//! own audio session (echo canceller, routing) and has no nokhwa camera. The app installs them
//! once at start-up; without them the desktop's devices are used (`real::call`, [`crate::video`]).

use std::sync::OnceLock;

use zalo_call_media::PcmQueue;
use zalo_call_media::video::I420Frame;

/// Where a device reports that it failed or stopped (from any thread).
pub type ErrorSink = Box<dyn Fn(String) + Send + Sync>;

/// The errors a platform's device reports when the system refuses it the permission; the app
/// says so in its own language. `CallAudio.java` and `CameraFeed.java` send these very words.
/// The headset went away and there is no earpiece: the app holds the sound back (sent by
/// `CallAudio.java`).
pub const OUTPUT_LOST: &str = "the headset went away";

/// The system moved the call's sound to another output by itself (sent by the desktop streams).
pub const OUTPUT_MOVED: &str = "the output moved";

pub const MICROPHONE_DENIED: &str = "microphone permission denied";
pub const CAMERA_DENIED: &str = "camera permission denied";
/// Sent by a running call's device once the microphone it was refused is allowed after all.
pub const MICROPHONE_ALLOWED: &str = "microphone permission granted";

/// Opens capture and playback on the call's 16 kHz mono queues; dropping the result closes both.
/// Without `ask` the user is not asked for the microphone: they refused it in this call.
pub type AudioOpener =
    fn(mic: PcmQueue, speaker: PcmQueue, errors: ErrorSink, ask: bool) -> Box<dyn Send>;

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

/// Opens the camera and gives `frames` upright pictures; dropping the result closes it.
pub type CameraOpener =
    fn(frames: Box<dyn FnMut(I420Frame) + Send>, errors: ErrorSink) -> Box<dyn Send>;

/// What reading a code asks of the camera beyond pictures.
#[derive(Clone, Copy)]
pub struct ScanControls {
    /// Whether the next camera opened is the back one, whatever is picked for calls.
    pub prefer_back: fn(bool),
    /// Whether the open camera has a light.
    pub has_torch: fn() -> bool,
    pub set_torch: fn(bool),
}

static SCAN: OnceLock<ScanControls> = OnceLock::new();

/// Installs the platform's scan controls; call it once, with the camera.
pub fn set_scan_controls(controls: ScanControls) {
    if SCAN.set(controls).is_err() {
        log::warn!("the platform's scan controls were already set");
    }
}

pub(crate) fn scan_controls() -> Option<ScanControls> {
    SCAN.get().copied()
}

static CAMERA: OnceLock<CameraOpener> = OnceLock::new();

/// Installs the platform's camera; call it once, before the backend starts.
pub fn set_camera(opener: CameraOpener) {
    if CAMERA.set(opener).is_err() {
        log::warn!("the platform's camera was already set");
    }
}

pub(crate) fn camera() -> Option<CameraOpener> {
    CAMERA.get().copied()
}
