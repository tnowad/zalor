//! Settings > Calls: the microphone, speaker/headphone and camera pickers, as in Zalo PC's call
//! settings (`CallSetting` component, compact-app-pc.js @18905000..18915000).
//!
//! Zalo PC lists "Default device" first and then every device the native call engine reports
//! (`getDeviceList`: `otherAudInputDevice`, `otherAudOutputDevice`, `otherVidDevice`); the camera
//! picker is disabled and reads "Not available" (`STR_VIDEO_CALL_CAMERA_EMPTY`) when there is no
//! camera. Under the microphone and the speaker sit the tick boxes "Do not receive call on this
//! device when there is no microphone / speaker detected". Every change is saved at once
//! (`setDevicesSettings`). There is no microphone test, level meter, speaker test sound or
//! camera preview in the PC page.
//!
//! The choice lives in [`zalor_audio::devices`]; this module reads it from, and writes it to,
//! `call_devices.json` in the config directory. The device lists are re-read every few seconds
//! while the page is open, so a plugged or unplugged device shows up without reopening it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{RichText, Ui};
use zalor_audio::devices::{self, CallDevices};

use crate::components::dropdown::Dropdown;
use crate::components::section::card;
use crate::components::switch;
use crate::i18n::t;
use crate::theme;

/// How often the open page asks the system for its devices again.
const REFRESH: Duration = Duration::from_secs(3);

#[cfg(not(target_arch = "wasm32"))]
fn path() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("", "", "zalor")
        .map(|d| d.config_dir().join("call_devices.json"))
}

#[cfg(target_arch = "wasm32")]
fn path() -> Option<std::path::PathBuf> {
    None
}

/// Reads the saved choice into [`zalor_audio::devices`]; call once at start-up. A missing or
/// unreadable file means the defaults.
pub fn load() {
    let saved = path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<CallDevices>(&b).ok())
        .unwrap_or_default();
    devices::set(saved);
}

fn save(d: &CallDevices) {
    devices::set(d.clone());
    let Some(p) = path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_vec_pretty(d) {
        Ok(b) => {
            if let Err(e) = std::fs::write(&p, b) {
                log::warn!("call devices: cannot save {}: {e}", p.display());
            }
        }
        Err(e) => log::warn!("call devices: cannot encode: {e}"),
    }
}

/// The devices the system lists right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lists {
    pub mics: Vec<String>,
    pub speakers: Vec<String>,
    pub cameras: Vec<String>,
}

fn enumerate() -> Lists {
    Lists {
        mics: zalor_audio::input_devices(),
        speakers: devices::output_devices(),
        cameras: devices::cameras(),
    }
}

/// The page's own state: the last lists and when they were asked for.
#[derive(Default)]
pub(crate) struct PageState {
    lists: Arc<Mutex<Option<Lists>>>,
    shown: Lists,
    asked: Option<Instant>,
}

impl PageState {
    /// Starts a re-read when one is due and takes in a finished one.
    fn refresh(&mut self) {
        if let Some(l) = self.lists.lock().ok().and_then(|mut g| g.take()) {
            self.shown = l;
        }
        if self.asked.is_some_and(|t| t.elapsed() < REFRESH) {
            return;
        }
        self.asked = Some(Instant::now());
        let slot = self.lists.clone();
        // Probing ALSA can take a moment: not on the UI thread.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let spawned = std::thread::Builder::new()
                .name("zalor-device-list".into())
                .spawn(move || {
                    let l = enumerate();
                    if let Ok(mut g) = slot.lock() {
                        *g = Some(l);
                    }
                });
            if spawned.is_err() {
                self.asked = None;
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Ok(mut g) = slot.lock() {
            *g = Some(enumerate());
        }
    }
}

/// The listed device saved as `want`; `None` is the default one.
fn selected(want: Option<&str>, available: &[String]) -> Option<String> {
    devices::resolve(want, available).map(str::to_owned)
}

/// One picker: "Default device" and every listed device. Returns the new choice when it changed.
#[allow(clippy::option_option, reason = "unchanged, the default, or a device")]
fn picker(
    ui: &mut Ui,
    (id, name): (&str, &str),
    want: Option<&str>,
    available: &[String],
    enabled: bool,
    empty_text: &'static str,
) -> Option<Option<String>> {
    let mut options = Vec::new();
    // With nothing to pick the field says so instead.
    if enabled {
        options.push((None, t("calls.default_device")));
        options.extend(available.iter().map(|n| (Some(n.clone()), n.as_str())));
    }
    let mut chosen = selected(want, available);
    Dropdown::new(id, name)
        .width(PICKER_WIDTH)
        .enabled(enabled)
        .placeholder(t(empty_text))
        .show(ui, &options, &mut chosen)
        .then_some(chosen)
}

/// How wide a device picker is where there is room.
const PICKER_WIDTH: f32 = 320.0;

/// The Calls page.
pub(crate) fn calls_page(ui: &mut Ui, state: &mut PageState) {
    state.refresh();
    ui.ctx().request_repaint_after(REFRESH);
    let p = theme::palette(ui);
    let mut d = devices::current();
    let before = d.clone();
    let lists = state.shown.clone();

    card(ui, t("calls.microphone"), |ui| {
        if let Some(c) = picker(
            ui,
            ("zalor-call-mic", t("calls.microphone")),
            d.input.as_deref(),
            &lists.mics,
            true,
            "calls.default_device",
        ) {
            d.input = c;
        }
        let label = t("calls.block_without_mic");
        switch::setting(ui, &mut d.block_without_mic, label, None, true);
    });
    card(ui, t("calls.speaker"), |ui| {
        if let Some(c) = picker(
            ui,
            ("zalor-call-speaker", t("calls.speaker")),
            d.output.as_deref(),
            &lists.speakers,
            true,
            "calls.default_device",
        ) {
            d.output = c;
        }
        let label = t("calls.block_without_speaker");
        switch::setting(ui, &mut d.block_without_speaker, label, None, true);
    });
    card(ui, t("calls.camera"), |ui| {
        if let Some(c) = picker(
            ui,
            ("zalor-call-camera", t("calls.camera")),
            d.camera.as_deref(),
            &lists.cameras,
            !lists.cameras.is_empty(),
            "calls.camera_empty",
        ) {
            d.camera = c;
        }
    });
    ui.label(
        RichText::new(t("calls.note"))
            .size(12.0)
            .color(p.text_secondary),
    );
    if d != before {
        save(&d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_device_that_is_gone_shows_as_the_default() {
        let have = vec!["Built-in".to_owned()];
        assert_eq!(
            selected(Some("Built-in"), &have).as_deref(),
            Some("Built-in")
        );
        assert_eq!(selected(Some("Gone"), &have), None);
        assert_eq!(selected(None, &have), None);
    }
}
