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

pub(crate) const FILE_NAME: &str = "settings.json";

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
    /// Light, dark or follow the system. Applied at startup.
    pub theme: zalor_ui::ThemeChoice,
    /// The interface language's code (`en`, `vi`); empty follows the system locale.
    pub language: String,
    /// A short sound with each notification.
    pub notify_sound: bool,
    /// Announce incoming calls.
    pub notify_calls: bool,
    /// A message that mentions the account (or @All) in a muted group still notifies.
    pub notify_muted_mentions: bool,
    /// What still notifies from muted conversations, where the user chose. This and the five
    /// other account preferences below are those of `account`, kept in its own file
    /// ([`zalor_ui::account_prefs`]), not in `settings.json`.
    #[serde(skip)]
    pub mute_exceptions: zalor_ui::ExceptionList,
    /// People whose calls make no ringtone and no notification (conversation ids).
    #[serde(skip)]
    pub muted_callers: std::collections::BTreeSet<String>,
    /// The signed-in account; `None` while nobody is.
    #[serde(skip)]
    pub account: Option<String>,
    /// What [`Self::account`] said is not theirs.
    #[serde(skip)]
    pub unowned_declined: String,
    /// The other accounts' preferences.
    #[serde(skip)]
    pub accounts: std::collections::BTreeMap<String, zalor_ui::AccountPrefs>,
    /// What an earlier version kept without saying whose it is.
    #[serde(skip)]
    pub unowned: Option<zalor_ui::AccountPrefs>,
    /// No notifications during these hours.
    pub dnd: zalor_ui::DoNotDisturb,
    /// No message notifications while the desktop's own Do Not Disturb is on.
    pub follow_system_dnd: bool,
    /// Notify about messages in 1-1 chats, and in groups.
    pub notify_direct: bool,
    pub notify_groups: bool,
    /// With `show_preview`, the message text in 1-1 and in group notifications.
    pub preview_direct: bool,
    pub preview_groups: bool,
    /// Notify about reactions to my messages, and friends' birthdays.
    pub notify_reactions: bool,
    pub notify_birthdays: bool,
    /// Do not disturb until this time (ms since the epoch), set from the tray: one hour, until
    /// tomorrow morning, or `mute::FOREVER` ("Mute all"). 0 is off.
    pub dnd_until_ms: i64,
    /// Start zalor at login (the autostart entry is written by [`crate::autostart`]).
    pub autostart: bool,
    /// ... with the window closed to the tray.
    pub start_minimized: bool,
    /// What pasting copied spreadsheet cells does.
    pub sheet_paste: zalor_ui::SheetPaste,
    /// The tray icon shows the account's online or busy status.
    pub status_on_taskbar: bool,
    /// Contacts and conversations are found by the desktop's search (KDE `KRunner`, GNOME Shell).
    pub desktop_search: bool,
    /// Pause other media players while a call is connected, and resume them after it.
    pub pause_media_in_calls: bool,
    /// Engage the app lock when the desktop's screen locks (`crate::session`).
    pub lock_with_screen: bool,
    /// Stickers are suggested for the typed text.
    pub sticker_suggest: bool,
    /// Friends' typing indicators are shown.
    pub show_typing: bool,
    /// Double-clicking a message replies to it.
    pub double_click_reply: bool,
    /// `@` offers group members.
    pub suggest_mentions: bool,
    /// Enter sends, HD photos, voice messages in sequence, voice to text.
    pub chat: zalor_ui::ChatPrefs,
    /// The conversation's picture behind its messages.
    pub avatar_background: bool,
    /// The screenshot shortcuts.
    pub screenshot_keys: zalor_ui::screenshot_keys::ShotKeys,
    /// Conversations allowed to be translated by Zalo AI.
    #[serde(skip)]
    pub translate_allowed: std::collections::BTreeSet<String>,
    /// Conversations in the quick contacts strip.
    #[serde(skip)]
    pub favorites: std::collections::BTreeSet<String>,
    /// Muted conversations and when each mute ends.
    #[serde(skip)]
    pub mutes: zalor_ui::MuteList,
    /// The mutes were reconciled with the server's list once.
    #[serde(skip)]
    pub mutes_synced: bool,
    /// The "sync recent messages" suggestion is on.
    pub sync_suggest: bool,
    /// Accounts that synced here or closed the suggestion.
    pub sync_handled: std::collections::BTreeSet<String>,
    /// Message notifications are silenced until this time (Unix milliseconds), set by the
    /// "Mute notifications for 1 hour" desktop action. Zero or in the past: not muted.
    pub muted_until_ms: i64,
    /// The main window's normal placement, restored at startup.
    pub window: zalor_ui::WindowState,
    /// Keep the login secrets in the system keyring (Secret Service) instead of the session
    /// file; the file is the fallback when no keyring is available.
    pub store_in_keyring: bool,
    /// The app-lock ("Zalo Lock") passcodes by account id: a salted PBKDF2 hash each, never the
    /// passcode (see `zalor_model::app_lock`). The lockout counter is not stored.
    pub app_lock: zalor_model::app_lock::LockStore,
    /// Where files are saved, auto-download and the extensions that open without asking
    /// (Settings → Data & storage).
    pub files: zalor_model::storage::FilePrefs,
    /// The react button's default icon (empty: a like).
    pub quick_reaction: String,
    pub react_button: bool,
    /// What else the file holds is written back: what has not moved yet is not lost.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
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

    /// The preferences the Settings dialog edits.
    pub fn app_prefs(&self) -> zalor_ui::AppPrefs {
        zalor_ui::AppPrefs {
            theme: self.theme,
            language: zalor_ui::Lang::from_code(&self.language),
            notify: zalor_ui::NotifyPrefs {
                enabled: self.notifications,
                sound: self.notify_sound,
                preview: self.show_preview,
                calls: self.notify_calls,
                muted_mentions: self.notify_muted_mentions,
                dnd: self.dnd,
                follow_system_dnd: self.follow_system_dnd,
                direct: self.notify_direct,
                groups: self.notify_groups,
                preview_direct: self.preview_direct,
                preview_groups: self.preview_groups,
                reactions: self.notify_reactions,
                birthdays: self.notify_birthdays,
            },
            close_to_tray: self.close_to_tray,
            autostart: self.autostart,
            start_minimized: self.start_minimized,
            status_on_taskbar: self.status_on_taskbar,
            sheet_paste: self.sheet_paste,
            desktop_search: self.desktop_search,
            pause_media_in_calls: self.pause_media_in_calls,
            lock_with_screen: self.lock_with_screen,
            sticker_suggest: self.sticker_suggest,
            show_typing: self.show_typing,
            double_click_reply: self.double_click_reply,
            suggest_mentions: self.suggest_mentions,
            chat: self.chat,
            avatar_background: self.avatar_background,
            screenshot_keys: self.screenshot_keys,
            translate_allowed: std::sync::Arc::new(self.translate_allowed.clone()),
            favorites: std::sync::Arc::new(self.favorites.clone()),
            mutes: std::sync::Arc::new(self.mutes.clone()),
            mute_exceptions: std::sync::Arc::new(self.mute_exceptions.clone()),
            muted_callers: std::sync::Arc::new(self.muted_callers.clone()),
            mutes_synced: self.mutes_synced,
            sync_suggest: self.sync_suggest,
            sync_handled: std::sync::Arc::new(self.sync_handled.clone()),
            keyring: self.store_in_keyring,
            login_storage: login_storage(),
            app_lock: std::sync::Arc::new(self.app_lock.clone()),
            files: self.files.clone(),
            quick_reaction: self.quick_reaction.clone(),
            react_button: self.react_button,
            account: self.account.clone(),
            unowned_declined: self.unowned_declined.clone(),
            accounts: std::sync::Arc::new(self.accounts.clone()),
            unowned: self.unowned.clone().map(std::sync::Arc::new),
        }
    }

    /// Takes what the Settings dialog edited.
    pub fn set_app_prefs(&mut self, prefs: &zalor_ui::AppPrefs) {
        self.theme = prefs.theme;
        self.language = prefs
            .language
            .map(|l| l.code().to_owned())
            .unwrap_or_default();
        self.notifications = prefs.notify.enabled;
        self.notify_sound = prefs.notify.sound;
        self.show_preview = prefs.notify.preview;
        self.notify_calls = prefs.notify.calls;
        self.notify_muted_mentions = prefs.notify.muted_mentions;
        self.dnd = prefs.notify.dnd;
        self.follow_system_dnd = prefs.notify.follow_system_dnd;
        self.notify_direct = prefs.notify.direct;
        self.notify_groups = prefs.notify.groups;
        self.preview_direct = prefs.notify.preview_direct;
        self.preview_groups = prefs.notify.preview_groups;
        self.notify_reactions = prefs.notify.reactions;
        self.notify_birthdays = prefs.notify.birthdays;
        self.close_to_tray = prefs.close_to_tray;
        self.autostart = prefs.autostart;
        self.start_minimized = prefs.start_minimized;
        self.status_on_taskbar = prefs.status_on_taskbar;
        self.sheet_paste = prefs.sheet_paste;
        self.desktop_search = prefs.desktop_search;
        self.pause_media_in_calls = prefs.pause_media_in_calls;
        self.lock_with_screen = prefs.lock_with_screen;
        self.app_lock = (*prefs.app_lock).clone();
        self.files = prefs.files.clone();
        self.quick_reaction.clone_from(&prefs.quick_reaction);
        self.react_button = prefs.react_button;
        self.sticker_suggest = prefs.sticker_suggest;
        self.show_typing = prefs.show_typing;
        self.double_click_reply = prefs.double_click_reply;
        self.suggest_mentions = prefs.suggest_mentions;
        self.chat = prefs.chat;
        self.avatar_background = prefs.avatar_background;
        self.screenshot_keys = prefs.screenshot_keys;
        self.translate_allowed.clone_from(&prefs.translate_allowed);
        self.favorites.clone_from(&prefs.favorites);
        self.mutes = (*prefs.mutes).clone();
        self.mute_exceptions.clone_from(&prefs.mute_exceptions);
        self.muted_callers.clone_from(&prefs.muted_callers);
        self.mutes_synced = prefs.mutes_synced;
        self.sync_suggest = prefs.sync_suggest;
        self.sync_handled.clone_from(&prefs.sync_handled);
        self.store_in_keyring = prefs.keyring;
        self.account.clone_from(&prefs.account);
        self.unowned_declined.clone_from(&prefs.unowned_declined);
        self.accounts = (*prefs.accounts).clone();
        self.unowned = prefs.unowned.as_deref().cloned();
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

    /// Whether the timed "mute everything" is running at `now_ms`.
    pub fn paused_at(&self, now_ms: i64) -> bool {
        self.muted_until_ms > now_ms
    }

    /// The "Mute notifications for 1 hour" action: starts the mute, or lifts it when it runs.
    /// Returns whether notifications are muted afterwards.
    pub fn toggle_pause(&mut self, now_ms: i64, duration_ms: i64) -> bool {
        if self.paused_at(now_ms) {
            self.muted_until_ms = 0;
        } else {
            self.muted_until_ms = now_ms.saturating_add(duration_ms);
        }
        self.paused_at(now_ms)
    }

    /// The main window's saved placement, sanitized for use.
    pub fn window_state(&self) -> zalor_ui::WindowState {
        self.window.sanitized()
    }

    /// Stores the main window's placement (sanitized).
    pub fn set_window_state(&mut self, state: zalor_ui::WindowState) {
        self.window = state.sanitized();
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            notifications: true,
            show_preview: true,
            notify_direct: true,
            notify_groups: true,
            preview_direct: true,
            preview_groups: true,
            notify_reactions: true,
            notify_birthdays: true,
            ui_zoom_percent: 100,
            chat_list_width: 345,
            sidebar_collapsed: false,
            info_panel_open: true,
            theme: zalor_ui::ThemeChoice::System,
            language: String::new(),
            notify_sound: true,
            notify_calls: true,
            notify_muted_mentions: true,
            mute_exceptions: zalor_ui::ExceptionList::new(),
            muted_callers: std::collections::BTreeSet::new(),
            dnd: zalor_ui::DoNotDisturb::default(),
            follow_system_dnd: true,
            dnd_until_ms: 0,
            autostart: false,
            start_minimized: false,
            status_on_taskbar: false,
            sheet_paste: zalor_ui::SheetPaste::Ask,
            desktop_search: true,
            pause_media_in_calls: true,
            lock_with_screen: true,
            sticker_suggest: true,
            show_typing: true,
            double_click_reply: true,
            chat: zalor_ui::ChatPrefs::default(),
            suggest_mentions: true,
            avatar_background: false,
            screenshot_keys: zalor_ui::screenshot_keys::ShotKeys::default(),
            translate_allowed: std::collections::BTreeSet::new(),
            favorites: std::collections::BTreeSet::new(),
            mutes: zalor_ui::MuteList::default(),
            mutes_synced: false,
            sync_suggest: true,
            sync_handled: std::collections::BTreeSet::new(),
            muted_until_ms: 0,
            window: zalor_ui::WindowState::default(),
            store_in_keyring: true,
            app_lock: zalor_model::app_lock::LockStore::default(),
            files: zalor_model::storage::FilePrefs::default(),
            quick_reaction: String::new(),
            react_button: true,
            account: None,
            unowned_declined: String::new(),
            accounts: std::collections::BTreeMap::new(),
            unowned: None,
            extra: serde_json::Map::new(),
        }
    }
}

