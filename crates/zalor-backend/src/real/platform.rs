//! What [`super::RealBackend`] needs from the outside world, behind one trait so tests can run it
//! without a network, a keyring or the user's data directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use zalo_client::imei::DeviceId;
use zalo_client::login::qr::QrOptions;
use zalo_client::realtime::FileQueueStore;
use zalo_client::roster::{Remembered, Roster};
use zalo_client::session::default_store;
use zalo_client::{CookieJar, ReqwestTransport, Session, Transport};
use zalo_realtime::{
    Connector, MemoryQueueStore, QueueStore, RealtimeConfig, TungsteniteConnector,
};

/// The session store, device identity, HTTP transport and websocket connector.
///
/// The storage methods block (files, the OS keyring); the backend calls them through
/// `spawn_blocking`.
pub trait Platform: Send + Sync + 'static {
    type Transport: Transport + 'static;
    type Connector: Connector + Clone;

    fn load_session(&self) -> zalo_client::Result<Option<Session>>;
    fn save_session(&self, session: &Session) -> zalo_client::Result<()>;
    fn clear_session(&self) -> zalo_client::Result<()>;

    /// The accounts remembered beside the active one (`zalo_client::roster`).
    fn remembered(&self) -> Vec<Remembered>;
    /// Keeps the active account among them, so that saving another session does not lose it;
    /// `label` names it.
    fn park_session(&self, label: &Remembered) -> zalo_client::Result<()>;
    /// Makes a remembered account the active one, parking the one that was.
    fn activate_session(&self, uid: &str) -> zalo_client::Result<()>;
    /// The active account `uid` needs no copy among the remembered ones.
    fn unpark_session(&self, uid: &str);
    /// Removes the login of a remembered account, active or not.
    fn forget_session(&self, uid: &str) -> zalo_client::Result<()>;

    /// The device identity for a new login (loaded, or created and saved).
    fn login_device(&self) -> zalo_client::Result<DeviceId>;
    /// The device a stored session was made on.
    fn session_device(&self, session: &Session) -> DeviceId;
    fn save_device(&self, device: &DeviceId) -> zalo_client::Result<()>;

    /// An HTTP transport presenting `user_agent` and keeping cookies in `jar`.
    fn transport(&self, user_agent: &str, jar: CookieJar) -> Result<Self::Transport, String>;
    fn connector(&self) -> Self::Connector;

    /// Where the realtime queue cursors of account `uid` are kept.
    fn queue_store(&self, uid: &str) -> Arc<dyn QueueStore>;
    /// Forgets the stored queue cursors of account `uid` (logout); other accounts keep theirs.
    fn clear_queue_store(&self, uid: Option<&str>);

    /// Where Sync V2 keeps the account's identity key (`sync2.json`) and the synced history
    /// (`history/<uid>/`): the data directory, next to the session.
    fn sync_root(&self) -> zalo_client::Result<PathBuf>;

    /// Where the E2EE key store's wrapping key lives (`real/e2ee/vault.rs`): the OS keyring. `None`
    /// (the default, and in tests unless they bring a fake) keeps the store a plain 0600 file.
    fn e2ee_keyring(&self) -> Option<Arc<dyn zalo_client::session::SecretBackend>> {
        None
    }

    /// How the queue of unsent messages paces itself.
    fn outbox_limits(&self) -> super::outbox::Limits {
        super::outbox::Limits::default()
    }

    /// Bytes per upload chunk, when that is not to be asked of the server (tests).
    fn upload_chunk(&self) -> Option<usize> {
        None
    }

    /// Knobs for the QR flow on `device`.
    fn qr_options(&self, device: &DeviceId) -> QrOptions {
        QrOptions {
            server_hints: device.server_hints,
            ..QrOptions::default()
        }
    }

    /// Where Zalo's emoji sheet is cached (`real/composer/emoji.rs`). `None` (the default, and in
    /// tests) skips fetching the sheet: emoji stay drawn with fonts.
    fn emoji_cache(&self) -> Option<zalo_client::emoji_sheet::Cache> {
        None
    }

    /// A last change to the realtime config before connecting (tests shorten timers).
    fn tune_realtime(&self, _config: &mut RealtimeConfig) {}

    /// Where "Save to Downloads" puts files: the user's downloads folder, else the home folder.
    fn downloads_dir(&self) -> Option<PathBuf> {
        // "Save file in folder" of Settings, when one is chosen.
        if let Some(dir) = super::file_prefs::current()
            .save_dir
            .filter(|d| !d.is_empty())
        {
            return Some(PathBuf::from(dir));
        }
        let dirs = directories::UserDirs::new()?;
        default_downloads(
            dirs.download_dir(),
            dirs.home_dir(),
            Path::new("/.flatpak-info").exists(),
        )
    }

    /// Where files opened with the system's app are downloaded first.
    fn open_dir(&self) -> PathBuf {
        super::files::temp::private_dir()
    }

    /// The folders that hold only passing copies (videos for the in-app player, files being
    /// opened): emptied at sign-out and at start-up ([`super::files::sign_out`]).
    fn temp_dirs(&self) -> Vec<PathBuf> {
        vec![self.open_dir()]
    }

    /// Removes what copies of the app that are gone left of their passing copies.
    fn sweep_temp(&self) {}

    /// Folders of copies made for, or taken from, other apps: emptied at sign-out only, as
    /// their owner expires them itself (Android's `cacheDir/shared`, `FileActions.java`).
    fn handoff_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// Where calendar files of reminders are written (`zalor_ui::files`).
    fn reminder_dir(&self) -> Option<PathBuf> {
        None
    }

    /// zalor's cache directory (pictures and the "not found" list, shared by the accounts).
    /// `None` (the default, and in tests unless they bring their own) leaves it alone.
    fn cache_dir(&self) -> Option<PathBuf> {
        None
    }

    /// Forgets the in-memory list of URLs that answered "not found".
    fn forget_failed_urls(&self) {}

    /// Opens `path` with the system's default app (a video in the video player, ...).
    fn open_path(&self, path: &Path) -> Result<(), String> {
        open_with_system(path)
    }
}

