//! Voice and video calls: the bar and prompts, the video stage and the device settings.

pub(crate) mod call_bar;
pub mod call_devices_ui;
pub(crate) mod call_text;
pub(crate) mod group_call_add;
pub(crate) mod video_view;

use std::sync::OnceLock;

// Call controls only some platforms have (Android's loudspeaker and camera switches). The app
// installs them; a call view shows a control only when they are there.

/// What the platform can do during a call.
#[derive(Clone, Copy, Debug)]
pub struct CallControls {
    /// Whether the call plays through the loudspeaker.
    pub speaker_on: fn() -> bool,
    /// Loudspeaker, or the headset or earpiece.
    pub set_speaker: fn(bool),
    /// The other camera (front or back).
    pub flip_camera: fn(),
}

static CONTROLS: OnceLock<CallControls> = OnceLock::new();

/// Installs the controls; later calls are ignored.
pub fn set_call_controls(controls: CallControls) {
    let _ = CONTROLS.set(controls);
}

/// The installed controls, `None` on the desktop and the web.
pub fn call_controls() -> Option<&'static CallControls> {
    #[cfg(test)]
    if let Some(controls) = TEST.get() {
        return Some(controls);
    }
    CONTROLS.get()
}

// Tests give their own thread controls: the global ones would show in every other test.
#[cfg(test)]
thread_local! {
    static TEST: std::cell::Cell<Option<&'static CallControls>> = const {
        std::cell::Cell::new(None)
    };
}

#[cfg(test)]
pub(crate) fn set_test_call_controls(controls: &'static CallControls) {
    TEST.set(Some(controls));
}
