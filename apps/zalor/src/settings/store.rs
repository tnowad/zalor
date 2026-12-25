//! The settings file: where it is, reading and writing it, and the handle the threads share.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use zalor_ui::stored;

use super::{FILE_NAME, Settings};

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
        let config = zalo_client::accounts::config_dir()?;
        let runtime = project
            .as_ref()
            .and_then(|p| p.runtime_dir().map(Path::to_owned))
            .or_else(|| project.as_ref().map(|p| p.cache_dir().to_owned()))
            .unwrap_or_else(|| config.clone());
        Some(Self { config, runtime })
    }
}

/// Reads `dir/settings.json`, the app lock and the accounts' preferences beside it. Never
/// fails; see the module docs.
pub fn load(dir: &Path) -> Settings {
    let path = dir.join(FILE_NAME);
    // Before the settings: reading a damaged file replaces it.
    let app_lock = stored::load_lock(dir, &path);
    let mut settings: Settings = stored::load(&path);
    if settings.app_lock != app_lock {
        // The settings' copy was lost or is behind: it is written again at once.
        settings.app_lock = app_lock;
        if let Err(e) = stored::save(&path, &settings) {
            log::warn!(
                "cannot save settings to {}: {e}",
                zalo_redact::file_label(dir)
            );
        }
    }
    (settings.accounts, settings.unowned) = zalor_ui::account_prefs::load(dir);
    settings
}

/// Drops the passcode and sync note of the accounts `zalor logout --remove` removed.
pub fn forget_removed(dir: &Path, data: &Path, settings: &mut Settings) {
    let removed = zalo_client::accounts::take_removed(data);
    if removed.is_empty() {
        return;
    }
    let roster = zalo_client::roster::Roster::new(data);
    for uid in removed {
        // Signed in again since: what is there is the new sign-in's.
        if roster.active_uid().as_ref() == Some(&uid) || roster.contains(&uid) {
            continue;
        }
        settings.app_lock.remove(&uid);
        settings.sync_handled.remove(&uid);
    }
    if let Err(e) = save(dir, settings) {
        log::warn!("cannot save settings: {}", e.kind());
    }
}

/// Writes the accounts' preferences and the app lock that changed and `dir/settings.json`, each
/// atomically (temporary file, then rename) and private to the user.
pub fn save(dir: &Path, settings: &Settings) -> io::Result<()> {
    // Each is written also when an earlier one cannot be.
    let accounts = zalor_ui::account_prefs::save(
        dir,
        &settings.app_prefs().all_accounts(),
        settings.unowned.as_ref(),
    );
    // The lock first: until the settings' copy follows, its own file is what counts.
    let lock = stored::save_lock(dir, &settings.app_lock);
    stored::save(&dir.join(FILE_NAME), settings)?;
    accounts.and(lock)
}

/// Settings shared between the UI thread, the tray and the notifier. Changes are saved at once;
/// they are rare (a click in the tray menu).
#[derive(Clone, Debug)]
pub struct SharedSettings {
    inner: Arc<Mutex<Settings>>,
    /// `None` keeps the settings in memory only (no config dir).
    dir: Option<Arc<PathBuf>>,
    /// One save at a time: they share the temporary files.
    saving: Arc<Mutex<()>>,
}