/// Where the login secrets are right now, for the Settings status line.
fn login_storage() -> zalor_ui::LoginStorage {
    use zalo_client::session::{SecretLocation, keyring_failed, login_location};
    match login_location() {
        None => zalor_ui::LoginStorage::None,
        Some(SecretLocation::Keyring) => zalor_ui::LoginStorage::Keyring,
        Some(SecretLocation::File) if keyring_failed() => {
            zalor_ui::LoginStorage::FileKeyringUnavailable
        }
        Some(SecretLocation::File) => zalor_ui::LoginStorage::File,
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

/// Reads `dir/settings.json` and the accounts' preferences beside it. Never fails; see the
/// module docs.
pub fn load(dir: &Path) -> Settings {
    let mut settings = load_app(dir);
    (settings.accounts, settings.unowned) = zalor_ui::account_prefs::load(dir);
    settings
}

fn load_app(dir: &Path) -> Settings {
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
                "{} is not valid ({}); moving it to {} and using default settings",
                path.display(),
                aside.display(),
                zalo_redact::scrub(&e.to_string())
            );
            if let Err(e) = fs::rename(&path, &aside) {
                log::warn!("cannot move {} aside: {e}", path.display());
            }
            Settings::default()
        }
    }
}

/// Writes the accounts' preferences that changed and `dir/settings.json`, each atomically
/// (temporary file, then rename).
pub fn save(dir: &Path, settings: &Settings) -> io::Result<()> {
    // The app's own settings are written also when an account's file cannot be.
    let accounts = zalor_ui::account_prefs::save(
        dir,
        &settings.app_prefs().all_accounts(),
        settings.unowned.as_ref(),
    );
    fs::create_dir_all(dir)?;
    let path = dir.join(FILE_NAME);
    let tmp = path.with_extension("json.tmp");
    let mut json = serde_json::to_vec_pretty(settings).map_err(io::Error::other)?;
    json.push(b'\n');
    fs::write(&tmp, json)?;
    // The file can hold the app-lock hash: private to the user, like the session file.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, &path)?;
    accounts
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

    /// What a later start shows once `uid` is signed in.
    fn signed_in(dir: &Path, uid: &str) -> Settings {
        let mut settings = load(dir);
        let mut prefs = settings.app_prefs();
        prefs.switch_account(Some(uid));
        settings.set_app_prefs(&prefs);
        settings
    }

    #[test]
    #[expect(clippy::too_many_lines, reason = "one literal with every preference")]
    fn round_trip() {
        let dir = temp_dir("round-trip");
        assert_eq!(load(&dir), Settings::default());
        let settings = Settings {
            close_to_tray: false,
            notifications: true,
            show_preview: false,
            notify_direct: false,
            notify_groups: true,
            preview_direct: true,
            preview_groups: false,
            notify_reactions: false,
            notify_birthdays: true,
            ui_zoom_percent: 120,
            chat_list_width: 360,
            sidebar_collapsed: true,
            info_panel_open: false,
            theme: zalor_ui::ThemeChoice::Dark,
            language: "vi".into(),
            notify_sound: false,
            notify_calls: false,
            notify_muted_mentions: false,
            muted_callers: std::collections::BTreeSet::from(["u:7".to_owned()]),
            mute_exceptions: [(
                "u:1".to_owned(),
                zalor_ui::MuteExceptions {
                    me: true,
                    all: false,
                    reminders: true,
                },
            )]
            .into(),
            pause_media_in_calls: false,
            lock_with_screen: false,
            sticker_suggest: false,
            show_typing: false,
            double_click_reply: false,
            chat: zalor_ui::ChatPrefs {
                enter_sends: false,
                ..zalor_ui::ChatPrefs::default()
            },
            suggest_mentions: false,
            avatar_background: true,
            screenshot_keys: {
                let mut keys = zalor_ui::screenshot_keys::ShotKeys::default();
                keys.capture.key = 'Q';
                keys
            },
            translate_allowed: std::collections::BTreeSet::new(),
            favorites: std::collections::BTreeSet::new(),
            dnd: zalor_ui::DoNotDisturb {
                enabled: true,
                start_minute: 23 * 60,
                end_minute: 6 * 60 + 30,
            },
            follow_system_dnd: false,
            dnd_until_ms: 1_900_000_000_000,
            autostart: true,
            start_minimized: true,
            status_on_taskbar: true,
            sheet_paste: zalor_ui::SheetPaste::Text,
            desktop_search: false,
            mutes: {
                let mut mutes = zalor_ui::MuteList::default();
                mutes.mute("g1", 1_900_000_000_000);
                mutes.mute("u2", zalor_ui::mute::FOREVER);
                mutes
            },
            mutes_synced: true,
            sync_suggest: false,
            sync_handled: std::iter::once("u1".to_owned()).collect(),
            store_in_keyring: false,
            muted_until_ms: 1_900_000_000_000,
            window: zalor_ui::WindowState {
                position: Some([120, 80]),
                size: [1440, 900],
                scale_milli: 1250,
                maximized: false,
            },
            app_lock: {
                let mut store = zalor_model::app_lock::LockStore::default();
                store.set(
                    "42",
                    zalor_model::app_lock::LockEntry::with_iterations("1234", [9; 16], 10),
                );
                store
            },
            quick_reaction: "\u{2764}".into(),
            react_button: false,
            account: Some("7".into()),
            unowned_declined: "1.0.0.0".into(),
            accounts: [(
                "8".to_owned(),
                zalor_ui::AccountPrefs {
                    favorites: ["u:8".to_owned()].into(),
                    ..zalor_ui::AccountPrefs::default()
                },
            )]
            .into(),
            unowned: None,
            extra: serde_json::Map::new(),
            files: zalor_model::storage::FilePrefs {
                auto_download: false,
                auto_download_videos: true,
                auto_download_max_mb: 100,
                save_dir: Some("/srv/zalo files".into()),
                trusted_extensions: vec!["appimage".into()],
            },
        };
        save(&dir, &settings).unwrap();
        // Private to the user, and no passcode in it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join("settings.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(
            !fs::read_to_string(dir.join("settings.json"))
                .unwrap()
                .contains("1234")
        );
        assert_eq!(
            settings.app_prefs().app_lock.get("42"),
            settings.app_lock.get("42")
        );
        assert_eq!(settings.app_prefs().files, settings.files);
        let mut copy = Settings::default();
        copy.set_app_prefs(&settings.app_prefs());
        assert_eq!(copy.files, settings.files);
        // The account's preferences are in its file, not in the app's.
        let app = fs::read_to_string(dir.join("settings.json")).unwrap();
        assert!(!app.contains("u:7") && !app.contains("u:8"), "{app}");
        assert_eq!(load(&dir).account, None);
        assert_eq!(signed_in(&dir, "7").app_prefs(), {
            let mut prefs = settings.app_prefs();
            prefs.switch_account(Some("7"));
            prefs
        });
        assert!(!dir.join("settings.json.tmp").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_hour_mute_starts_and_lifts() {
        let mut s = Settings::default();
        assert!(!s.paused_at(1_000));
        assert!(s.toggle_pause(1_000, 3_600_000));
        assert!(s.paused_at(1_000 + 3_599_999));
        assert!(!s.paused_at(1_000 + 3_600_000), "it ends by itself");
        // Toggling while it runs lifts it.
        let mut s = Settings::default();
        s.toggle_pause(0, 10);
        assert!(!s.toggle_pause(5, 10));
        assert!(!s.paused_at(5));
    }

    /// The Settings dialog's view and the stored settings convert both ways without loss, and
    /// the theme and language survive a restart (a save and a load).
    #[test]
    fn app_prefs_round_trip() {
        let dir = temp_dir("app-prefs");
        let mut settings = Settings::default();
        let mut prefs = settings.app_prefs();
        assert_eq!(prefs.theme, zalor_ui::ThemeChoice::System);
        assert_eq!(prefs.language, None);
        assert!(prefs.notify.enabled && prefs.notify.sound && prefs.close_to_tray);
        prefs.theme = zalor_ui::ThemeChoice::Light;
        prefs.language = Some(zalor_ui::Lang::Vi);
        prefs.notify.sound = false;
        prefs.notify.dnd.enabled = true;
        prefs.autostart = true;
        prefs.account = Some("1".into());
        std::sync::Arc::make_mut(&mut prefs.mutes).mute("c", 5);
        settings.set_app_prefs(&prefs);
        assert_eq!(settings.app_prefs(), prefs);
        save(&dir, &settings).unwrap();
        let again = signed_in(&dir, "1");
        let mut shown = again.app_prefs();
        shown.accounts = prefs.accounts.clone();
        assert_eq!(shown, prefs);
        assert_eq!(again.language, "vi");
        // An unknown language code falls back to the system's.
        let mut odd = again;
        odd.language = "tlh".into();
        assert_eq!(odd.app_prefs().language, None);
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
                extra: [("from_the_future".to_owned(), serde_json::json!(3))]
                    .into_iter()
                    .collect(),
                ..Settings::default()
            }
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A settings file written before window placement existed still loads, with the default
    /// placement.
    #[test]
    fn old_settings_without_window_state_loads_the_default() {
        let dir = temp_dir("old-window");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(FILE_NAME),
            r#"{"close_to_tray": false, "ui_zoom_percent": 110}"#,
        )
        .unwrap();
        let settings = load(&dir);
        assert_eq!(settings.window, zalor_ui::WindowState::default());
        assert!(!settings.close_to_tray);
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
    fn desktop_search_is_on_unless_switched_off() {
        let dir = temp_dir("desktop-search");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("settings.json"), r#"{"close_to_tray": false}"#).unwrap();
        assert!(load(&dir).desktop_search);
        assert!(load(&dir).app_prefs().desktop_search);
        fs::write(dir.join("settings.json"), r#"{"desktop_search": false}"#).unwrap();
        assert!(!load(&dir).desktop_search);
        fs::remove_dir_all(&dir).unwrap();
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

    fn accounts(uids: &[&str]) -> std::collections::BTreeSet<String> {
        uids.iter().map(|u| (*u).to_owned()).collect()
    }

    /// The settings of an earlier version, one list for whoever signed in.
    const OLD: &str = r#"{"language":"vi","mutes":{"u:a":9223372036854775807},
        "muted_callers":["u:b"],"favorites":["u:c"],"translate_allowed":["u:d"],
        "mutes_synced":true,"mute_exceptions":{"g:e":{"me":true}}}"#;

    fn old_settings(name: &str) -> PathBuf {
        let dir = temp_dir(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_NAME), OLD).unwrap();
        dir
    }

    fn migrate(dir: &Path, known: &[&str]) {
        zalor_ui::account_prefs::migrate(dir, &dir.join(FILE_NAME), &accounts(known)).unwrap();
    }

    /// Only the mutes move by themselves: an account that signed out of an earlier version may
    /// have left no trace, and the server replaces them with each account's own list.
    #[test]
    fn the_only_account_gets_the_old_mutes_and_is_asked_for_the_rest() {
        let dir = old_settings("sole");
        migrate(&dir, &["1"]);
        let mine = signed_in(&dir, "1");
        assert!(mine.mutes.is_muted("u:a", 0) && mine.mutes_synced);
        assert!(mine.favorites.is_empty() && mine.muted_callers.is_empty());
        assert!(mine.translate_allowed.is_empty() && mine.mute_exceptions.is_empty());
        // A muted chat stays quiet through the upgrade, before the user answers anything.
        let clock = crate::notify::Clock {
            now_ms: 1,
            minute_of_day: 0,
        };
        let call = |conv: &str| zalor_ui::CallTone::Ringtone {
            conv: zalor_model::ConvId::new(conv),
            group: true,
        };
        assert_eq!(
            crate::notify::tone_allowed(&mine, &call("u:a"), clock),
            None
        );
        assert!(crate::notify::tone_allowed(&mine, &call("u:z"), clock).is_some());
        let unowned = mine.unowned.clone().unwrap();
        assert!(unowned.mutes.is_empty() && !unowned.mutes_synced);
        assert!(unowned.favorites.contains("u:c") && unowned.translate_allowed.contains("u:d"));
        let mut prefs = mine.app_prefs();
        prefs.claim_unowned();
        assert!(prefs.favorites.contains("u:c") && prefs.muted_callers.contains("u:b"));
        assert!(prefs.translate_allowed.is_empty(), "asked again");
        let other = signed_in(&dir, "2");
        assert!(other.mutes.is_empty() && other.favorites.is_empty() && !other.mutes_synced);
        assert_eq!(load(&dir).language, "vi");
        assert!(
            !fs::read_to_string(dir.join(FILE_NAME))
                .unwrap()
                .contains("u:a")
        );
        // An earlier version run again, then a second account before this one starts again:
        // what it wrote is nobody's, and the account's file stays.
        fs::write(dir.join(FILE_NAME), r#"{"mutes":{"u:new":5}}"#).unwrap();
        migrate(&dir, &["1", "2"]);
        assert_eq!(signed_in(&dir, "1").mutes.len(), 1);
        assert!(signed_in(&dir, "2").mutes.is_empty());
        assert!(load(&dir).unowned.unwrap().mutes.is_muted("u:new", 0));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Whatever stops the move, the old file keeps what has not arrived.
    #[test]
    fn a_move_that_cannot_be_written_or_read_loses_nothing() {
        for (name, blocker) in [("full", "accounts"), ("damaged", "accounts/1.json")] {
            let dir = old_settings(name);
            fs::create_dir_all(dir.join(blocker).parent().unwrap()).unwrap();
            fs::write(dir.join(blocker), "{half").unwrap();
            let file = dir.join(FILE_NAME);
            let moved = zalor_ui::account_prefs::migrate(&dir, &file, &accounts(&["1"]));
            assert!(moved.is_err(), "{name}");
            assert_eq!(fs::read_to_string(&file).unwrap(), OLD, "{name}");
            // The app's own save keeps them too.
            let shared = SharedSettings::new(load(&dir), Some(dir.clone()));
            shared.update(|s| s.notify_sound = false);
            assert!(fs::read_to_string(&file).unwrap().contains("u:a"), "{name}");
            fs::remove_dir_all(&dir).unwrap();
        }
        let dir = temp_dir("half-written");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_NAME), "{\"mutes\":").unwrap();
        let moved = zalor_ui::account_prefs::migrate(&dir, &dir.join(FILE_NAME), &accounts(&["1"]));
        assert!(moved.is_err() && !dir.join("accounts").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// With two accounts nothing is shown or sent for either; a claim takes what is neither a
    /// mute nor a consent, and deletes nothing.
    #[test]
    fn with_two_accounts_the_old_lists_wait_and_consent_is_asked_again() {
        let dir = old_settings("two");
        migrate(&dir, &["1", "2"]);
        for uid in ["1", "2"] {
            let shown = signed_in(&dir, uid);
            assert!(shown.mutes.is_empty() && shown.translate_allowed.is_empty());
            assert!(shown.favorites.is_empty() && shown.muted_callers.is_empty());
            assert!(shown.app_prefs().claimable());
        }
        let shared = SharedSettings::new(signed_in(&dir, "2"), Some(dir.clone()));
        shared.update(|s| {
            let mut prefs = s.app_prefs();
            prefs.claim_unowned();
            s.set_app_prefs(&prefs);
        });
        let claimed = signed_in(&dir, "2");
        assert!(claimed.favorites.contains("u:c") && claimed.muted_callers.contains("u:b"));
        assert!(claimed.mute_exceptions.contains_key("g:e"));
        assert!(claimed.mutes.is_empty() && claimed.translate_allowed.is_empty());
        assert!(!claimed.app_prefs().claimable());
        assert!(signed_in(&dir, "1").favorites.is_empty());
        let kept = load(&dir).unowned.unwrap();
        assert!(kept.mutes.is_muted("u:a", 0) && kept.translate_allowed.contains("u:d"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_move_cut_short_is_finished_and_an_unknown_owner_gets_nothing() {
        let dir = old_settings("cut");
        // Written to the new files, not yet taken out of the old one.
        migrate(&dir, &["1"]);
        fs::write(dir.join(FILE_NAME), OLD).unwrap();
        migrate(&dir, &["1"]);
        let mine = signed_in(&dir, "1");
        assert_eq!(mine.mutes.len(), 1);
        assert_eq!(mine.unowned.unwrap().favorites, accounts(&["u:c"]));
        fs::remove_dir_all(&dir).unwrap();

        let dir = old_settings("nobody");
        // Before the move, a save of the new version keeps what is still in the old place.
        let shared = SharedSettings::new(load(&dir), Some(dir.clone()));
        shared.update(|s| s.notify_sound = false);
        assert!(
            fs::read_to_string(dir.join(FILE_NAME))
                .unwrap()
                .contains("u:a")
        );
        migrate(&dir, &[]);
        assert!(signed_in(&dir, "1").favorites.is_empty());
        assert!(load(&dir).unowned.is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_accounts_an_old_settings_file_names_are_counted() {
        let dir = temp_dir("named");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(FILE_NAME),
            r#"{"app_lock":{"1":{}},"sync_handled":["2"]}"#,
        )
        .unwrap();
        assert_eq!(
            zalor_ui::account_prefs::accounts_named(&dir, &dir.join(FILE_NAME)),
            accounts(&["1", "2"])
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