/// The downloads folder, else the home folder. In a sandbox the home folder is thrown away when
/// the app quits, so nothing is saved there: better to say that it cannot be.
fn default_downloads(download: Option<&Path>, home: &Path, sandboxed: bool) -> Option<PathBuf> {
    match download {
        Some(dir) if !(sandboxed && dir == home) => Some(dir.to_path_buf()),
        _ => (!sandboxed).then(|| home.to_path_buf()),
    }
}

/// Hands `path` to the desktop's opener (`ShellExecute`, `open`, `xdg-open`) without waiting for
/// it. The path is a received file's name: it must never pass through a command interpreter
/// (`cmd /C start` would run `a&calc.pdf`).
#[cfg(target_os = "android")]
pub fn open_with_system(path: &Path) -> Result<(), String> {
    let opener = FILE_OPENER.get().ok_or("this app cannot open files")?;
    opener(path);
    Ok(())
}

/// How the Android app hands a file to another app (an intent, which only it can send).
#[cfg(target_os = "android")]
static FILE_OPENER: std::sync::OnceLock<fn(&Path)> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
pub fn set_file_opener(opener: fn(&Path)) {
    let _ = FILE_OPENER.set(opener);
}

/// Hands `path` to the desktop's opener (`ShellExecute`, `open`, `xdg-open`) without waiting for
/// it. The path is a received file's name: it must never pass through a command interpreter
/// (`cmd /C start` would run `a&calc.pdf`).
#[cfg(not(target_os = "android"))]
pub fn open_with_system(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let opened = open::that_detached(path);
    #[cfg(not(target_os = "windows"))]
    let opened = std::process::Command::new(if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    })
    .arg(path)
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .map(drop);
    opened.map_err(|e| format!("cannot open the file: {e}"))
}

fn roster() -> zalo_client::Result<Roster> {
    Ok(Roster::new(zalo_client::session::data_dir()?))
}

/// The real thing: the default session store (keyring when available), the device file, reqwest
/// and tokio-tungstenite, and the queue cursors in a file next to the session.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemPlatform;

impl Platform for SystemPlatform {
    type Transport = ReqwestTransport;
    type Connector = TungsteniteConnector;

    fn load_session(&self) -> zalo_client::Result<Option<Session>> {
        // Secrets still in the file move to the keyring (or back) first; a failure leaves the
        // session as it was, so the load below still works.
        match zalo_client::session::migrate_default() {
            Ok(zalo_client::session::Migration::Skipped(why)) => {
                log::warn!("the login stays where it was: {why}");
            }
            Ok(m) => log::info!("login storage: {m:?}"),
            Err(e) => log::warn!("login storage: {e}"),
        }
        default_store()?.load()
    }

    fn save_session(&self, session: &Session) -> zalo_client::Result<()> {
        default_store()?.save(session)
    }

    fn clear_session(&self) -> zalo_client::Result<()> {
        default_store()?.clear()
    }

    fn remembered(&self) -> Vec<Remembered> {
        roster().map(|r| r.list()).unwrap_or_default()
    }

    fn park_session(&self, label: &Remembered) -> zalo_client::Result<()> {
        roster()?.park(Some(label))
    }

    fn activate_session(&self, uid: &str) -> zalo_client::Result<()> {
        roster()?.activate(uid)
    }

    fn unpark_session(&self, uid: &str) {
        if let Err(e) = roster().and_then(|r| r.unpark(uid)) {
            log::warn!("a copy of the session is left among the other accounts: {e}");
        }
    }

    fn forget_session(&self, uid: &str) -> zalo_client::Result<()> {
        zalo_client::session::forget_account(uid)
    }

    fn login_device(&self) -> zalo_client::Result<DeviceId> {
        DeviceId::load_or_create_default().map(|(device, _)| device)
    }

    fn session_device(&self, session: &Session) -> DeviceId {
        let stored = DeviceId::default_path()
            .ok()
            .and_then(|p| DeviceId::load(&p).ok().flatten());
        DeviceId::for_session(stored, session)
    }

