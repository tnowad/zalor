//! The local cache that makes startup instant: the chat list, names, avatar urls and the latest
//! messages of every conversation that was opened, as one JSON file (0600) in the data dir.
//!
//! [`restore`] runs before the window opens and before any network call, so the first frame
//! already shows the chat list. [`CacheSaver`] keeps the file current in the background: it
//! watches [`zalor_model::State::changes`], and writes at most once per interval. When the
//! account signs out, the file is removed.
//!
//! The file also holds the ids of the hidden chats ([`zalor_model::Snapshot::hidden`]), so they
//! stay out from the first frame: private like the rest of it, never logged, removed with it.
//! A chat hidden on another device since the file was written is shown until the server's
//! `hiddenconvers/get-all` answers, which is the first call of the chat list.
//!
//! One file per account, `<data dir>/chat-cache/<uid>.json`, like the original's per-uid
//! stores (`Database/_production/<uid>/`; docs/re/cache-system.md): signing in as another
//! account does not discard this one's chats. The cache of the account of the stored session
//! (else the most recently written one) is restored at start-up. The single
//! `<data dir>/chat-cache.json` of earlier versions is adopted once and removed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use zalor_model::{ClientEvent, Snapshot};
use zalor_ui::SharedModel;

/// Messages kept per conversation: `new_msgcache.msgs_per_conv` of the original (68), the depth
/// it rolls an inactive conversation down to. Conversations are bounded by
/// [`zalor_model::MAX_CACHED_CONVERSATIONS`] (`new_msgcache.max_conv`, 1000). The original's
/// `preload` (15 conversations read into memory at start) has no counterpart: the cache holds
/// only conversations that were opened, all restored at once.
pub const MESSAGES_PER_CONVERSATION: usize = 68;
/// The file of earlier versions, one for every account.
const LEGACY_FILE: &str = "chat-cache.json";
const DIR_NAME: &str = "chat-cache";
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// `<data dir>`, where the session is. `None` without a home directory.
pub fn data_dir() -> Option<PathBuf> {
    zalo_client::session::data_dir().ok()
}

/// `<data_dir>/chat-cache/<uid>.json`; `None` for a uid that is not a plain id (never a path).
pub fn path_for(data_dir: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| data_dir.join(DIR_NAME).join(format!("{uid}.json")))
}

/// The cache to restore at start-up: the stored session's account, else the cache file written
/// last (the account that was signed in when the session was lost).
fn startup_path(data_dir: &Path) -> Option<PathBuf> {
    let session = zalo_client::session::FileSessionStore::new(
        data_dir.join(zalo_client::session::SESSION_FILE),
    );
    if let Some(path) = session
        .stored_uid()
        .and_then(|uid| path_for(data_dir, &uid))
    {
        return Some(path);
    }
    fs::read_dir(data_dir.join(DIR_NAME))
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max()
        .map(|(_, path)| path)
}

/// Moves the single cache file of earlier versions to its account's file, unless that account
/// already has one. An unreadable legacy file is just removed.
fn adopt_legacy(data_dir: &Path) {
    let legacy = data_dir.join(LEGACY_FILE);
    let Some(snapshot) = load(&legacy) else {
        remove(&legacy);
        return;
    };
    if let Some(path) = path_for(data_dir, snapshot.account.user_id.as_str())
        && !path.exists()
        && let Err(e) = save(&path, &snapshot)
    {
        log::warn!("cannot move the chat cache to {}: {e}", path.display());
        return;
    }
    remove(&legacy);
}

/// Reads the cache. A missing, unreadable or foreign-version file gives `None`.
pub fn load(path: &Path) -> Option<Snapshot> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("cannot read the chat cache {}: {e}", path.display());
            return None;
        }
    };
    match serde_json::from_slice::<Snapshot>(&bytes) {
        Ok(s) if s.version == zalor_model::SNAPSHOT_VERSION => Some(s),
        Ok(_) => None,
        Err(e) => {
            log::warn!(
                "the chat cache {} is not valid: {}",
                path.display(),
                zalo_redact::scrub(&e.to_string())
            );
            None
        }
    }
}

/// Writes the cache atomically, readable only by the owner.
pub fn save(path: &Path, snapshot: &Snapshot) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec(snapshot).map_err(io::Error::other)?;
    zalo_client::session::write_private_with(path, &bytes, false).map_err(io::Error::other)
}

pub fn remove(path: &Path) {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove the chat cache {}: {e}", path.display());
    }
}

