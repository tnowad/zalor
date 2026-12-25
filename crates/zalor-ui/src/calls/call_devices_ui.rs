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
//! `call_devices.json` in the config directory. zalor adds a check before a call
//! (`crate::calls::device_test`). The device lists are re-read every few seconds
//! while the page is open, so a plugged or unplugged device shows up without reopening it.

use crate::components::button::Button;
use crate::tokens::text;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{RichText, Ui};
use zalor_audio::devices::{self, CallDevices};
use zalor_model::VideoFeed;

use crate::calls::device_test::{DeviceTest, Has};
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
                log::warn!(
                    "call devices: cannot save {}: {e}",
                    zalo_redact::file_label(&p)
                );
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
    pub(crate) test: DeviceTest,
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
    let names: Vec<String> = available
        .iter()
        .map(|n| crate::system_line::sentence(n))
        .collect();
    // With nothing to pick the field says so instead.
    if enabled {
        options.push((None, t("calls.default_device")));
        // A phone's cameras have the app's own names; a computer's devices keep theirs.
        options.extend(
            available
                .iter()
                .zip(&names)
                .map(|(n, shown)| (Some(n.clone()), shown.as_str())),
        );
    }
    // A saved device that is not listed stays chosen, under the default's name, so that picking
    // "Default device" forgets it.
    let mut chosen = want.map(str::to_owned);
    let placeholder = if enabled {
        "calls.default_device"
    } else {
        empty_text
    };
    Dropdown::new(id, name)
        .width(PICKER_WIDTH)
        .enabled(enabled)
        .placeholder(t(placeholder))
        .show(ui, &options, &mut chosen)
        .then_some(chosen)
}

/// How wide a device picker is where there is room.
const PICKER_WIDTH: f32 = 320.0;

/// The Calls page.
pub(crate) fn calls_page(ui: &mut Ui, state: &mut PageState, feed: &VideoFeed) {
    state.refresh();
    ui.ctx().request_repaint_after(REFRESH);
    let p = theme::palette(ui);
    let mut d = devices::current();
    let before = d.clone();
    let lists = state.shown.clone();

    // Phones have no rail with its Tools menu: the history is reached from here too.
    card(ui, t("calls.history"), |ui| {
        if Button::secondary(t("common.open")).show(ui).clicked() {
            crate::calls::history::request(ui.ctx());
        }
    });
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
            if crate::desktop_facts::in_flatpak() {
                "sec_fp.camera_empty"
            } else {
                "calls.camera_empty"
            },
        ) {
            d.camera = c;
        }
    });
    let has = Has {
        mic: !lists.mics.is_empty(),
        speaker: !lists.speakers.is_empty(),
        camera: !lists.cameras.is_empty(),
    };
    state.test.show(ui, feed, has);
    ui.label(
        RichText::new(t("calls.note"))
            .size(crate::theme::scaled(text::CAPTION))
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
    fn a_saved_device_that_is_gone_shows_as_the_default_and_can_be_forgotten() {
        let have = vec!["Built-in".to_owned()];
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut picked = None;
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut found = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                let ids = ("mic", "Microphone");
                let choice = picker(ui, ids, Some("Gone"), &have, true, "calls.default_device");
                picked = choice.or(picked.take());
            });
            output.textures_delta.clear();
            for s in &output.shapes {
                if let egui::Shape::Text(text) = &s.shape
                    && text.galley.text() == t("calls.default_device")
                {
                    found.push(text.pos + text.galley.rect.center().to_vec2());
                }
            }
            (found, picked.clone())
        };
        let click = |at, pressed| {
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(Vec::new());
        let (shown, _) = frame(Vec::new());
        assert_eq!(shown.len(), 1, "the field says Default device");
        frame(click(shown[0], true));
        frame(click(shown[0], false));
        frame(Vec::new());
        let (shown, choice) = frame(Vec::new());
        assert_eq!(choice, None, "nothing is changed by itself");
        let item = shown[shown.len() - 1];
        frame(click(item, true));
        let (_, choice) = frame(click(item, false));
        assert_eq!(choice, Some(None));
    }
}
