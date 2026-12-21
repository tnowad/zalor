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

/// What a picker shows for the saved device `want`: its name when it is listed, else "Default
/// device".
fn shown_name(want: Option<&str>, available: &[String]) -> String {
    devices::resolve(want, available)
        .map_or_else(|| t("calls.default_device").to_owned(), str::to_owned)
}

/// What a picker returns.
enum Choice {
    Default,
    Device(String),
}

impl Choice {
    fn name(self) -> Option<String> {
        match self {
            Self::Default => None,
            Self::Device(n) => Some(n),
        }
    }
}

/// One picker: "Default device" and every listed device. Returns the new choice when it changed.
fn picker(
    ui: &mut Ui,
    id: &str,
    want: Option<&str>,
    available: &[String],
    enabled: bool,
    empty_text: &'static str,
) -> Option<Choice> {
    let shown = if enabled {
        shown_name(want, available)
    } else {
        t(empty_text).to_owned()
    };
    let mut picked = None;
    ui.add_enabled_ui(enabled, |ui| {
        crate::settings_ui::dropdown(ui, id, &shown, |ui| {
            let current = devices::resolve(want, available);
            if ui
                .selectable_label(current.is_none(), t("calls.default_device"))
                .clicked()
            {
                picked = Some(Choice::Default);
            }
            for name in available {
                if ui
                    .selectable_label(current == Some(name.as_str()), name)
                    .clicked()
                {
                    picked = Some(Choice::Device(name.clone()));
                }
            }
        });
    });
    picked
}

fn section(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    crate::dialogs::card(ui, title, body);
}

/// The Calls page.
pub(crate) fn calls_page(ui: &mut Ui, state: &mut PageState) {
    state.refresh();
    ui.ctx().request_repaint_after(REFRESH);
    let p = theme::palette(ui);
    let mut d = devices::current();
    let before = d.clone();
    let lists = state.shown.clone();

    section(ui, t("calls.microphone"), |ui| {
        if let Some(c) = picker(
            ui,
            "zalor-call-mic",
            d.input.as_deref(),
            &lists.mics,
            true,
            "calls.default_device",
        ) {
            d.input = c.name();
        }
        ui.checkbox(&mut d.block_without_mic, t("calls.block_without_mic"));
    });
    section(ui, t("calls.speaker"), |ui| {
        if let Some(c) = picker(
            ui,
            "zalor-call-speaker",
            d.output.as_deref(),
            &lists.speakers,
            true,
            "calls.default_device",
        ) {
            d.output = c.name();
        }
        ui.checkbox(
            &mut d.block_without_speaker,
            t("calls.block_without_speaker"),
        );
    });
    section(ui, t("calls.camera"), |ui| {
        if let Some(c) = picker(
            ui,
            "zalor-call-camera",
            d.camera.as_deref(),
            &lists.cameras,
            !lists.cameras.is_empty(),
            "calls.camera_empty",
        ) {
            d.camera = c.name();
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
        assert_eq!(shown_name(Some("Built-in"), &have), "Built-in");
        assert_eq!(shown_name(Some("Gone"), &have), t("calls.default_device"));
        assert_eq!(shown_name(None, &have), t("calls.default_device"));
    }
}