    fn save_device(&self, device: &DeviceId) -> zalo_client::Result<()> {
        device.save(&DeviceId::default_path()?)
    }

    fn transport(&self, user_agent: &str, jar: CookieJar) -> Result<ReqwestTransport, String> {
        ReqwestTransport::new(user_agent, &[], jar).map_err(|e| e.to_string())
    }

    fn connector(&self) -> TungsteniteConnector {
        TungsteniteConnector::new()
    }

    fn queue_store(&self, uid: &str) -> Arc<dyn QueueStore> {
        match FileQueueStore::at_default_path(uid) {
            Ok(store) => Arc::new(store),
            Err(e) => {
                log::warn!("queue cursors are kept in memory only: {e}");
                Arc::new(MemoryQueueStore::new())
            }
        }
    }

    fn sync_root(&self) -> zalo_client::Result<PathBuf> {
        zalo_client::session::data_dir()
    }

    fn qr_options(&self, device: &DeviceId) -> QrOptions {
        // Trusted-device links (`trust.json`, 0600) survive restarts, so the next login re-links.
        let trust_store = match zalo_client::login::trust::TrustStore::open_default() {
            Ok(store) => Some(Arc::new(store)),
            Err(e) => {
                log::warn!("trusted-device links are kept in memory only: {e}");
                None
            }
        };
        QrOptions {
            server_hints: device.server_hints,
            trust_store,
            ..QrOptions::default()
        }
    }

    fn emoji_cache(&self) -> Option<zalo_client::emoji_sheet::Cache> {
        zalo_client::emoji_sheet::Cache::in_default_dir()
    }

    #[cfg(not(target_os = "android"))]
    fn e2ee_keyring(&self) -> Option<Arc<dyn zalo_client::session::SecretBackend>> {
        Some(Arc::new(zalo_client::session::KeyringBackend::default()))
    }

    /// The files sealed by the Android Keystore stand in for a keyring.
    #[cfg(target_os = "android")]
    fn e2ee_keyring(&self) -> Option<Arc<dyn zalo_client::session::SecretBackend>> {
        match zalo_client::seal::SealedSecrets::installed() {
            Ok(sealed) => sealed.map(|s| Arc::new(s) as _),
            Err(e) => {
                log::warn!("no sealed storage: {e}");
                None
            }
        }
    }

    fn clear_queue_store(&self, uid: Option<&str>) {
        let removed = zalo_client::session::data_dir()
            .and_then(|root| FileQueueStore::remove_account(&root, uid));
        if let Err(e) = removed {
            log::warn!("cannot remove the queue cursors: {e}");
        }
    }

    fn sweep_temp(&self) {
        super::files::temp::sweep();
    }

    #[cfg(target_os = "android")]
    fn handoff_dirs(&self) -> Vec<PathBuf> {
        // `android_main` points this at `Context.getCacheDir()`.
        std::env::var_os("XDG_CACHE_HOME").map_or_else(Vec::new, |cache| {
            let shared = PathBuf::from(cache).join("shared");
            vec![shared.join("in"), shared.join("out")]
        })
    }

    fn reminder_dir(&self) -> Option<PathBuf> {
        Some(zalor_ui::calendar_dir())
    }

    fn cache_dir(&self) -> Option<PathBuf> {
        zalo_client::accounts::cache_dir()
    }

    fn forget_failed_urls(&self) {
        if let Some(cache) = super::files::resp_cache::RespCache::global() {
            cache.clear();
        }
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use zalo_client::http::Transport;

    /// Pictures, files and videos on desktop and Android are fetched through this transport,
    /// whose downloads keep away from this machine and its network.
    #[tokio::test]
    async fn the_apps_downloads_refuse_local_addresses() {
        let transport = SystemPlatform
            .transport("zalor test", CookieJar::new())
            .expect("a transport");
        let url = url::Url::parse("http://127.0.0.1:9/picture.jpg").expect("a URL");
        let dest = std::env::temp_dir().join(format!("zalor-guard-{}", std::process::id()));
        let secs = std::time::Duration::from_secs(5);
        let picture = transport
            .get_bytes_progress(url.clone(), secs, 100, &|_, _| {})
            .await
            .expect_err("refused");
        let video = transport
            .download(url, secs, &dest, 100, &|_, _| {})
            .await
            .expect_err("refused");
        for error in [picture, video] {
            assert!(error.to_string().contains("refused"), "{error}");
        }
        assert!(!dest.exists());
    }
}

#[cfg(test)]
mod downloads_tests {
    use super::*;

    #[test]
    fn nothing_is_saved_into_a_sandboxs_throwaway_home() {
        let (home, down) = (Path::new("/home/a"), Path::new("/home/a/Down"));
        assert_eq!(default_downloads(Some(down), home, true), Some(down.into()));
        assert_eq!(default_downloads(None, home, false), Some(home.into()));
        assert_eq!(default_downloads(None, home, true), None);
        assert_eq!(default_downloads(Some(home), home, true), None);
    }
}
