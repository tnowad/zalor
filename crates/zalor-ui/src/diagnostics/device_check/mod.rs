//! "Check this device" (Settings, Help, Diagnostics): a guided run over what only a real phone
//! or computer can show. Nothing in it contacts Zalo or reads anything of an account, so it
//! works signed out, and its report holds no name, message, number or id.
//!
//! The platform's part is a [`DeviceProbe`] the app registers; without one (a computer) only
//! the steps that need none are offered.

mod page;
mod report;
mod sound;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

pub(crate) use page::{Run, show};
#[cfg(any(target_os = "android", test))]
pub(crate) use sound::background_clip;
pub(crate) use sound::take_control;

/// Something a device may or may not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Camera,
    Fingerprint,
    /// A Bluetooth headset connected now.
    Headset,
}

/// What has come back from the things the check started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answers {
    /// The test notification's button was pressed.
    pub button: bool,
    /// Its reply field was sent. What was typed is not kept.
    pub reply: bool,
    /// The test reminder arrived, this many seconds after it was due.
    pub alarm_late_s: Option<u64>,
    /// The fingerprint prompt ended: passed or not.
    pub finger: Option<bool>,
}

/// What an app's platform does for the check.
pub trait DeviceProbe: Send + Sync {
    /// Model and system version, as `Pixel 7, Android 14 (API 34)`.
    fn system(&self) -> String;
    fn has(&self, part: Part) -> bool;
    /// Posts a notification with a button and a reply field. False: notifications are off.
    fn post_notification(&self, title: &str, text: &str, button: &str, reply: &str) -> bool;
    /// A reminder in one minute, shown also with the app closed. False: notifications are off.
    fn set_alarm(&self, title: &str, text: &str) -> bool;
    fn answers(&self) -> Answers;
    fn ask_finger(&self, title: &str, cancel: &str);
    /// Whether something sealed with the key store opens again; `None` without one.
    fn check_keys(&self) -> Option<bool>;
    /// Opens a camera and counts its pictures until [`Self::stop_camera`].
    fn start_camera(&self);
    fn camera_pictures(&self) -> u32;
    fn stop_camera(&self);
    /// Opens the system's share sheet with `text`.
    fn share_text(&self, text: &str);
    /// Forgets what came back before, for a check from the start.
    fn reset(&self);
}

static PROBE: OnceLock<Arc<dyn DeviceProbe>> = OnceLock::new();

pub fn set_device_probe(probe: Arc<dyn DeviceProbe>) {
    let _ = PROBE.set(probe);
}

fn probe() -> Option<Arc<dyn DeviceProbe>> {
    // A test's own, so that no other test on the process sees it.
    #[cfg(test)]
    if let Some(probe) = tests::PROBE.with_borrow(Clone::clone) {
        return Some(probe);
    }
    PROBE.get().cloned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Start,
    Frames,
    Keys,
    Sound,
    Background,
    Headset,
    Notification,
    Alarm,
    Keyboard,
    Back,
    Picker,
    Camera,
    Share,
    Finger,
    Drag,
}

impl Step {
    const ALL: [Self; 15] = [
        Self::Start,
        Self::Frames,
        Self::Keys,
        Self::Sound,
        Self::Background,
        Self::Headset,
        Self::Notification,
        Self::Alarm,
        Self::Keyboard,
        Self::Back,
        Self::Picker,
        Self::Camera,
        Self::Share,
        Self::Finger,
        Self::Drag,
    ];

    /// The name in the saved results and the language keys (`devcheck.<key>`).
    const fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Frames => "frames",
            Self::Keys => "keys",
            Self::Sound => "sound",
            Self::Background => "background",
            Self::Headset => "headset",
            Self::Notification => "notification",
            Self::Alarm => "alarm",
            Self::Keyboard => "keyboard",
            Self::Back => "back",
            Self::Picker => "picker",
            Self::Camera => "camera",
            Self::Share => "share",
            Self::Finger => "finger",
            Self::Drag => "drag",
        }
    }

    /// The heading of its entry in `docs/live-checks.md`, and its name in the report.
    const fn heading(self) -> &'static str {
        match self {
            Self::Start => "Start time",
            Self::Frames => "Drawing speed",
            Self::Keys => "Key storage",
            Self::Sound => "Sound and microphone",
            Self::Background => "Voice message in the background",
            Self::Headset => "Bluetooth headset",
            Self::Notification => "Notification with buttons and reply",
            Self::Alarm => "Reminder with the app closed",
            Self::Keyboard => "Keyboard and edges",
            Self::Back => "Back gesture",
            Self::Picker => "File and photo picker",
            Self::Camera => "Camera",
            Self::Share => "Sharing to zalor",
            Self::Finger => "Fingerprint",
            Self::Drag => "Drag",
        }
    }

    /// Whether it means something here: with no probe, only what a computer can do.
    fn offered(self, probe: bool) -> bool {
        match self {
            Self::Frames | Self::Picker | Self::Drag => true,
            Self::Sound => probe || !cfg!(target_arch = "wasm32"),
            _ => probe,
        }
    }

    /// The part without which the step is left out.
    const fn needs(self) -> Option<Part> {
        match self {
            Self::Headset => Some(Part::Headset),
            Self::Camera => Some(Part::Camera),
            Self::Finger => Some(Part::Fingerprint),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Worked,
    Failed,
    Skipped,
    /// The device has no such thing.
    Absent,
}

impl Outcome {
    const fn word(self) -> &'static str {
        match self {
            Self::Worked => "worked",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Absent => "not on this device",
        }
    }

    fn read(word: &str) -> Option<Self> {
        [Self::Worked, Self::Failed, Self::Skipped, Self::Absent]
            .into_iter()
            .find(|o| o.word() == word)
    }
}

/// The frame in which the back step last waited for a back gesture.
static WAITS_FOR_BACK: AtomicU64 = AtomicU64::new(u64::MAX);
static BACK_SEEN: AtomicU64 = AtomicU64::new(0);

fn wait_for_back(ctx: &egui::Context) {
    WAITS_FOR_BACK.store(ctx.cumulative_pass_nr(), Ordering::Relaxed);
}

/// A back gesture while the back step is on screen belongs to it: nothing else closes.
pub(crate) fn take_back(ctx: &egui::Context) -> bool {
    let waited = WAITS_FOR_BACK.swap(u64::MAX, Ordering::Relaxed);
    let on_screen = waited != u64::MAX && ctx.cumulative_pass_nr().saturating_sub(waited) <= 2;
    if on_screen {
        BACK_SEEN.fetch_add(1, Ordering::Relaxed);
    }
    on_screen
}

/// What the sharing step hands to the system's share sheet. Text, since zalor takes no file of
/// its own back (`FileActions.foreign`).
const SHARED_WORDS: &str = "zalor device check";
static SHARE_CAME_BACK: AtomicU64 = AtomicU64::new(0);

/// Whether what was shared to zalor is the check's own text come back; then it is for no chat.
pub(crate) fn take_shared(files: &[std::path::PathBuf], text: Option<&str>) -> bool {
    let ours = files.is_empty() && text == Some(SHARED_WORDS);
    if ours {
        SHARE_CAME_BACK.fetch_add(1, Ordering::Relaxed);
    }
    ours
}
