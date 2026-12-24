//! The local cache that makes startup instant: the chat list, names, avatar urls and the latest
//! messages of every conversation that was opened, as one JSON file (0600) in the data dir.
//!
//! [`restore`] runs before the window opens and before any network call, so the first frame
//! already shows the chat list. [`CacheSaver`] keeps the file current in the background: it
//! sleeps until [`zalor_model::State::changes`] moves, and writes at most once per interval.
//! When the account signs out, the file is removed.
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

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::Hasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::value::RawValue;
use zalor_model::{CachedMessages, ClientEvent, ConvId, MAX_CACHED_CONVERSATIONS, Snapshot};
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
    let bytes = serde_json::to_vec(snapshot).map_err(io::Error::other)?;
    write_file(path, &bytes)
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    zalo_client::session::write_private_with(path, bytes, false).map_err(io::Error::other)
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

/// What the writer keeps of a conversation between writes.
struct Kept {
    /// [`zalor_model::MessageWindow::stamp`] of the messages `json` was made from.
    stamp: u64,
    /// Its [`CachedMessages`] as written; `None` when it has nothing to cache.
    json: Option<Box<RawValue>>,
}

/// The state of the background writer. The file is one JSON document, rewritten whole; only the
/// conversations whose messages changed are copied and serialized again, so the model lock is
/// held briefly, and a document equal to the one on disk is not written.
struct Writer {
    /// The account whose file is there to remove on sign-out.
    account: Option<String>,
    /// [`zalor_model::State::changes`] that is on disk.
    written: Option<u64>,
    kept: HashMap<ConvId, Kept>,
    /// The path, length and hash of the last document written.
    last: Option<(PathBuf, usize, u64)>,
}

impl Writer {
    fn new(account: Option<String>) -> Self {
        Self {
            account,
            written: None,
            kept: HashMap::new(),
            last: None,
        }
    }

    /// Brings the file up to date. `false` when that failed and has to be tried again.
    fn tick(&mut self, model: &SharedModel, data_dir: &Path) -> bool {
        let mut order = Vec::new();
        let mut fresh = Vec::new();
        let (changes, head) = {
            let core = model.lock();
            let state = core.state();
            if self.written == Some(state.changes()) {
                return true;
            }
            for (conv, window) in state.cached_windows() {
                if order.len() == MAX_CACHED_CONVERSATIONS {
                    break;
                }
                let stamp = window.stamp();
                let cached = match self.kept.get(conv) {
                    Some(kept) if kept.stamp == stamp => kept.json.is_some(),
                    _ => {
                        let messages =
                            CachedMessages::newest(conv, window, MESSAGES_PER_CONVERSATION);
                        let cached = messages.is_some();
                        fresh.push((conv.clone(), stamp, messages));
                        cached
                    }
                };
                if cached {
                    order.push(conv.clone());
                }
            }
            (state.changes(), state.snapshot_with(()))
        };
        let Some(head) = head else {
            // Nobody is signed in: forget the account's chats (other accounts keep theirs).
            if let Some(path) = self.account.take().and_then(|uid| path_for(data_dir, &uid)) {
                remove(&path);
            }
            self.kept.clear();
            self.last = None;
            self.written = Some(changes);
            return true;
        };
        let uid = head.account.user_id.as_str().to_owned();
        let Some(path) = path_for(data_dir, &uid) else {
            self.written = Some(changes);
            return true;
        };
        match self.write(&path, head, &order, fresh) {
            Ok(()) => {
                self.written = Some(changes);
                self.account = Some(uid);
                true
            }
            Err(e) => {
                log::warn!("cannot save the chat cache: {e}");
                false
            }
        }
    }

    fn write(
        &mut self,
        path: &Path,
        head: Snapshot<()>,
        order: &[ConvId],
        fresh: Vec<(ConvId, u64, Option<CachedMessages>)>,
    ) -> io::Result<()> {
        for (conv, stamp, messages) in fresh {
            let json = messages
                .map(|m| serde_json::value::to_raw_value(&m))
                .transpose()
                .map_err(io::Error::other)?;
            self.kept.insert(conv, Kept { stamp, json });
        }
        // What is no longer cached is not kept in memory either.
        let listed: HashSet<&ConvId> = order.iter().collect();
        self.kept
            .retain(|conv, kept| kept.json.is_none() || listed.contains(conv));
        let messages: Vec<&RawValue> = order
            .iter()
            .filter_map(|conv| self.kept.get(conv)?.json.as_deref())
            .collect();
        let document = Snapshot {
            version: head.version,
            account: head.account,
            profiles: head.profiles,
            conversations: head.conversations,
            messages,
            mentions: head.mentions,
            segments: head.segments,
            starred: head.starred,
            notices: head.notices,
            vanish: head.vanish,
            hidden: head.hidden,
        };
        let expected = self.last.as_ref().map_or(0, |(_, len, _)| len + len / 16);
        let mut bytes = Vec::with_capacity(expected);
        serde_json::to_writer(&mut bytes, &document).map_err(io::Error::other)?;
        let mut hasher = DefaultHasher::new();
        hasher.write(&bytes);
        let written = (path.to_owned(), bytes.len(), hasher.finish());
        let on_disk = self.last.as_ref() == Some(&written)
            && fs::metadata(path).is_ok_and(|m| m.len() == written.1 as u64);
        if !on_disk {
            write_file(path, &bytes)?;
            self.last = Some(written);
        }
        Ok(())
    }
}