impl SharedSettings {
    pub fn new(settings: Settings, dir: Option<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(settings)),
            dir: dir.map(Arc::new),
            saving: Arc::default(),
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
            let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
            // Read again: a later change may already be in, and must not be written over.
            if let Err(e) = save(dir, &self.get()) {
                log::warn!(
                    "cannot save settings to {}: {e}",
                    zalo_redact::file_label(dir)
                );
            } else {
                log::info!("settings saved");
            }
        }
        now
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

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

    /// Whatever logs the settings shows none of what they hold.
    #[test]
    fn the_settings_print_nothing_of_the_user() {
        let mut settings = Settings::default();
        settings.sync_handled.insert("123456789012345".to_owned());
        let printed = format!("{settings:?}");
        assert_eq!(printed, "Settings { .. }");
    }

    #[test]
    #[expect(clippy::too_many_lines, reason = "one literal with every preference")]
    fn round_trip() {
        let dir = temp_dir("round-trip");
        assert_eq!(load(&dir), Settings::default());
        let settings = Settings {
            gallery: zalor_ui::GalleryPrefs {
                notify: true,
                zoom: 2,
                ..zalor_ui::GalleryPrefs::default()
            },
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
            lock_after_idle: 15,
            accounts_warned: true,
            sticker_suggest: false,
            show_typing: false,
            double_click_reply: false,
            chat: zalor_ui::ChatPrefs {
                enter_sends: false,
                ..zalor_ui::ChatPrefs::default()
            },
            suggest_mentions: false,
            avatar_background: true,
            pictures_from_anywhere: true,
            look: zalor_ui::look::LookPrefs {
                accent: zalor_ui::look::Accent::Teal,
                density: zalor_ui::look::Density::Comfortable,
                backdrop: zalor_ui::look::Backdrop::Picture {
                    path: "/srv/pictures/a.jpg".into(),
                    dim: 55,
                },
            },
            chat_backdrops: [("u:9".to_owned(), zalor_ui::look::Backdrop::Pattern(1))].into(),
            access: zalor_ui::AccessPrefs {
                keys: zalor_ui::keymap::Keys(
                    [(
                        "palette".to_owned(),
                        zalor_ui::keymap::KeyChord {
                            command: true,
                            mac_ctrl: false,
                            alt: false,
                            shift: false,
                            key: "J".to_owned(),
                        },
                    )]
                    .into(),
                ),
                high_contrast: true,
                reduce_motion: true,
            },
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
            desktop_search_previews: true,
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
            desktop: zalor_ui::desktop_prefs::DesktopPrefs {
                sounds: zalor_ui::desktop_prefs::KindSounds {
                    groups: zalor_ui::desktop_prefs::SoundChoice::Off,
                    mentions: zalor_ui::desktop_prefs::SoundChoice::Knock,
                    ..zalor_ui::desktop_prefs::KindSounds::default()
                },
                global_shortcuts: true,
                check_updates: true,
            },
            emoji: zalor_ui::KeptEmoji {
                recent: vec!["\u{1f600}".into()],
                favorites: vec!["\u{2764}".into()],
            },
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
                history_max_mb: 256,
                history_max_days: 365,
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
        // Nothing says there was no app lock, so one is assumed.
        let read = load(&dir);
        assert!(read.app_lock.get("1").is_some());
        assert_eq!(
            Settings {
                app_lock: zalor_model::app_lock::LockStore::default(),
                ..read
            },
            Settings::default()
        );
        assert!(dir.join("settings.json.bad").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// One value that cannot be read used to reset every setting, the app lock with them.
    #[test]
    fn damaged_settings_keep_the_rest_and_the_app_lock() {
        let dir = temp_dir("damaged-settings");
        let mut settings = Settings {
            notifications: false,
            ui_zoom_percent: 130,
            ..Settings::default()
        };
        let entry = zalor_model::app_lock::LockEntry::with_iterations("1234", [1; 16], 2);
        settings.app_lock.set("1", entry.clone());
        save(&dir, &settings).unwrap();

        let path = dir.join(FILE_NAME);
        let text = fs::read_to_string(&path).unwrap();
        let bad = text.replace(r#""ui_zoom_percent": 130"#, r#""ui_zoom_percent": "big""#);
        assert_ne!(bad, text);
        fs::write(&path, &bad).unwrap();
        let again = load(&dir);
        assert!(!again.notifications);
        assert_eq!(again.ui_zoom_percent, 100);
        assert_eq!(again.app_lock.get("1"), Some(&entry));
        assert_eq!(
            fs::read_to_string(dir.join("settings.json.bad")).unwrap(),
            bad
        );

        fs::write(&path, b"{ not json").unwrap();
        assert_eq!(load(&dir).app_lock.get("1"), Some(&entry));
        // The settings written in their place carry the lock again.
        fs::write(dir.join("app_lock.json"), b"{ not json").unwrap();
        assert_eq!(load(&dir).app_lock.get("1"), Some(&entry));

        // Taking the passcode off holds through a later damage too.
        let mut settings = load(&dir);
        settings.app_lock.remove("1");
        save(&dir, &settings).unwrap();
        fs::write(&path, b"{ not json").unwrap();
        assert!(load(&dir).app_lock.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Changing a setting must not destroy a file that could not be read.
    #[test]
    fn a_save_keeps_a_settings_file_that_does_not_read() {
        let dir = temp_dir("save-aside");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_NAME), b"edited by hand, wrongly").unwrap();
        save(&dir, &Settings::default()).unwrap();
        assert_eq!(
            fs::read(dir.join("settings.json.bad")).unwrap(),
            b"edited by hand, wrongly"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The same for an account's own file: one bad value costs only itself.
    #[test]
    fn a_damaged_account_file_keeps_what_reads() {
        let dir = temp_dir("account-damaged");
        fs::create_dir_all(dir.join("accounts")).unwrap();
        let file = dir.join("accounts/1.json");
        let text = r#"{"favorites":["u:a"],"muted_callers":7}"#;
        fs::write(&file, text).unwrap();
        assert!(signed_in(&dir, "1").favorites.contains("u:a"));
        assert_eq!(
            fs::read_to_string(dir.join("accounts/1.json.bad")).unwrap(),
            text
        );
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

    #[test]
    fn an_account_the_command_line_removed_loses_its_passcode_entry() {
        let dir = temp_dir("removed");
        let data = dir.join("data");
        let mut settings = Settings::default();
        let entry = zalor_model::app_lock::LockEntry::with_iterations("1234", [9; 16], 10);
        for uid in ["1", "2"] {
            settings.app_lock.set(uid, entry.clone());
            settings.sync_handled.insert(uid.to_owned());
        }
        zalo_client::accounts::note_removed(&data, "2").unwrap();
        forget_removed(&dir, &data, &mut settings);
        let saved = load(&dir);
        assert!(saved.app_lock.get("1").is_some() && saved.app_lock.get("2").is_none());
        assert_eq!(saved.sync_handled, accounts(&["1"]));
        assert!(zalo_client::accounts::take_removed(&data).is_empty());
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

    /// The UI, the tray and the backup thread all save: what is on disk at the end must be
    /// what is in memory, not an older save that finished last.
    #[test]
    fn concurrent_changes_leave_the_latest_settings_on_disk() {
        let dir = temp_dir("concurrent");
        let shared = SharedSettings::new(Settings::default(), Some(dir.clone()));
        for round in 0..30 {
            std::thread::scope(|s| {
                for thread in 0..4 {
                    let shared = shared.clone();
                    s.spawn(move || {
                        shared.update(|settings| {
                            settings.sync_handled.insert(format!("{round}-{thread}"));
                        });
                    });
                }
            });
            assert_eq!(
                load(&dir).sync_handled,
                shared.get().sync_handled,
                "round {round}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
