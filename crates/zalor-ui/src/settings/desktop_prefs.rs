//! What the desktop app adds to the preferences and to Settings: notification sounds per kind,
//! global shortcuts and the check for new versions. The app crate does the work and reports it
//! through [`crate::DesktopHooks::desktop_info`]; without it (web, Android) nothing is shown.

use serde::{Deserialize, Serialize};

/// The sound of one kind of notification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SoundChoice {
    /// The two rising notes (or the desktop's own message sound).
    #[default]
    Chime,
    /// Two short low notes.
    Knock,
    Off,
}

impl SoundChoice {
    pub const ALL: [Self; 3] = [Self::Chime, Self::Knock, Self::Off];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Chime => "desktop.sound_chime",
            Self::Knock => "desktop.sound_knock",
            Self::Off => "desktop.sound_off",
        }
    }
}

/// One sound per kind of notification, under the main sound switch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KindSounds {
    pub direct: SoundChoice,
    pub groups: SoundChoice,
    /// Messages that mention the account or everyone.
    pub mentions: SoundChoice,
    pub reactions: SoundChoice,
    /// Reminders and birthdays.
    pub reminders: SoundChoice,
}

/// The desktop-only preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopPrefs {
    pub sounds: KindSounds,
    /// Shortcuts that work while another application has the keyboard. Off by default.
    pub global_shortcuts: bool,
    /// Look for a new version without being asked. Off by default.
    pub check_updates: bool,
}

/// Where the check for a new version is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// `url` is the release's page.
    Newer {
        version: String,
        url: String,
    },
    Failed,
}

/// Where the global shortcuts are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ShortcutStatus {
    #[default]
    Off,
    /// Waiting for the desktop (it may be asking the user).
    Starting,
    /// Registered; one line per shortcut, "what: keys".
    On(Vec<String>),
    /// This desktop offers none, or refused.
    Unavailable,
}

/// What the desktop app can do, and how it is doing. `None` where the platform has no such
/// thing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopInfo {
    pub update: Option<UpdateStatus>,
    pub shortcuts: Option<ShortcutStatus>,
}