/// What wakes the writer.
enum Wake {
    Changed,
    Stop,
}

/// The background writer.
pub struct CacheSaver {
    stop: Sender<Wake>,
    handle: Option<JoinHandle<()>>,
    /// Writes looked at.
    #[cfg(test)]
    ticks: Arc<std::sync::atomic::AtomicUsize>,
}

impl CacheSaver {
    /// Saves into `data_dir`, one file per account; `restored` is the account [`restore`] found.
    pub fn spawn(
        model: SharedModel,
        data_dir: PathBuf,
        restored: Option<String>,
    ) -> io::Result<Self> {
        Self::spawn_every(SAVE_INTERVAL, model, data_dir, restored)
    }

    fn spawn_every(
        interval: Duration,
        model: SharedModel,
        data_dir: PathBuf,
        restored: Option<String>,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        // Set while a wake-up is under way, so that many changes send one. The first is for
        // what is there already.
        let pending = Arc::new(AtomicBool::new(true));
        tx.send(Wake::Changed).ok();
        let (signal, raised) = (tx.clone(), Arc::clone(&pending));
        model.lock().state_mut().on_change(Arc::new(move || {
            if !raised.swap(true, Ordering::SeqCst) {
                signal.send(Wake::Changed).ok();
            }
        }));
        #[cfg(test)]
        let ticks = Arc::<std::sync::atomic::AtomicUsize>::default();
        #[cfg(test)]
        let counted = Arc::clone(&ticks);
        let handle = thread::Builder::new()
            .name("zalor-cache".into())
            .spawn(move || {
                let mut writer = Writer::new(restored);
                let mut retry = false;
                loop {
                    let done = wait(&rx, interval, retry);
                    // Before reading the model: a change from here on wakes it again.
                    pending.store(false, Ordering::SeqCst);
                    retry = !writer.tick(&model, &data_dir);
                    #[cfg(test)]
                    counted.fetch_add(1, Ordering::SeqCst);
                    if done {
                        break;
                    }
                }
            })?;
        Ok(Self {
            stop: tx,
            handle: Some(handle),
            #[cfg(test)]
            ticks,
        })
    }

    /// Writes any last changes and stops.
    pub fn finish(mut self) {
        self.stop.send(Wake::Stop).ok();
        if self.handle.take().is_some_and(|h| h.join().is_err()) {
            log::warn!("the cache thread panicked");
        }
    }
}

/// Dropped without [`CacheSaver::finish`], it still writes once more and stops.
impl Drop for CacheSaver {
    fn drop(&mut self) {
        self.stop.send(Wake::Stop).ok();
    }
}

