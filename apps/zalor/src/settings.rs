//! Desktop preferences, persisted as JSON in the config dir.
//!
//! A stand-in for `craft-settings` (docs/stage2-ui.md §1.4), which is deferred with the rest of
//! craft-libs. Loading never fails: a missing file gives the defaults, and a broken one is logged,
//! moved aside to `settings.json.bad` and replaced by the defaults on the next save. Saves write a
//! temporary file and rename it over the old one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "settings.json";

/// The user's desktop-integration preferences. Unknown fields are ignored and missing ones take
/// their default, so the file survives version changes in both directions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent preferences")]
pub struct Settings {
    /// Closing the window hides it to the tray (only while a tray icon is shown).
    pub close_to_tray: bool,
    /// Show desktop notifications for new messages while the window is unfocused or hidden.
    pub notifications: bool,
    /// Put the message text in notifications. Off shows only who wrote.
    pub show_preview: bool,
    /// UI zoom in percent (Ctrl +/-/0 and Settings → General).
    pub ui_zoom_percent: u16,
    /// The chat list's width in points.
    pub chat_list_width: u16,
    /// The chat-list sidebar is collapsed (Ctrl+Shift+B or the rail's toggle).
    pub sidebar_collapsed: bool,
    /// The conversation info panel is open.
    pub info_panel_open: bool,
}

impl Settings {
    /// The window's layout preferences.
    pub fn ui_prefs(&self) -> zalor_ui::UiPrefs {
        zalor_ui::UiPrefs {
            zoom: f32::from(self.ui_zoom_percent) / 100.0,
            chat_list_width: f32::from(self.chat_list_width),
            sidebar_collapsed: self.sidebar_collapsed,
            info_open: self.info_panel_open,
        }
        .sanitized()
    }

    /// Takes the window's layout preferences.
    pub fn set_ui_prefs(&mut self, prefs: zalor_ui::UiPrefs) {
        let prefs = prefs.sanitized();
        // Sanitized values are small and positive.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            self.ui_zoom_percent = (prefs.zoom * 100.0).round() as u16;
            self.chat_list_width = prefs.chat_list_width.round() as u16;
        }
        self.sidebar_collapsed = prefs.sidebar_collapsed;
        self.info_panel_open = prefs.info_open;
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            notifications: true,
            show_preview: true,
            ui_zoom_percent: 100,
            chat_list_width: 320,
            sidebar_collapsed: false,
            info_panel_open: true,
        }
    }
}

/// Where the app keeps its files.
#[derive(Clone, Debug)]
pub struct AppDirs {
    pub config: PathBuf,
    /// Per-user runtime files: the single-instance lock and socket.
    pub runtime: PathBuf,
}

impl AppDirs {
    /// `ZALOR_CONFIG_DIR` overrides the config dir (for development and tests). Otherwise
    /// `$XDG_CONFIG_HOME/zalor`, `~/Library/Application Support/io.github.tnowad.zalor` or
    /// `%APPDATA%\tnowad\zalor\config`. The runtime dir is `$XDG_RUNTIME_DIR/zalor` on Linux and the
    /// cache dir elsewhere.
    pub fn locate() -> Option<Self> {
        let project = directories::ProjectDirs::from("io.github", "tnowad", "zalor");
        let config = std::env::var_os("ZALOR_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| project.as_ref().map(|p| p.config_dir().to_owned()))?;
        let runtime = project
            .as_ref()
            .and_then(|p| p.runtime_dir().map(Path::to_owned))
            .or_else(|| project.as_ref().map(|p| p.cache_dir().to_owned()))
            .unwrap_or_else(|| config.clone());
        Some(Self { config, runtime })
    }
}

/// Reads `dir/settings.json`. Never fails; see the module docs.
pub fn load(dir: &Path) -> Settings {
    let path = dir.join(FILE_NAME);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Settings::default(),
        Err(e) => {
            log::warn!(
                "cannot read {}: {e}; using default settings",
                path.display()
            );
            return Settings::default();
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(settings) => settings,
        Err(e) => {
            let aside = path.with_extension("json.bad");
            log::warn!(
                "{} is not valid ({e}); moving it to {} and using default settings",
                path.display(),
                aside.display()
            );
            if let Err(e) = fs::rename(&path, &aside) {
                log::warn!("cannot move {} aside: {e}", path.display());
            }
            Settings::default()
        }
    }
}

/// Writes `dir/settings.json` atomically (temporary file, then rename).
pub fn save(dir: &Path, settings: &Settings) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(FILE_NAME);
    let tmp = path.with_extension("json.tmp");
    let mut json = serde_json::to_vec_pretty(settings).map_err(io::Error::other)?;
    json.push(b'\n');
    fs::write(&tmp, json)?;
    fs::rename(&tmp, &path)
}

