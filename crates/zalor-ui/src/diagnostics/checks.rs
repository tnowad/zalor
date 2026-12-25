//! The self-checks: what this device allows zalor to do. None of them opens a microphone
//! or a camera, asks for a permission or talks to Zalo.

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// What is checked, in the order shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckId {
    /// The system keyring, or the Android Keystore.
    Keyring,
    Folders,
    Notifications,
    Microphone,
    Camera,
    /// Messages arriving while the window is closed.
    Background,
    /// The system's battery restrictions (Android).
    Battery,
}

impl CheckId {
    pub(crate) fn label(self) -> &'static str {
        crate::i18n::t(match self {
            Self::Keyring => "diag.check.keyring",
            Self::Folders => "diag.check.folders",
            Self::Notifications => "diag.check.notifications",
            Self::Microphone => "diag.check.microphone",
            Self::Camera => "diag.check.camera",
            Self::Background => "diag.check.background",
            Self::Battery => "diag.check.battery",
        })
    }

    /// The name in the report, which is in English.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Keyring => "keyring",
            Self::Folders => "writable folders",
            Self::Notifications => "notifications",
            Self::Microphone => "microphone",
            Self::Camera => "camera",
            Self::Background => "background delivery",
            Self::Battery => "battery limits",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    /// Works with a limit, or is switched off.
    Limited,
    Problem,
    /// This system cannot tell.
    Unknown,
}

impl Status {
    pub(crate) fn label(self) -> &'static str {
        crate::i18n::t(match self {
            Self::Ok => "diag.status.ok",
            Self::Limited => "diag.status.limited",
            Self::Problem => "diag.status.problem",
            Self::Unknown => "diag.status.unknown",
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Limited => "limited",
            Self::Problem => "problem",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Check {
    pub id: CheckId,
    pub status: Status,
}

impl Check {
    pub fn new(id: CheckId, status: Status) -> Self {
        Self { id, status }
    }
}

/// What only the app knows about its system.
pub trait Probe: Send + Sync {
    /// The system's name and version, with nothing about the machine or its user.
    fn system(&self) -> String;
    /// May block; called off the UI thread.
    fn checks(&self) -> Vec<Check>;
}

static PROBE: OnceLock<Arc<dyn Probe>> = OnceLock::new();

/// Call once, at start.
pub fn set_probe(probe: Arc<dyn Probe>) {
    let _ = PROBE.set(probe);
}

pub(crate) fn system() -> String {
    PROBE.get().map_or_else(
        || format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        |p| p.system(),
    )
}

/// Whether a file can be made and removed in `dir`.
pub fn writable(dir: &Path) -> bool {
    let probe = dir.join(".zalor-write-check");
    let done = super::private(&probe, false).and_then(|mut f| f.write_all(b"ok"));
    let _ = std::fs::remove_file(&probe);
    done.is_ok()
}

fn found(devices: usize) -> Status {
    if devices == 0 {
        Status::Problem
    } else {
        Status::Ok
    }
}

/// Every check: what is known here, replaced by the app's answer where it gives one. Blocks.
pub(crate) fn run() -> Vec<Check> {
    let mut all = vec![
        Check::new(
            CheckId::Folders,
            match super::dir() {
                Some(dir) if writable(&dir) => Status::Ok,
                Some(_) => Status::Problem,
                None => Status::Unknown,
            },
        ),
        Check::new(
            CheckId::Microphone,
            found(zalor_audio::input_devices().len()),
        ),
        Check::new(
            CheckId::Camera,
            found(zalor_audio::devices::cameras().len()),
        ),
    ];
    if let Some(probe) = PROBE.get() {
        for check in probe.checks() {
            all.retain(|c| c.id != check.id);
            all.push(check);
        }
    }
    all.sort_by_key(|c| c.id);
    all
}
