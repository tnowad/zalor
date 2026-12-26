//! The Android side of audio and the camera (docs/android-media.md). The work is done by the
//! Java classes `MediaBridge` and `Permissions`; this module calls them.

mod audio;
mod bridge;
mod camera;
mod mic;

use zalor_audio::MicAccess;
use zalor_backend::platform_media;
use zalor_ui::{AudioRoutes, CallControls, Capture, set_audio_routes, set_call_controls};

use crate::host::Host;

/// Opens a camera outside a call, for "Check this device": `frame` is told of each picture.
/// The camera closes when what is returned is dropped.
pub(crate) fn watch_camera(mut frame: impl FnMut() + Send + 'static) -> Box<dyn Send> {
    camera::open(
        Box::new(move |_| frame()),
        Box::new(|e| log::warn!("device check: camera: {e}")),
    )
}

/// Wires the platform's microphone, call audio and camera into the app. Call once, before the backend starts.
pub(crate) fn install(host: &Host) -> Result<(), String> {
    bridge::init(host).map_err(|e| e.to_string())?;
    zalor_audio::set_mic_gate(mic_gate);
    zalor_audio::set_mic_opener(mic::open);
    platform_media::set_audio(audio::open);
    platform_media::set_camera(camera::open);
    zalor_audio::devices::set_camera_lister(camera::names);
    zalor_backend::scan_camera::register(camera_permission);
    platform_media::set_scan_controls(platform_media::ScanControls {
        prefer_back: camera::prefer_back,
        has_torch: camera::has_torch,
        set_torch: camera::set_torch,
    });
    set_call_controls(CallControls {
        speaker_on: audio::speaker_on,
        set_speaker: audio::set_speaker,
        flip_camera: camera::flip,
        access,
        app_settings,
    });
    set_audio_routes(AudioRoutes {
        list: audio::routes,
        pick: audio::pick_route,
    });
    Ok(())
}

/// Asks for the camera when a scan needs it; the user presses again once it is allowed.
fn camera_permission() -> Result<(), String> {
    match access(Capture::Camera, true) {
        MicAccess::Granted => Ok(()),
        _ => Err(zalor_ui::i18n::t("move.allow_camera").to_owned()),
    }
}

fn mic_gate() -> MicAccess {
    answer(bridge::call_int("microphoneAccess"))
}

fn access(what: Capture, ask: bool) -> MicAccess {
    let device = match what {
        Capture::Microphone => 0,
        Capture::Camera => 1,
    };
    answer(bridge::call_permission(device, ask))
}

fn app_settings() {
    if let Err(e) = bridge::call_void("openAppSettings") {
        log::error!("cannot open the app's settings: {e}");
    }
}

/// `MediaBridge`'s GRANTED, ASKING and DENIED.
fn answer(access: Result<i32, String>) -> MicAccess {
    match access {
        Ok(0) => MicAccess::Granted,
        Ok(1) => MicAccess::Asking,
        Ok(_) => MicAccess::Denied,
        Err(e) => {
            log::error!("cannot ask for the microphone: {e}");
            MicAccess::Denied
        }
    }
}