/// Settings shared between the UI thread, the tray and the notifier. Changes are saved at once;
/// they are rare (a click in the tray menu).
#[derive(Clone, Debug)]
pub struct SharedSettings {
    inner: Arc<Mutex<Settings>>,
    /// `None` keeps the settings in memory only (no config dir).
    dir: Option<Arc<PathBuf>>,
}

impl SharedSettings {
    pub fn new(settings: Settings, dir: Option<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(settings)),
            dir: dir.map(Arc::new),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Settings> {
        // Settings are plain data; a panic elsewhere cannot leave them half-written.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self) -> Settings {
        self.lock().clone()
    }

    /// Changes the settings and saves them if anything changed. Returns the new settings.
    pub fn update(&self, f: impl FnOnce(&mut Settings)) -> Settings {
        let (changed, now) = {
            let mut guard = self.lock();
            let before = guard.clone();
            f(&mut guard);
            (*guard != before, guard.clone())
        };
        if changed && let Some(dir) = &self.dir {
            if let Err(e) = save(dir, &now) {
                log::warn!("cannot save settings to {}: {e}", dir.display());
            } else {
                log::info!("settings saved: {now:?}");
            }
        }
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zalor-settings-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn round_trip() {
        let dir = temp_dir("round-trip");
        assert_eq!(load(&dir), Settings::default());
        let settings = Settings {
            close_to_tray: false,
            notifications: true,
            show_preview: false,
            ui_zoom_percent: 120,
            chat_list_width: 360,
            sidebar_collapsed: true,
            info_panel_open: false,
        };
        save(&dir, &settings).unwrap();
        assert_eq!(load(&dir), settings);
        assert!(!dir.join("settings.json.tmp").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_and_unknown_fields() {
        let dir = temp_dir("fields");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(FILE_NAME),
            r#"{"show_preview": false, "from_the_future": 3}"#,
        )
        .unwrap();
        assert_eq!(
            load(&dir),
            Settings {
                show_preview: false,
                ..Settings::default()
            }
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ui_prefs_round_trip_and_are_sanitized() {
        let mut settings = Settings::default();
        assert_eq!(settings.ui_prefs(), zalor_ui::UiPrefs::default());
        settings.set_ui_prefs(zalor_ui::UiPrefs {
            zoom: 1.25,
            chat_list_width: 401.4,
            sidebar_collapsed: true,
            info_open: false,
        });
        assert_eq!(
            (settings.ui_zoom_percent, settings.chat_list_width),
            (125, 401)
        );
        let prefs = settings.ui_prefs();
        assert!(prefs.sidebar_collapsed && !prefs.info_open);
        assert!((prefs.zoom - 1.25).abs() < 1e-6);
        assert!((prefs.chat_list_width - 401.0).abs() < 1e-6);
        // A hand-edited file with silly values still gives a usable window.
        settings.ui_zoom_percent = 9000;
        settings.chat_list_width = 0;
        let prefs = settings.ui_prefs();
        assert!(prefs.zoom <= 3.0 && prefs.chat_list_width >= 260.0);
    }

    #[test]
    fn broken_file_is_moved_aside() {
        let dir = temp_dir("broken");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_NAME), b"{ not json").unwrap();
        assert_eq!(load(&dir), Settings::default());
        assert!(dir.join("settings.json.bad").exists());
        assert!(!dir.join(FILE_NAME).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shared_update_saves_changes() {
        let dir = temp_dir("shared");
        let shared = SharedSettings::new(Settings::default(), Some(dir.clone()));
        // No change, no file.
        shared.update(|_| {});
        assert!(!dir.join(FILE_NAME).exists());
        let now = shared.update(|s| s.notifications = false);
        assert!(!now.notifications);
        assert_eq!(load(&dir), now);
        assert_eq!(shared.get(), now);
        fs::remove_dir_all(&dir).unwrap();
    }
}