/// Puts the cached chat list of the account that starts into the model. Sends no command, so
/// nothing touches the network. Returns the account's id when there was a cache.
pub fn restore(model: &SharedModel, data_dir: &Path) -> Option<String> {
    adopt_legacy(data_dir);
    let snapshot = load(&startup_path(data_dir)?)?;
    log::info!(
        "chat cache: {} conversation(s), {} with messages",
        snapshot.conversations.len(),
        snapshot.messages.len()
    );
    let uid = snapshot.account.user_id.as_str().to_owned();
    // `apply` of a `Restored` event never returns follow-up commands.
    model
        .lock()
        .state_mut()
        .apply(ClientEvent::Restored(Box::new(snapshot)));
    Some(uid)
}

/// The background writer.
pub struct CacheSaver {
    stop: Sender<()>,
    handle: JoinHandle<()>,
}

impl CacheSaver {
    /// Saves into `data_dir`, one file per account; `restored` is the account [`restore`] found.
    pub fn spawn(
        model: SharedModel,
        data_dir: PathBuf,
        restored: Option<String>,
    ) -> io::Result<Self> {
        let (stop, rx) = mpsc::channel::<()>();
        let handle = thread::Builder::new()
            .name("zalor-cache".into())
            .spawn(move || {
                let mut written = None;
                let mut account = restored;
                loop {
                    let done = !matches!(
                        rx.recv_timeout(SAVE_INTERVAL),
                        Err(RecvTimeoutError::Timeout)
                    );
                    Self::tick(&model, &data_dir, &mut account, &mut written);
                    if done {
                        break;
                    }
                }
            })?;
        Ok(Self { stop, handle })
    }

    fn tick(
        model: &SharedModel,
        data_dir: &Path,
        account: &mut Option<String>,
        written: &mut Option<u64>,
    ) {
        let (changes, snapshot) = {
            let core = model.lock();
            let state = core.state();
            if *written == Some(state.changes()) {
                return;
            }
            (state.changes(), state.snapshot(MESSAGES_PER_CONVERSATION))
        };
        if let Some(snapshot) = snapshot {
            let uid = snapshot.account.user_id.as_str().to_owned();
            let Some(path) = path_for(data_dir, &uid) else {
                *written = Some(changes);
                return;
            };
            match save(&path, &snapshot) {
                Ok(()) => {
                    *written = Some(changes);
                    *account = Some(uid);
                }
                Err(e) => log::warn!("cannot save the chat cache: {e}"),
            }
        } else {
            // Nobody is signed in: forget the account's chats (other accounts keep theirs).
            if let Some(path) = account.take().and_then(|uid| path_for(data_dir, &uid)) {
                remove(&path);
            }
            *written = Some(changes);
        }
    }

