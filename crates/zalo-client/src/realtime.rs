//! Glue between a stored [`Session`] and the `zalo-realtime` websocket client.
//!
//! [`config_from_session`] turns the session (its `zpw_ws` hosts, cookie jar
//! and stored socket settings) and the device it was made on into a
//! [`RealtimeConfig`]. [`FileQueueStore`] keeps the queue cursors (`lastId`
//! per queue) in a 0600 file next to the session, so a restart resumes the
//! queues instead of pulling them from scratch.

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;
use zalo_realtime::{QueueId, QueueStore, RealtimeConfig, SessionCheck, SessionVerdict};

use crate::api::GetMe;
use crate::codec::SessionCodec;
use crate::error::{Error, Result};
use crate::http::CookieJar;
use crate::http::{ApiClient, Transport};
use crate::imei::DeviceId;
use crate::session::{Session, data_dir, write_private_with};

/// File name of the queue cursors inside the data directory.
pub const QUEUE_FILE: &str = "queues.json";
/// Directory (inside the data directory) of the per-account cursor files.
const QUEUE_DIR: &str = "queues";

/// A [`RealtimeConfig`] for `session` on `device`:
///
/// - the `zpw_ws` URLs from the session's host map, in order;
/// - the `Cookie` header the session's jar sends to the first of them (it
///   must hold `zpw_sek`);
/// - the device's user agent, [`crate::http::DEFAULT_ZPW_VER`] and the
///   `zpw_type` the user agent names ([`DeviceId::client_info`]);
/// - the ping interval from `settings` when given, else from the socket
///   settings stored at login ([`Session::socket_settings`]), through
///   [`RealtimeConfig::apply_socket_settings`].
///
/// Everything else keeps the `zalo-realtime` defaults, including the
/// in-memory queue store; set `queue_store` to a [`FileQueueStore`] to keep
/// cursors across runs.
pub fn config_from_session(
    session: &Session,
    device: &DeviceId,
    settings: Option<&Value>,
) -> Result<RealtimeConfig> {
    let urls: Vec<String> = session
        .hosts
        .ws
        .iter()
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .collect();
    let first = urls.first().ok_or_else(|| {
        Error::Login("the session has no realtime (zpw_ws) hosts; log in again".into())
    })?;
    let url = Url::parse(first).map_err(|e| Error::Url(format!("{first}: {e}")))?;
    let jar = CookieJar::from_cookies(session.cookies.iter().cloned());
    let cookie = jar
        .cookie_header(&url)
        .filter(|_| jar.get(&url, "zpw_sek").is_some())
        .ok_or_else(|| {
            Error::Login(format!(
                "the session has no zpw_sek cookie for {}; log in again",
                url.host_str().unwrap_or(first)
            ))
        })?;
    // The one header is sent to every URL of the rotation: keep those it belongs to.
    let urls: Vec<String> = urls
        .into_iter()
        .filter(|u| Url::parse(u).is_ok_and(|u| jar.get(&u, "zpw_sek").is_some()))
        .collect();
    let info = device.client_info();
    let mut cfg = RealtimeConfig::new(
        urls,
        cookie,
        &device.user_agent,
        info.zpw_ver,
        info.zpw_type,
    );
    if let Some(s) = settings.or(session.socket_settings.as_ref()) {
        cfg.apply_socket_settings(s);
    }
    Ok(cfg)
}

/// [`config_from_session`] with a [`FileQueueStore`] at the default path for
/// the session's account.
pub fn config_with_file_queues(
    session: &Session,
    device: &DeviceId,
    settings: Option<&Value>,
) -> Result<RealtimeConfig> {
    let mut cfg = config_from_session(session, device, settings)?;
    cfg.queue_store = Arc::new(FileQueueStore::at_default_path(&session.uid)?);
    Ok(cfg)
}

/// What an authenticated HTTP call's outcome says about the session: success
/// means [`SessionVerdict::Valid`], [`Error::SessionExpired`] means
/// [`SessionVerdict::Expired`], anything else (network, server hiccup) tells
/// nothing.
pub fn session_verdict<T>(result: &Result<T>) -> SessionVerdict {
    match result {
        Ok(_) => SessionVerdict::Valid,
        Err(e) if e.is_session_expired() => SessionVerdict::Expired,
        Err(_) => SessionVerdict::Unknown,
    }
}

/// A [`SessionCheck`] that asks for the account's own profile
/// ([`GetMe`], one authenticated GET).
pub struct ApiSessionCheck<T> {
    api: ApiClient<T>,
    codec: SessionCodec,
}

impl<T> ApiSessionCheck<T> {
    pub fn new(api: ApiClient<T>, codec: SessionCodec) -> Self {
        Self { api, codec }
    }
}

impl<T: Transport + 'static> SessionCheck for ApiSessionCheck<T> {
    fn check(&self) -> Pin<Box<dyn Future<Output = SessionVerdict> + Send + '_>> {
        Box::pin(async move {
            session_verdict(&self.api.call_api_raw(&GetMe::default(), &self.codec).await)
        })
    }
}

