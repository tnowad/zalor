//! The call devices the user picked in Settings > Calls, shared by the call code, the voice
//! recorder and voice playback.
//!
//! Zalo PC keeps the choice per account (`getDevicesSettings` / `setDevicesSettings`, keys
//! `audioInput`, `audioOutput`, `videoInput`, plus `receiveCallWhileNoMicrophoneDetected` and
//! `receiveCallWhileNoSpeakerDetected` in `getCallAdvancedSettings`); zalor keeps one choice per
//! install, in a file next to the other settings. A device is stored by name; `None` is "Default
//! device" (`STR_DEFAULT_DEVICE`). A saved device that is no longer plugged in falls back to the
//! default one without forgetting the choice, so it comes back when the device does.

use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

/// The picked devices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallDevices {
    /// Microphone (`audioInput`); `None` is the default device.
    pub input: Option<String>,
    /// Speaker or headphones (`audioOutput`).
    pub output: Option<String>,
    /// Camera (`videoInput`).
    pub camera: Option<String>,
    /// "Do not receive call on this device when there is no microphone detected".
    pub block_without_mic: bool,
    /// "Do not receive call on this device when there is no speaker detected".
    pub block_without_speaker: bool,
}

static CURRENT: RwLock<Option<CallDevices>> = RwLock::new(None);

/// The devices in force now.
pub fn current() -> CallDevices {
    CURRENT
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

/// Replaces the devices in force (the app loads them at start-up, Settings changes them).
pub fn set(devices: CallDevices) {
    if let Ok(mut g) = CURRENT.write() {
        *g = Some(devices);
    }
}

/// `want` when it is one of `available`; otherwise `None`, meaning the default device.
pub fn resolve<'a>(want: Option<&'a str>, available: &[String]) -> Option<&'a str> {
    want.filter(|w| available.iter().any(|a| a == w))
}

/// Lists camera names for the picker. zalor-audio cannot see the camera stack (it lives in the
/// call crates), so the app registers its lister once at start-up.
pub type CameraLister = fn() -> Vec<String>;

static CAMERAS: OnceLock<CameraLister> = OnceLock::new();

/// Registers the camera lister.
pub fn set_camera_lister(lister: CameraLister) {
    let _ = CAMERAS.set(lister);
}

/// Camera names (empty when none or no lister is registered: "Not available",
/// `STR_VIDEO_CALL_CAMERA_EMPTY`).
pub fn cameras() -> Vec<String> {
    CAMERAS.get().map(|f| f()).unwrap_or_default()
}

/// Names of the output devices; none without the `cpal` feature.
pub fn output_devices() -> Vec<String> {
    #[cfg(feature = "cpal")]
    {
        crate::cpal_out::output_devices()
    }
    #[cfg(not(feature = "cpal"))]
    {
        Vec::new()
    }
}

/// The default output's name, and whether it is one only its user hears (where the system
/// tells).
pub fn default_output() -> Option<(String, bool)> {
    #[cfg(feature = "cpal")]
    {
        crate::cpal_out::default_output()
    }
    #[cfg(not(feature = "cpal"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_missing_device_falls_back_to_the_default() {
        let have = names(&["Built-in", "USB headset"]);
        assert_eq!(resolve(Some("USB headset"), &have), Some("USB headset"));
        assert_eq!(resolve(Some("Unplugged"), &have), None);
        assert_eq!(resolve(None, &have), None);
    }

    #[test]
    fn the_choice_round_trips_and_defaults_missing_keys() {
        let d = CallDevices {
            input: Some("mic".into()),
            block_without_mic: true,
            ..CallDevices::default()
        };
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<CallDevices>(&json).unwrap(), d);
        assert_eq!(
            serde_json::from_str::<CallDevices>("{}").unwrap(),
            CallDevices::default()
        );
    }

    #[test]
    fn set_replaces_the_current_choice() {
        let d = CallDevices {
            camera: Some("cam".into()),
            ..CallDevices::default()
        };
        set(d.clone());
        assert_eq!(current(), d);
        set(CallDevices::default());
    }
}