/// Sleeps until there is something to write and `interval` has passed since. `true` to stop
/// after writing it.
fn wait(rx: &Receiver<Wake>, interval: Duration, retry: bool) -> bool {
    if !retry && !matches!(rx.recv(), Ok(Wake::Changed)) {
        return true;
    }
    !matches!(
        rx.recv_timeout(interval),
        Err(RecvTimeoutError::Timeout) | Ok(Wake::Changed)
    )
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
        let mut writer = Writer::new(None);
        writer.tick(&model, &d);
        assert!(load(&path).is_some());
        assert_eq!(writer.account.as_deref(), Some("me"));
        // Nothing changed: nothing is written again.
        fs::remove_file(&path).unwrap();
        writer.tick(&model, &d);
        assert!(!path.exists());
        model
            .lock()
            .state_mut()
            .apply(ClientEvent::LoggedOut { reason: None });
        // Re-create to see the removal.
        save(&path, &populated().lock().state().snapshot(1).unwrap()).unwrap();
        writer.tick(&model, &d);
        assert!(!path.exists());
        fs::remove_dir_all(d).unwrap();
    }

    fn receive(model: &SharedModel, conv: &str, id: &str) {
        model
            .lock()
            .state_mut()
            .apply(ClientEvent::MessageReceived {
                conv: ConvId::new(conv),
                message: IncomingMessage {
                    server_id: MsgId::new(id),
                    local_id: None,
                    sender: UserId::new("an"),
                    ts: Timestamp(1_000),
                    body: MessageBody::Text("hi".into()),
                    reactions: zalor_model::Reactions::default(),
                },
            });
    }

    /// Only the conversation that changed is serialized again, and the file is the one a full
    /// snapshot would give.
    #[test]
    fn a_new_message_serializes_one_conversation() {
        let d = dir("kept");
        let path = path_for(&d, "me").unwrap();
        let model = populated();
        receive(&model, "u:2", "a");
        let full = || {
            let snapshot = model.lock().state().snapshot(MESSAGES_PER_CONVERSATION);
            serde_json::to_vec(&snapshot.unwrap()).unwrap()
        };
        let mut writer = Writer::new(None);
        writer.tick(&model, &d);
        assert_eq!(fs::read(&path).unwrap(), full());
        let kept = |writer: &Writer, conv: &str| {
            let json = writer.kept[&ConvId::new(conv)].json.as_ref().unwrap();
            json.get().as_ptr()
        };
        let (team, other) = (kept(&writer, "g1"), kept(&writer, "u:2"));
        receive(&model, "u:2", "b");
        writer.tick(&model, &d);
        assert_eq!(fs::read(&path).unwrap(), full());
        assert_eq!(kept(&writer, "g1"), team, "unchanged: kept");
        assert_ne!(kept(&writer, "u:2"), other, "changed: made again");
        fs::remove_dir_all(d).unwrap();
    }

    /// A change that leaves the document as it is writes nothing.
    #[test]
    fn an_equal_document_is_not_written_again() {
        let d = dir("equal");
        let path = path_for(&d, "me").unwrap();
        let model = populated();
        let mut writer = Writer::new(None);
        writer.tick(&model, &d);
        let length = fs::read(&path).unwrap().len();
        // Stands for "not touched": a write would replace it.
        fs::write(&path, vec![b'x'; length]).unwrap();
        writer.written = None;
        writer.tick(&model, &d);
        assert_eq!(fs::read(&path).unwrap(), vec![b'x'; length]);
        // A file that is gone is written, equal or not.
        fs::remove_file(&path).unwrap();
        writer.written = None;
        writer.tick(&model, &d);
        assert!(load(&path).is_some());
        fs::remove_dir_all(d).unwrap();
    }

    /// Every kind of change at random (fixed seed): after each, the file is byte for byte what a
    /// full snapshot gives, so no conversation's kept text is stale; signed out, nothing is kept
    /// and the file is gone. Now and then another process removes or truncates the file.
    #[test]
    #[allow(clippy::too_many_lines)] // one arm per kind of change
    fn the_written_file_is_always_the_full_snapshot() {
        let d = dir("random");
        let (model, _) = quiet_model();
        let mut writer = Writer::new(None);
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = move |n: u64| {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            (state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) % n
        };
        let account = |id: &str| {
            ClientEvent::LoggedIn(Account {
                user_id: UserId::new(id),
                display_name: id.into(),
                phone: None,
                avatar_url: None,
            })
        };
        model.lock().state_mut().apply(account("me"));
        let mut saved = None;
        let (mut compared, mut bytes_compared) = (0, 0);
        for n in 0..4_000 {
            {
                let mut core = model.lock();
                let s = core.state_mut();
                // Few chats and ids, so that changes meet what is there.
                let conv = ConvId::new(format!("u:{}", below(6)));
                let held: Vec<(MsgId, u64)> = s
                    .messages(&conv)
                    .map(|w| {
                        w.iter()
                            .filter_map(|m| Some((m.server_id.clone()?, m.uid)))
                            .collect()
                    })
                    .unwrap_or_default();
                let pick = below(held.len().max(1) as u64);
                let msg = held
                    .get(usize::try_from(pick).unwrap())
                    .map_or_else(|| MsgId::new("0"), |m| m.0.clone());
                let at = i64::try_from(below(1_000)).unwrap();
                let incoming = |id: u64, text: u64| IncomingMessage {
                    server_id: MsgId::new(id.to_string()),
                    local_id: None,
                    sender: UserId::new("an"),
                    ts: Timestamp(at),
                    body: MessageBody::Text(format!("chữ {text}")),
                    reactions: zalor_model::Reactions::default(),
                };
                match below(16) {
                    0..=2 => drop(s.apply(ClientEvent::MessageReceived {
                        conv,
                        message: incoming(below(10_000), n),
                    })),
                    3 => drop(
                        s.apply(ClientEvent::HistoryLoaded {
                            conv,
                            messages: (0..below(100))
                                .map(|i| incoming(20_000 + n * 100 + i, i))
                                .collect(),
                            has_older: true,
                        }),
                    ),
                    4 => drop(s.apply(ClientEvent::MessageDeleted { conv, msg })),
                    5 => drop(s.apply(ClientEvent::MessageRecalled { conv, msg })),
                    6 => drop(s.apply(ClientEvent::ReactionChanged {
                        conv,
                        msg,
                        user: UserId::new("an"),
                        emoji: (below(2) == 0).then(|| "❤️".into()),
                    })),
                    7 => {
                        if let Some(zalor_model::Command::SendText { local_id, .. }) =
                            s.send_text(&conv, "gửi", Timestamp(at))
                            && below(2) == 0
                        {
                            s.apply(ClientEvent::SendAcked {
                                conv,
                                local_id,
                                server_id: MsgId::new(format!("s{n}")),
                                ts: Timestamp(at + 1),
                            });
                        }
                    }
                    8 => drop(s.hide_conversation(&conv, below(2) == 0)),
                    9 => drop(s.delete_conversation(&conv)),
                    10 => drop(s.open_conversation(&conv)),
                    11 => drop(s.pin_conversation(&conv, below(2) == 0, Timestamp(at))),
                    12 if below(2) == 0 => saved = s.snapshot(MESSAGES_PER_CONVERSATION),
                    12 => {
                        if let Some(snapshot) = saved.clone() {
                            s.apply(ClientEvent::Restored(Box::new(snapshot)));
                        }
                    }
                    13 if below(3) == 0 => {
                        drop(s.apply(account(["me", "other"][usize::from(below(2) == 0)])));
                    }
                    14 if below(4) == 0 => {
                        drop(s.apply(ClientEvent::LoggedOut { reason: None }));
                    }
                    _ => {
                        if s.account().is_none() {
                            s.apply(account("me"));
                        }
                    }
                }
            }
            let harmed = writer.account.as_ref().and_then(|uid| path_for(&d, uid));
            if below(20) == 0
                && let Some(path) = harmed.filter(|p| p.exists())
            {
                if below(2) == 0 {
                    fs::remove_file(path).unwrap();
                } else {
                    fs::write(path, b"{").unwrap();
                }
            }
            // Looked at even when `changes` did not move, so that what is compared is the kept
            // text and not the gate in front of it.
            writer.written = None;
            let was = writer.account.clone();
            assert!(writer.tick(&model, &d));
            let full = model.lock().state().snapshot(MESSAGES_PER_CONVERSATION);
            if let Some(full) = full {
                let path = path_for(&d, full.account.user_id.as_str()).unwrap();
                let full = serde_json::to_vec(&full).unwrap();
                assert!(fs::read(&path).unwrap() == full, "step {n}");
                compared += 1;
                bytes_compared += full.len();
            } else {
                assert!(writer.kept.is_empty() && writer.last.is_none());
                assert!(was.is_none_or(|uid| !path_for(&d, &uid).unwrap().exists()));
            }
        }
        assert!(
            compared > 3_000 && bytes_compared / compared > 2_000,
            "{compared} documents, {bytes_compared} bytes"
        );
        fs::remove_dir_all(d).unwrap();
    }

    /// The writer sleeps while nothing changes, and writes after a change and when stopped.
    #[test]
    fn the_saver_sleeps_until_something_changes() {
        let d = dir("sleep");
        let path = path_for(&d, "me").unwrap();
        let model = populated();
        let interval = Duration::from_millis(5);
        let saver = CacheSaver::spawn_every(interval, model.clone(), d.clone(), None).unwrap();
        let ticks = Arc::clone(&saver.ticks);
        let reach = |n: usize| {
            for _ in 0..2_000 {
                if ticks.load(Ordering::SeqCst) >= n {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            // And it stays there.
            thread::sleep(interval * 20);
            assert_eq!(ticks.load(Ordering::SeqCst), n);
        };
        reach(1);
        assert!(path.exists(), "what was there at the start is written");
        receive(&model, "u:2", "a");
        reach(2);
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("u:2"));
        receive(&model, "u:2", "last");
        saver.finish();
        assert!(fs::read_to_string(&path).unwrap().contains("last"));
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