const QUEUE_FILE_VERSION: u32 = 1;

#[derive(Default, Serialize, Deserialize)]
struct QueueFile {
    version: u32,
    uid: String,
    /// `"<cmd>_<subCmd>"` -> `lastId`.
    cursors: BTreeMap<String, String>,
}

zalo_redact::redacted_debug!(struct QueueFile { version });

/// A [`QueueStore`] backed by a JSON file (0600), keyed by account: cursors
/// stored for another uid are ignored. Reads come from memory; each changed
/// cursor rewrites the small file (atomically, without an fsync, since a
/// lost cursor only means a longer pull). Write errors are ignored for the
/// same reason.
#[derive(Debug)]
pub struct FileQueueStore {
    path: PathBuf,
    state: Mutex<QueueFile>,
}

impl FileQueueStore {
    /// Opens (or starts) the cursors of account `uid` at `path`. A missing,
    /// unreadable or foreign file starts empty.
    pub fn open(path: impl Into<PathBuf>, uid: &str) -> Self {
        let path = path.into();
        let state = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<QueueFile>(&b).ok())
            .filter(|f| f.version == QUEUE_FILE_VERSION && f.uid == uid)
            .unwrap_or_else(|| QueueFile {
                version: QUEUE_FILE_VERSION,
                uid: uid.to_owned(),
                cursors: BTreeMap::new(),
            });
        Self {
            path,
            state: Mutex::new(state),
        }
    }

    /// `<data_dir>/queues.json`: the single shared file of earlier versions (one account at a
    /// time). Kept only so it can be removed; cursors live in [`Self::path_for`].
    pub fn default_path() -> Result<PathBuf> {
        Ok(data_dir()?.join(QUEUE_FILE))
    }

    /// `<data_dir>/queues/<uid>.json`: one file per account, like the original's per-uid
    /// localStorage keys (`sock_msg_<uid>`, `sock_ac_<uid>`, ...; docs/re/cache-system.md), so
    /// signing in as another account does not discard this account's cursors. A `uid` that is
    /// not a plain id gives an error (it would be a path).
    pub fn path_for(uid: &str) -> Result<PathBuf> {
        if uid.is_empty() || !uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(Error::Storage(format!("not an account id: {uid:?}")));
        }
        Ok(data_dir()?.join(QUEUE_DIR).join(format!("{uid}.json")))
    }

    pub fn at_default_path(uid: &str) -> Result<Self> {
        Ok(Self::open(Self::path_for(uid)?, uid))
    }

    /// Deletes the cursors of account `uid` below the data directory `root` (logout): its own
    /// file, and the single file of earlier versions, which names no account. Other accounts
    /// keep theirs. Nothing stored is fine; a `uid` that is not a plain id names no file.
    pub fn remove_account(root: &Path, uid: Option<&str>) -> Result<()> {
        Self::remove(&root.join(QUEUE_FILE))?;
        match uid.filter(|uid| crate::session::is_account_id(uid)) {
            Some(uid) => Self::remove(&root.join(QUEUE_DIR).join(format!("{uid}.json"))),
            None => Ok(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Deletes the file at `path` (logout). A missing file is fine.
    pub fn remove(path: &Path) -> Result<()> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// All cursors, sorted by queue key.
    pub fn snapshot(&self) -> Vec<(String, String)> {
        self.lock()
            .cursors
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueFile> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl QueueStore for FileQueueStore {
    fn last_id(&self, queue: QueueId) -> Option<String> {
        self.lock().cursors.get(&queue.to_string()).cloned()
    }

    fn set_last_id(&self, queue: QueueId, last_id: &str) {
        let mut state = self.lock();
        let key = queue.to_string();
        if state.cursors.get(&key).map(String::as_str) == Some(last_id) {
            return;
        }
        state.cursors.insert(key, last_id.to_owned());
        if let Ok(bytes) = serde_json::to_vec_pretty(&*state) {
            let _ = write_private_with(&self.path, &bytes, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::StoredCookie;
    use crate::testing::TempDir;
    use crate::{HostMap, imei};
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn verdicts_from_call_results() {
        assert_eq!(session_verdict(&Ok(1)), SessionVerdict::Valid);
        let gone: Result<()> = Err(Error::api(600, "kicked", None));
        assert_eq!(session_verdict(&gone), SessionVerdict::Expired);
        let other: Result<()> = Err(Error::api(112, "busy", None));
        assert_eq!(session_verdict(&other), SessionVerdict::Unknown);
        let net: Result<()> = Err(Error::Http {
            status: 502,
            body: String::new(),
        });
        assert_eq!(session_verdict(&net), SessionVerdict::Unknown);
    }

    fn cookie(name: &str, domain: &str) -> StoredCookie {
        StoredCookie {
            name: name.into(),
            value: format!("{name}-value"),
            domain: domain.into(),
            host_only: false,
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: Some(4_000_000_000),
        }
    }

    fn session(ws: &[&str], cookies: Vec<StoredCookie>) -> Session {
        Session {
            uid: "42".into(),
            imei: "imei".into(),
            zpw_enk: "k".into(),
            cookies,
            refresh_token: None,
            hosts: HostMap::from_login(&json!({ "zpw_ws": ws })),
            created_at: 0,
            socket_settings: Some(json!({"ping_interval": 60_000})),
            send2me_id: None,
            extra_ver: None,
            task_setting: None,
            important_msg_config: None,
            pin_limits: None,
        }
    }

    fn device() -> DeviceId {
        DeviceId {
            imei: "imei".into(),
            user_agent: imei::zalo_pc_user_agent("linux", 25, 698),
            computer_name: "box".into(),
            server_hints: crate::login::qr::ServerHints::default(),
        }
    }

    #[test]
    fn config_takes_hosts_cookie_ua_and_settings() {
        let s = session(
            &["wss://ws1-msg.chat.zalo.me", "wss://ws2-msg.chat.zalo.me"],
            vec![
                cookie("zpw_sek", "chat.zalo.me"),
                cookie("other", "zaloapp.com"),
            ],
        );
        let cfg = config_from_session(&s, &device(), None).unwrap();
        assert_eq!(cfg.ws_urls.len(), 2);
        assert_eq!(cfg.cookie, "zpw_sek=zpw_sek-value");
        assert_eq!(cfg.user_agent, "ZaloPC-linux-25v698");
        assert_eq!((cfg.zpw_ver, cfg.zpw_type), (698, 25));
        assert_eq!(cfg.ping_interval, Duration::from_mins(1));
        // An explicit settings object wins over the stored one.
        let settings = json!({"features": {"socket": {"ping_interval": 90_000}}});
        let cfg = config_from_session(&s, &device(), Some(&settings)).unwrap();
        assert_eq!(cfg.ping_interval, Duration::from_secs(90));
    }

    #[test]
    fn config_needs_ws_hosts_and_the_session_cookie() {
        let no_ws = session(&[], vec![cookie("zpw_sek", "zalo.me")]);
        assert!(config_from_session(&no_ws, &device(), None).is_err());
        let foreign = session(
            &["wss://ws.chat.zalo.me"],
            vec![cookie("zpw_sek", "example.com")],
        );
        let e = config_from_session(&foreign, &device(), None).unwrap_err();
        assert!(e.to_string().contains("zpw_sek"), "{e}");
    }

    #[test]
    fn file_queue_store_persists_per_account() {
        let dir = TempDir::new("queues");
        let path = dir.path().join("sub").join(QUEUE_FILE);
        let q = QueueId::new(510, 1);
        let store = FileQueueStore::open(&path, "42");
        assert_eq!(store.last_id(q), None);
        store.set_last_id(q, "100");
        store.set_last_id(QueueId::new(611, 1), "7");
        assert_eq!(
            FileQueueStore::open(&path, "42").last_id(q).as_deref(),
            Some("100")
        );
        assert_eq!(FileQueueStore::open(&path, "43").last_id(q), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(store.snapshot().len(), 2);
        FileQueueStore::remove(&path).unwrap();
        FileQueueStore::remove(&path).unwrap();
        assert_eq!(FileQueueStore::open(&path, "42").last_id(q), None);
    }

    #[test]
    fn cursor_files_are_one_per_account() {
        let a = FileQueueStore::path_for("42").unwrap();
        let b = FileQueueStore::path_for("43").unwrap();
        assert_ne!(a, b);
        assert!(a.ends_with("queues/42.json"), "{a:?}");
        assert!(FileQueueStore::path_for("../x").is_err());
        assert!(FileQueueStore::path_for("").is_err());
        // Two accounts at their own paths keep their own cursors.
        let dir = TempDir::new("queues-per-uid");
        let q = QueueId::new(510, 1);
        let one = FileQueueStore::open(dir.path().join("42.json"), "42");
        let two = FileQueueStore::open(dir.path().join("43.json"), "43");
        one.set_last_id(q, "1");
        two.set_last_id(q, "2");
        assert_eq!(
            FileQueueStore::open(dir.path().join("42.json"), "42")
                .last_id(q)
                .as_deref(),
            Some("1")
        );
    }

    /// One `Cookie` header goes to whichever URL the socket rotates to.
    #[test]
    fn the_session_cookie_only_goes_to_urls_it_belongs_to() {
        let s = session(
            &[
                "wss://ws1-msg.chat.zalo.me/",
                "wss://elsewhere.example/",
                "ws://ws2-msg.chat.zalo.me/",
                "wss://ws3-msg.chat.zalo.me/",
            ],
            vec![cookie("zpw_sek", "chat.zalo.me")],
        );
        let cfg = config_from_session(&s, &device(), None).unwrap();
        assert_eq!(
            cfg.ws_urls,
            ["wss://ws1-msg.chat.zalo.me", "wss://ws3-msg.chat.zalo.me"]
        );
    }
}
