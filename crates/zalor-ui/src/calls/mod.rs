//! Voice and video calls: the bar and prompts, the video stage and the device settings.

pub(crate) mod call_bar;
pub mod call_devices_ui;
pub(crate) mod call_text;
pub(crate) mod call_tools;
pub(crate) mod device_test;
pub(crate) mod group_call_add;
pub(crate) mod history;
pub(crate) mod pop_out;
pub(crate) mod seats;
pub(crate) mod video_view;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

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
    /// Whether the app may use the microphone or the camera. With `true` the user is asked
    /// first if need be; with `false` it only says how that stands.
    pub access: fn(Capture, bool) -> zalor_audio::MicAccess,
    /// The system's page about this app, where permissions are changed.
    pub app_settings: fn(),
}

/// What the system asks the user about before it is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capture {
    Microphone,
    Camera,
}

static PICTURE_IN_PICTURE: AtomicBool = AtomicBool::new(false);

/// The platform shrank the app to a small floating window (Android picture in picture): a
/// running call draws only itself, its buttons being the system's.
pub fn set_picture_in_picture(on: bool) {
    PICTURE_IN_PICTURE.store(on, Ordering::Relaxed);
}

pub(crate) fn picture_in_picture() -> bool {
    PICTURE_IN_PICTURE.load(Ordering::Relaxed)
}

/// A phone's permission to show an incoming call over the whole screen, which the user can take
/// back (Android 14 and later).
#[derive(Clone, Copy, Debug)]
pub struct FullScreenCalls {
    pub allowed: fn() -> bool,
    /// The system's page where it is given.
    pub open_settings: fn(),
}

static FULL_SCREEN: OnceLock<FullScreenCalls> = OnceLock::new();

/// Installs the permission's state; later calls are ignored.
pub fn set_full_screen_calls(calls: FullScreenCalls) {
    let _ = FULL_SCREEN.set(calls);
}

/// The installed permission, `None` where there is none.
pub(crate) fn full_screen_calls() -> Option<&'static FullScreenCalls> {
    FULL_SCREEN.get()
}

/// A phone's own call handling (Android's Telecom), which the user can turn on.
#[derive(Clone, Copy, Debug)]
pub struct SystemCallHandling {
    /// Whether it is on; `None` where the phone has none.
    pub enabled: fn() -> Option<bool>,
    pub set: fn(bool),
}

static SYSTEM_CALLS: OnceLock<SystemCallHandling> = OnceLock::new();

/// Installs the switch; later calls are ignored.
pub fn set_system_call_handling(handling: SystemCallHandling) {
    let _ = SYSTEM_CALLS.set(handling);
}

pub(crate) fn system_call_handling() -> Option<&'static SystemCallHandling> {
    SYSTEM_CALLS.get()
}

/// Where a call's sound can go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioRoute {
    Earpiece,
    Speaker,
    Headset,
    Bluetooth,
}

impl AudioRoute {
    /// In the order of the platform's numbers.
    pub const ALL: [Self; 4] = [
        Self::Earpiece,
        Self::Speaker,
        Self::Headset,
        Self::Bluetooth,
    ];

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::Earpiece => "call.route_earpiece",
            Self::Speaker => "call.route_speaker",
            Self::Headset => "call.route_headset",
            Self::Bluetooth => "call.route_bluetooth",
        }
    }
}

/// The outputs of the running call, for a menu where there are more than the loudspeaker switch
/// covers.
#[derive(Clone, Copy, Debug)]
pub struct AudioRoutes {
    /// The one in use and those there are.
    pub list: fn() -> (Option<AudioRoute>, Vec<AudioRoute>),
    pub pick: fn(AudioRoute),
}

static ROUTES: OnceLock<AudioRoutes> = OnceLock::new();

/// Installs the routes; later calls are ignored.
pub fn set_audio_routes(routes: AudioRoutes) {
    let _ = ROUTES.set(routes);
}

pub(crate) fn audio_routes() -> Option<&'static AudioRoutes> {
    ROUTES.get()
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
