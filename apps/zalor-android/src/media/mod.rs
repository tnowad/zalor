//! The Android side of audio and the camera (docs/android-media.md). The work is done by the
//! Java classes `MediaBridge` and `Permissions`; this module calls them.

mod audio;
mod bridge;
mod camera;

use zalor_audio::MicAccess;
use zalor_backend::platform_media;
use zalor_ui::{AndroidApp, CallControls, set_call_controls};

/// Wires the platform's microphone, call audio and camera into the app. Call once, before the backend starts.
pub(crate) fn install(app: &AndroidApp) -> Result<(), String> {
    bridge::init(app).map_err(|e| e.to_string())?;
    zalor_audio::set_mic_gate(mic_gate);
    platform_media::set_audio(audio::open);
    platform_media::set_camera(camera::open);
    zalor_audio::devices::set_camera_lister(camera::names);
    set_call_controls(CallControls {
        speaker_on: audio::speaker_on,
        set_speaker: audio::set_speaker,
        flip_camera: camera::flip,
    });
    Ok(())
}

fn mic_gate() -> MicAccess {
    match bridge::call_int("microphoneAccess") {
        Ok(0) => MicAccess::Granted,
        Ok(1) => MicAccess::Asking,
        Ok(_) => MicAccess::Denied,
        Err(e) => {
            log::error!("cannot ask for the microphone: {e}");
            MicAccess::Denied
        }
    }
}