    /// Writes any last changes and stops.
    pub fn finish(self) {
        self.stop.send(()).ok();
        if self.handle.join().is_err() {
            log::warn!("the cache thread panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;

    use zalor_model::{
        Account, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId,
        Timestamp, UserId,
    };
    use zalor_ui::{CommandSink, ModelOptions};

    use super::*;

    /// Records every command; a network call would show up here.
    struct Recorder(Arc<Mutex<Vec<zalor_model::Command>>>);

    impl CommandSink for Recorder {
        fn send(&self, command: zalor_model::Command) -> bool {
            self.0.lock().unwrap().push(command);
            true
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("zalor-cache-test-{name}-{}", std::process::id()));
        drop(fs::remove_dir_all(&d));
        d
    }

    fn quiet_model() -> (SharedModel, Arc<Mutex<Vec<zalor_model::Command>>>) {
        let sent = Arc::default();
        let options = ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        };
        (
            SharedModel::new(Box::new(Recorder(Arc::clone(&sent))), &options),
            sent,
        )
    }

    fn populated() -> SharedModel {
        let (model, _) = quiet_model();
        {
            let mut core = model.lock();
            let s = core.state_mut();
            s.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Me".into(),
                phone: None,
                avatar_url: None,
            }));
            let mut c = Conversation::new(
                ConvId::new("g1"),
                ConversationKind::Group { member_count: 3 },
                "Team",
            );
            c.last_activity = Timestamp(500);
            s.apply(ClientEvent::ConversationsLoaded(vec![c]));
            s.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new("g1"),
                messages: (0..120)
                    .map(|i| IncomingMessage {
                        server_id: MsgId::new(format!("m{i}")),
                        local_id: None,
                        sender: UserId::new("an"),
                        ts: Timestamp(i),
                        body: MessageBody::Text(format!("hello {i}")),
                        reactions: zalor_model::Reactions::default(),
                    })
                    .collect(),
                has_older: true,
            });
        }
        model
    }

    /// The startup state comes from the cache with zero network: no command is sent, and the
    /// chat list and the newest messages are there before any event arrives.
    #[test]
    fn startup_state_comes_from_the_cache_without_network() {
        let d = dir("startup");
        let path = path_for(&d, "me").unwrap();
        let saved = populated();
        let snapshot = saved
            .lock()
            .state()
            .snapshot(MESSAGES_PER_CONVERSATION)
            .unwrap();
        save(&path, &snapshot).unwrap();

        let (model, sent) = quiet_model();
        assert_eq!(restore(&model, &d).as_deref(), Some("me"));
        let core = model.lock();
        let state = core.state();
        assert_eq!(state.account().unwrap().user_id.as_str(), "me");
        let names: Vec<&str> = state.conversations().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Team"]);
        let window = state.messages(&ConvId::new("g1")).unwrap();
        assert_eq!(window.len(), MESSAGES_PER_CONVERSATION);
        assert_eq!(MESSAGES_PER_CONVERSATION, 68, "new_msgcache.msgs_per_conv");
        assert_eq!(
            window.last().map(|m| m.body.clone()),
            Some(MessageBody::Text("hello 119".into()))
        );
        drop(core);
        assert!(sent.lock().unwrap().is_empty(), "no command, so no network");
        fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_cache_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("mode");
        let path = path_for(&d, "me").unwrap();
        let snapshot = populated().lock().state().snapshot(10).unwrap();
        save(&path, &snapshot).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn saver_writes_then_removes_on_sign_out() {
        let d = dir("saver");
        let path = path_for(&d, "me").unwrap();
        let model = populated();
        let (mut written, mut account) = (None, None);
        CacheSaver::tick(&model, &d, &mut account, &mut written);
        assert!(load(&path).is_some());
        assert_eq!(account.as_deref(), Some("me"));
        // Nothing changed: nothing is written again.
        fs::remove_file(&path).unwrap();
        CacheSaver::tick(&model, &d, &mut account, &mut written);
        assert!(!path.exists());
        model
            .lock()
            .state_mut()
            .apply(ClientEvent::LoggedOut { reason: None });
        // Re-create to see the removal.
        save(&path, &populated().lock().state().snapshot(1).unwrap()).unwrap();
        CacheSaver::tick(&model, &d, &mut account, &mut written);
        assert!(!path.exists());
        fs::remove_dir_all(d).unwrap();
    }

    /// Two accounts keep their own files; signing out of one leaves the other's.
    #[test]
    fn each_account_has_its_own_file() {
        let d = dir("accounts");
        let mut snapshot = populated().lock().state().snapshot(10).unwrap();
        save(&path_for(&d, "me").unwrap(), &snapshot).unwrap();
        snapshot.account.user_id = UserId::new("other");
        save(&path_for(&d, "other").unwrap(), &snapshot).unwrap();
        assert_eq!(
            load(&path_for(&d, "other").unwrap())
                .unwrap()
                .account
                .user_id
                .as_str(),
            "other"
        );
        assert_eq!(
            load(&path_for(&d, "me").unwrap())
                .unwrap()
                .account
                .user_id
                .as_str(),
            "me"
        );
        // No session file: the most recently written cache is restored.
        let (model, _) = quiet_model();
        assert_eq!(restore(&model, &d).as_deref(), Some("other"));
        assert!(path_for(&d, "../x").is_none());
        fs::remove_dir_all(d).unwrap();
    }

    /// The single file of earlier versions moves to its account's file.
    #[test]
    fn the_legacy_file_is_adopted_once() {
        let d = dir("legacy");
        let snapshot = populated().lock().state().snapshot(10).unwrap();
        save(&d.join(LEGACY_FILE), &snapshot).unwrap();
        let (model, _) = quiet_model();
        assert_eq!(restore(&model, &d).as_deref(), Some("me"));
        assert!(!d.join(LEGACY_FILE).exists());
        assert!(load(&path_for(&d, "me").unwrap()).is_some());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_broken_or_foreign_file_is_ignored() {
        let d = dir("broken");
        fs::create_dir_all(&d).unwrap();
        let path = d.join("x.json");
        fs::write(&path, b"{ nope").unwrap();
        assert!(load(&path).is_none());
        fs::remove_dir_all(d).unwrap();
    }
}
