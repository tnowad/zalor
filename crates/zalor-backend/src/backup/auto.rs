//! Backups made on a schedule into a folder the user chose, for the desktop and Android apps.
//!
//! Each account has its own setup in `<data>/auto-backup/<uid>.json`, which sign-out removes:
//! the schedule, the folder, the passphrase's salt and how the last job went. The key derived
//! from the passphrase is in the system's secret store (`key`), never in that file. A backup is
//! the archive of [`super::archive`], sealed, so the desktop's "Restore" opens it too. After
//! writing, it is read back and opened again (`files`); older automatic backups of the same
//! account beyond the number kept are removed. Nothing else in the folder is touched.
//!
//! The work runs while the app runs: a thread looks every few seconds at who is signed in and
//! once a minute at what is due.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use zalor_model::writing::{WritingData, WritingOp};
use zalor_model::{ClientEvent, ConvId, Snapshot, StoredDraft, Timestamp};
use zalor_ui::auto_backup::{Checked, Look, Outcome, Request, Schedule, Used, View, Waiting};
use zalor_ui::{Password, SharedModel, Waker};

use super::archive::{self, Dirs, Key};
use super::{
    CACHE_DIR, DRAFTS_DIR, HISTORY_BUDGET, MESSAGES_DIR, MY_STICKERS_DIR, OWN_STICKERS_DIR,
    WRITING_DIR,
};
use crate::cache::history::History;

mod files;
mod host;
mod key;
mod look;
mod parts;

pub use host::{FsHost, Host, Work};
pub use key::forget as forget_key;

/// The folder of the setups in the data directory.
pub const DIR: &str = "auto-backup";
/// A failed backup is tried again after this long.
const RETRY_MS: i64 = 60 * 60 * 1000;
/// The most backups "Test" and "Restore" try, newest first.
const MAX_TRIES: usize = 5;
/// How often what is due is looked at. Seldom: on a phone the thread wakes for this as long as
/// the app is delivering messages.
const CHECK: Duration = Duration::from_secs(60);

/// The drafts of an archive, by conversation.
pub type Drafts = BTreeMap<String, StoredDraft>;

type Restore = Box<dyn Fn(&str, Option<Snapshot>, Drafts, Option<WritingData>) + Send + Sync>;
type Shown = Box<dyn Fn(Vec<ConvId>) -> Option<Vec<ConvId>> + Send + Sync>;

/// The running app, as far as backups need it.
pub struct App {
    /// The signed-in account.
    pub account: Box<dyn Fn() -> Option<String> + Send + Sync>,
    /// A signal for every sign-in and sign-out, for [`AutoBackup::follow`].
    pub changes: Mutex<Option<Receiver<()>>>,
    /// Puts a restored chat cache, drafts and writing tools into the running app. Only adds: what the app has
    /// now is newer than any backup.
    pub restore: Restore,
    /// Those of the chats that are not hidden; `None` while it is not known which are.
    pub shown: Shown,
    /// Draws a frame: the status changed.
    pub wake: Box<dyn Fn() + Send + Sync>,
}

impl App {
    pub fn of(model: SharedModel, waker: Waker) -> Self {
        let account_of = model.clone();
        let listed_in = model.clone();
        let changes = Mutex::new(Some(model.lock().account_changes()));
        Self {
            changes,
            shown: Box::new(move |convs| {
                let core = listed_in.lock();
                let state = core.state();
                let listed = |c: &ConvId| !state.is_hidden(c);
                (!state.hidden_withheld()).then(|| convs.into_iter().filter(listed).collect())
            }),
            account: Box::new(move || {
                let core = account_of.lock();
                core.state()
                    .account()
                    .map(|a| a.user_id.as_str().to_owned())
            }),
            restore: Box::new(move |uid, snapshot, drafts, writing| {
                let mut core = model.lock();
                if core
                    .state()
                    .account()
                    .is_some_and(|a| a.user_id.as_str() == uid)
                {
                    if let Some(snapshot) = snapshot {
                        let follow_ups = core
                            .state_mut()
                            .apply(ClientEvent::Restored(Box::new(snapshot)));
                        core.dispatch_all(follow_ups);
                    }
                    core.dispatch(zalor_model::Command::MyStickers(
                        zalor_model::my_stickers::MyStickersCommand::Load,
                    ));
                    if let Some(writing) = writing {
                        let now = Timestamp(chrono::Utc::now().timestamp_millis());
                        let merge = WritingOp::Merge(Box::new(writing));
                        let save = core.state_mut().writing_op(merge, now);
                        core.dispatch_all(save);
                    }
                    for (conv, draft) in drafts {
                        let conv = ConvId::new(conv);
                        if core.state().draft(&conv).is_some() {
                            continue;
                        }
                        let save = core.state_mut().save_draft(
                            &conv,
                            Some((draft.text, draft.quote)),
                            draft.time,
                        );
                        if let Some(save) = save {
                            core.dispatch(save);
                        }
                    }
                }
            }),
            wake: Box::new(move || waker.wake()),
        }
    }
}

/// One account's setup.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Setup {
    schedule: Schedule,
    folder: Option<String>,
    folder_name: String,
    /// The passphrase's salt, base64; empty while no passphrase was set.
    salt: String,
    /// The key derived with it is in the system's secret store.
    kept: bool,
    /// The key itself, as earlier builds wrote it: moved away when read, never written.
    #[serde(skip_serializing)]
    key: String,
    last: Option<(Outcome, i64)>,
    /// The backup the last "Test" or "Restore" used.
    used: Option<Used>,
    /// When a backup was last saved.
    saved_ms: Option<i64>,
    /// That one has only the newest messages of the history.
    history_cut: bool,
    /// The last backup that was saved and read back whole, and its file.
    checked: Option<Checked>,
    checked_file: String,
    /// Whether old backups are thinned out; `None` until the user said.
    thin: Option<bool>,
    /// What thinning would remove, while the user has not said.
    to_remove: u32,
}

impl Setup {
    /// Whether a backup is to be made at `now`, conditions aside. It is due without its key too:
    /// the user is then asked for the passphrase.
    fn due(&self, now: i64) -> bool {
        if !self.schedule.enabled || self.folder.is_none() || self.salt.is_empty() {
            return false;
        }
        // A clock set back must not stop the backups.
        let since = |at: i64| if now < at { i64::MAX } else { now - at };
        if let Some((outcome, at)) = self.last
            && outcome.failed()
            && since(at) < RETRY_MS
        {
            return false;
        }
        self.saved_ms
            .is_none_or(|at| since(at) >= self.schedule.every.millis())
    }

    fn waits_for(&self, host: &dyn Host) -> Option<Waiting> {
        if self.schedule.wifi_only && host.unmetered_wifi() == Some(false) {
            Some(Waiting::Wifi)
        } else if self.schedule.charging_only && host.charging() == Some(false) {
            Some(Waiting::Charging)
        } else {
            None
        }
    }
}

#[derive(Default)]
struct Shared {
    account: Option<String>,
    /// [`Files::sign_outs`](crate::cache::Files::sign_outs) of it when it was followed.
    session: u64,
    /// The signed-in account's setup, as last read or written.
    setup: Setup,
    /// Keys the secret store does not hold, by account: gone when zalor ends.
    held: HashMap<String, Key>,
    busy: bool,
    waiting: Option<Waiting>,
    knows_wifi: bool,
    knows_charging: bool,
    /// The message history's size, as last looked: the view is asked for at every frame.
    history_bytes: u64,
    /// The backup being looked into. Gone with the account.
    looking: Option<Looking>,
}

/// The backup being looked into, with what opens it again.
struct Looking {
    password: Password,
    file: String,
    look: Arc<Look>,
}

struct Inner {
    dirs: Dirs,
    host: Arc<dyn Host>,
    app: App,
    shared: Mutex<Shared>,
}

/// The automatic backups of the running app. Cheap to clone.
#[derive(Clone)]
pub struct AutoBackup(Arc<Inner>);

enum Job {
    Backup { by_itself: bool },
    Test(Password),
    Restore(Password),
    RestoreChats(Vec<String>),
    Thin,
    Passphrase(Password),
}

/// Where `uid`'s setup is below the data directory.
pub(crate) fn setup_path(data: &Path, uid: &str) -> Option<PathBuf> {
    crate::cache::path_for(data, uid)?;
    Some(data.join(DIR).join(format!("{uid}.json")))
}

impl AutoBackup {
    pub fn new(dirs: Dirs, host: Arc<dyn Host>, app: App) -> Self {
        Self(Arc::new(Inner {
            dirs,
            host,
            app,
            shared: Mutex::default(),
        }))
    }

    /// Follows the account and the schedule on a thread of its own, for as long as the app runs.
    pub fn follow(&self) {
        let backups = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-autobackup".into())
            .spawn(move || {
                backups.upgrade();
                let changes = backups.0.app.changes.lock();
                let changes = changes.unwrap_or_else(PoisonError::into_inner).take();
                let check = || backups.check(chrono::Utc::now().timestamp_millis());
                // Signed in before anybody listened.
                if backups.follow_account() {
                    check();
                }
                let mut due = Instant::now() + CHECK;
                loop {
                    let wait = due.saturating_duration_since(Instant::now());
                    let told = changes.as_ref().map(|c| c.recv_timeout(wait));
                    match told {
                        // Soon after a sign-in too: a missed backup is made then.
                        Some(Ok(())) if !backups.follow_account() => continue,
                        Some(Ok(()) | Err(RecvTimeoutError::Timeout)) => {}
                        None | Some(Err(RecvTimeoutError::Disconnected)) => {
                            std::thread::sleep(wait);
                        }
                    }
                    backups.follow_account();
                    check();
                    due = Instant::now() + CHECK;
                }
            });
        if let Err(e) = spawned {
            log::warn!("no automatic backups: {e}");
        }
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.0.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn path(&self, uid: &str) -> Option<PathBuf> {
        setup_path(self.0.dirs.data.as_deref()?, uid)
    }

    /// The stored setup of `uid`, for the sign-in `session` of it.
    fn load(&self, uid: &str, session: u64) -> Setup {
        let Some(path) = self.path(uid) else {
            return Setup::default();
        };
        let mut setup: Setup = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("the backup settings cannot be read: {e}");
                Setup::default()
            }),
            Err(_) => Setup::default(),
        };
        if !setup.key.is_empty() {
            // An earlier build's plain key: to the secret store, and out of the file.
            let old = std::mem::take(&mut setup.key);
            if let Some(old) = key::parse(&setup.salt, &old) {
                setup.kept = key::keep(self.0.host.secrets().as_deref(), uid, &old);
                if !setup.kept {
                    self.shared().held.insert(uid.to_owned(), old);
                }
            }
            let data = self.0.dirs.data.as_deref();
            let written = data.and_then(|data| {
                crate::cache::unless_signed_out(data, uid, session, || write_setup(&path, &setup))
            });
            // Signed out meanwhile: the key goes again, as the file does.
            if written.is_none() {
                self.drop_key(uid);
                return Setup::default();
            }
        }
        setup
    }

    /// What a start does: takes the plain keys of an earlier build out of every account's setup,
    /// signed in or not, and removes what backups cut short by quitting left.
    pub fn upgrade(&self) {
        let Some(data) = self.0.dirs.data.as_deref() else {
            return;
        };
        parts::sweep(data, self.0.host.as_ref());
        let dir = data.join(DIR);
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for path in entries.flatten().map(|e| e.path()) {
            match path.extension().and_then(|e| e.to_str()) {
                // What an interrupted save left, maybe with a key.
                Some("tmp") => {
                    let _ = fs::remove_file(path);
                }
                Some("json") => {
                    if let Some(uid) = path.file_stem().and_then(|s| s.to_str()) {
                        self.load(uid, self.session_of(uid));
                    }
                }
                _ => {}
            }
        }
    }

    /// How often `uid` has been signed out in this run.
    fn session_of(&self, uid: &str) -> u64 {
        let data = self.0.dirs.data.as_deref();
        data.map_or(0, |data| crate::cache::sign_outs(data, uid))
    }

    /// Forgets the key of `uid`, in memory and in the secret store.
    fn drop_key(&self, uid: &str) {
        self.shared().held.remove(uid);
        if let Some(secrets) = self.0.host.secrets()
            && let Err(e) = key::forget(secrets.as_ref(), uid)
        {
            log::warn!("the backup key is not removed: {e}");
        }
    }

    /// Whether the sign-in of `uid` that was followed as `session` has ended. The model hears
    /// of a sign-out a moment after the files may be going, so what removes them is asked too.
    fn gone(&self, uid: &str, session: u64) -> bool {
        (self.0.app.account)().as_deref() != Some(uid) || self.session_of(uid) != session
    }

    /// Changes `uid`'s setup and writes it, if the sign-in `session` of it still stands: nothing
    /// of an account is written after it signed out. Returns whether it was.
    fn change(&self, uid: &str, session: u64, change: impl FnOnce(&mut Setup)) -> bool {
        // Asked before locking: it locks the model, under which the UI calls `view`.
        let signed_in = (self.0.app.account)();
        // Held over the write: a sign-out removes the files before it or after it.
        let data = self.0.dirs.data.as_deref();
        let files = data.map(crate::cache::files);
        let ended = data
            .zip(files.as_ref())
            .is_some_and(|(data, files)| !files.stands(data, uid, session));
        let mut shared = self.shared();
        if ended
            || shared.account.as_deref() != Some(uid)
            || shared.session != session
            || signed_in.as_deref() != Some(uid)
        {
            return false;
        }
        change(&mut shared.setup);
        if let Some(path) = self.path(uid) {
            write_setup(&path, &shared.setup);
        }
        true
    }

    /// Takes in a sign-in or sign-out. Returns whether someone else is signed in now.
    pub fn follow_account(&self) -> bool {
        let account = (self.0.app.account)();
        // Before the setup is read: a sign-out from here on makes it be read again.
        let session = account.as_deref().map_or(0, |uid| self.session_of(uid));
        {
            let shared = self.shared();
            if shared.account == account && shared.session == session {
                return false;
            }
        }
        let setup = account.as_deref().map(|uid| self.load(uid, session));
        let knows = (
            self.0.host.unmetered_wifi().is_some(),
            self.0.host.charging().is_some(),
        );
        let mut shared = self.shared();
        // A request may have followed it meanwhile.
        if shared.account == account && shared.session == session {
            return false;
        }
        if let Some(before) = shared.account.take() {
            shared.held.remove(&before);
        }
        shared.history_bytes = account.as_deref().map_or(0, |uid| self.history_size(uid));
        shared.account = account;
        shared.session = session;
        shared.setup = setup.unwrap_or_default();
        shared.waiting = None;
        shared.looking = None;
        (shared.knows_wifi, shared.knows_charging) = knows;
        true
    }

    /// The bytes of `uid`'s message history a backup would hold.
    fn history_size(&self, uid: &str) -> u64 {
        let history = self.0.dirs.data.as_deref();
        history
            .and_then(|data| History::open(data, uid))
            .map_or(0, |history| history.size().min(HISTORY_BUDGET as u64))
    }

    /// Makes the backup that is due at `now`, if its conditions hold.
    pub fn check(&self, now: i64) {
        let (setup, session) = {
            let shared = self.shared();
            if shared.busy || shared.account.is_none() {
                return;
            }
            (shared.setup.clone(), shared.session)
        };
        let due = setup.due(now);
        if due && !self.has_key(&setup) {
            self.ask_passphrase(now, &setup, session);
            return;
        }
        let waiting = if due {
            setup.waits_for(self.0.host.as_ref())
        } else {
            None
        };
        let changed = std::mem::replace(&mut self.shared().waiting, waiting) != waiting;
        if due && waiting.is_none() {
            self.start(Job::Backup { by_itself: true });
        } else if !changed {
            // No frame for nothing: this runs once a minute.
            return;
        }
        (self.0.app.wake)();
    }

    /// Whether a key is at hand or said to be stored.
    fn has_key(&self, setup: &Setup) -> bool {
        let shared = self.shared();
        setup.kept
            || shared
                .account
                .as_ref()
                .is_some_and(|uid| shared.held.contains_key(uid))
    }

    /// The due backup has no key: says so, once.
    fn ask_passphrase(&self, now: i64, setup: &Setup, session: u64) {
        let asked = setup
            .last
            .is_some_and(|(o, _)| o == Outcome::NeedPassphrase);
        let Some(uid) = self.shared().account.clone().filter(|_| !asked) else {
            return;
        };
        let noted = self.change(&uid, session, |s| {
            s.last = Some((Outcome::NeedPassphrase, now));
        });
        if noted && !setup.last.is_some_and(|(o, _)| o.failed()) {
            self.0.host.failed();
        }
        (self.0.app.wake)();
    }

    /// The key of `uid` for `setup`: the one in memory, else the stored one.
    fn key_of(&self, uid: &str, setup: &Setup) -> Option<Key> {
        let held = self.shared().held.get(uid).cloned();
        held.filter(|k| STANDARD.encode(k.salt) == setup.salt)
            .or_else(|| key::kept(self.0.host.secrets().as_deref(), uid, &setup.salt))
    }

    /// Derives the key of a new passphrase and keeps it.
    fn set_passphrase(&self, uid: &str, session: u64, password: &Password) {
        let Some(new) = Key::new(&password.0) else {
            log::warn!("cannot derive the backup key");
            return;
        };
        // Signed out meanwhile: nothing of the account is stored.
        if self.gone(uid, session) {
            return;
        }
        let secrets = self.0.host.secrets();
        let kept = key::keep(secrets.as_deref(), uid, &new);
        let salt = STANDARD.encode(new.salt);
        if !kept {
            self.shared().held.insert(uid.to_owned(), new);
        }
        self.change(uid, session, |s| {
            s.salt = salt;
            s.kept = kept;
            s.last = None;
            // The next backup is made with the new passphrase.
            s.saved_ms = None;
        });
        // Asked after storing: a sign-out from here on removes the key itself.
        if self.gone(uid, session) {
            self.drop_key(uid);
        }
    }

    fn start(&self, job: Job) {
        // Together: another account may be followed before the thread runs.
        let (uid, session, setup) = {
            let mut shared = self.shared();
            let Some(uid) = shared.account.clone().filter(|_| !shared.busy) else {
                return;
            };
            shared.busy = true;
            (uid, shared.session, shared.setup.clone())
        };
        let backups = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-autobackup-job".into())
            .spawn(move || backups.run(&uid, session, &setup, job));
        if let Err(e) = spawned {
            log::warn!("cannot start the backup: {e}");
            self.shared().busy = false;
        }
    }

    fn run(&self, uid: &str, session: u64, setup: &Setup, job: Job) {
        let now = chrono::Utc::now();
        let at = now.timestamp_millis();
        let work = match job {
            Job::Backup { .. } => Some(Work::Backup),
            Job::Restore(_) | Job::RestoreChats(_) => Some(Work::Restore),
            Job::Test(_) | Job::Thin | Job::Passphrase(_) => None,
        };
        if work.is_some() {
            self.0.host.working(work);
        }
        match job {
            Job::Passphrase(password) => self.set_passphrase(uid, session, &password),
            Job::Backup { by_itself } => {
                let mut made = Made::default();
                let outcome = self.write_backup(uid, session, setup, now, &mut made);
                let size = self.history_size(uid);
                {
                    let mut shared = self.shared();
                    if shared.account.as_deref() == Some(uid) && shared.session == session {
                        shared.history_bytes = size;
                    }
                }
                let noted = self.change(uid, session, |s| {
                    s.last = Some((outcome, at));
                    s.used = None;
                    if outcome == Outcome::Saved {
                        s.saved_ms = Some(at);
                        s.history_cut = made.cut;
                        s.checked = Some(Checked {
                            at,
                            messages: made.messages,
                        });
                        s.checked_file = made.file;
                        s.to_remove = made.to_remove;
                    }
                    if outcome == Outcome::NeedPassphrase {
                        s.kept = false;
                    }
                });
                // Once, not at every retry of the same trouble.
                // Nothing is said of an account that signed out.
                let first = !setup.last.is_some_and(|(l, _)| l.failed());
                if noted && by_itself && outcome.failed() && first {
                    self.0.host.failed();
                }
                log::info!("automatic backup: {outcome:?}");
            }
            Job::Test(password) => {
                let (outcome, used) = match self.look(uid, session, setup, password) {
                    Ok(used) => (Outcome::Tested, Some(used)),
                    Err(e) => (e, None),
                };
                self.change(uid, session, |s| {
                    s.last = Some((outcome, at));
                    s.used = used;
                });
            }
            Job::Restore(password) => {
                let (outcome, used) = self.restore(uid, session, setup, &password);
                self.change(uid, session, |s| {
                    s.last = Some((outcome, at));
                    s.used = used;
                });
            }
            Job::RestoreChats(chats) => {
                let (outcome, used) = self.restore_chats(uid, session, setup, chats);
                self.change(uid, session, |s| {
                    s.last = Some((outcome, at));
                    s.used = used;
                });
            }
            Job::Thin => {
                if let Some(folder) = setup.folder.as_deref() {
                    let keep = [setup.checked_file.as_str()];
                    let host = self.0.host.as_ref();
                    files::prune(host, folder, uid, &keep, at, true);
                }
                self.change(uid, session, |s| s.to_remove = 0);
            }
        }
        self.shared().busy = false;
        if work.is_some() {
            self.0.host.working(None);
        }
        (self.0.app.wake)();
    }

    fn write_backup(
        &self,
        uid: &str,
        session: u64,
        setup: &Setup,
        now: chrono::DateTime<chrono::Utc>,
        made: &mut Made,
    ) -> Outcome {
        let Some(folder) = setup.folder.as_deref() else {
            return Outcome::Folder;
        };
        let Some(key) = self.key_of(uid, setup) else {
            return Outcome::NeedPassphrase;
        };
        // The history is not deleted by hand while a copy of it is made.
        let _history = zalor_model::storage::use_history(uid);
        let mut collected = match archive::collect_files(&self.0.dirs, uid) {
            Ok(files) if !files.is_empty() => files,
            Ok(_) => return Outcome::Data,
            Err(e) => {
                log::warn!("cannot collect the backup: {e}");
                return Outcome::Data;
            }
        };
        if setup.schedule.history
            && let Some(data) = self.0.dirs.data.as_deref()
        {
            match crate::cache::history::export(data, uid, HISTORY_BUDGET) {
                Ok(Some(kept)) => {
                    made.cut = kept.cut;
                    collected.push((format!("{MESSAGES_DIR}/{uid}.json"), kept.data));
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!("cannot collect the message history: {}", e.kind());
                    return Outcome::Data;
                }
            }
        }
        let collected = sorted(collected);
        // Every part must read as a restore would read it.
        let Ok(chats) = contents(&collected, uid).and_then(|c| look::chats(&collected, &c, uid))
        else {
            log::warn!("cannot read back what was collected for the backup");
            return Outcome::Data;
        };
        let Some(sealed) = archive::write_archive(&collected, now.timestamp_millis())
            .ok()
            .and_then(|plain| key.seal(&plain))
        else {
            return Outcome::Data;
        };
        // Signed out meanwhile: the account's data must not leave after that.
        if self.gone(uid, session) {
            return Outcome::Data;
        }
        let host = self.0.host.as_ref();
        let temp = files::names(uid, now).1;
        let data = self.0.dirs.data.as_deref();
        let _note = data.and_then(|data| parts::Note::new(data, folder, &temp));
        let written = files::write(host, folder, uid, now, &sealed, |back| {
            // It opens and holds what was put in.
            key.open(back)
                .and_then(|plain| archive::read_archive(&plain).ok())
                .is_some_and(|back| back == collected)
                // Signed out while it was written: it goes again.
                && !self.gone(uid, session)
        });
        match written {
            // Signed out between the check and the file's name: it goes again, and no older
            // backup goes on its account.
            Ok(file) if self.gone(uid, session) => {
                files::discard(host, folder, &file);
                Outcome::Data
            }
            Ok(file) => {
                made.messages = (self.0.app.shown)(chats.ids())
                    .map(|shown| chats.list(&shown).iter().map(|c| c.messages).sum());
                let thin = setup.thin == Some(true);
                let keep = [file.as_str()];
                let at = now.timestamp_millis();
                made.to_remove = files::prune(host, folder, uid, &keep, at, thin);
                if setup.thin == Some(false) {
                    made.to_remove = 0;
                }
                made.file = file;
                Outcome::Saved
            }
            Err(files::Unwritten::Folder) => Outcome::Folder,
            Err(files::Unwritten::Room) => Outcome::NoRoom,
            Err(files::Unwritten::Verify) => Outcome::Verify,
        }
    }

    /// What the newest backup of `uid` that opens with `password` holds, and which one it is.
    /// One that does not read, open or hold what it should is passed over for the next older.
    fn open_newest(
        &self,
        uid: &str,
        setup: &Setup,
        password: &Password,
    ) -> Result<Opened, Outcome> {
        let folder = setup.folder.as_deref().ok_or(Outcome::Folder)?;
        let host = self.0.host.as_ref();
        let names = host.list(folder).map_err(|_| Outcome::Folder)?;
        let mut first = None;
        for (skipped, found) in (0..).zip(files::finished(&names, uid).into_iter().take(MAX_TRIES))
        {
            match self.open_file(uid, folder, &found.file, password) {
                Ok((contents, chats)) => {
                    let used = Used {
                        at: found.at,
                        skipped,
                    };
                    return Ok(Opened {
                        contents,
                        chats,
                        used,
                        file: found.file,
                    });
                }
                Err(e) => first = first.or(Some(e)),
            }
        }
        Err(first.unwrap_or(Outcome::NoBackup))
    }

    /// Reads one backup of the folder whole, in memory.
    fn open_file(
        &self,
        uid: &str,
        folder: &str,
        file: &str,
        password: &Password,
    ) -> Result<(Contents, look::Chats), Outcome> {
        let bytes = self
            .0
            .host
            .read(folder, file)
            .map_err(|_| Outcome::Folder)?;
        let plain = archive::open(&bytes, &password.0).ok_or(Outcome::WrongPassphrase)?;
        let files = archive::read_archive(&plain).map_err(|_| Outcome::Verify)?;
        let contents = contents(&files, uid)?;
        let chats = look::chats(&files, &contents, uid)?;
        Ok((contents, chats))
    }

    /// Opens the newest good backup and lists what it holds; nothing is changed.
    fn look(
        &self,
        uid: &str,
        session: u64,
        setup: &Setup,
        password: Password,
    ) -> Result<Used, Outcome> {
        let opened = self.open_newest(uid, setup, &password)?;
        let shown = (self.0.app.shown)(opened.chats.ids());
        let look = Arc::new(Look {
            at: opened.used.at,
            withheld: shown.is_none(),
            chats: opened.chats.list(&shown.unwrap_or_default()),
        });
        let mut shared = self.shared();
        if shared.account.as_deref() == Some(uid) && shared.session == session {
            shared.looking = Some(Looking {
                password,
                file: opened.file,
                look,
            });
        }
        Ok(opened.used)
    }

    /// Brings back the chosen chats of the backup that was looked into.
    fn restore_chats(
        &self,
        uid: &str,
        session: u64,
        setup: &Setup,
        chats: Vec<String>,
    ) -> (Outcome, Option<Used>) {
        let Some(looking) = self.shared().looking.take() else {
            return (Outcome::NoBackup, None);
        };
        let Some(folder) = setup.folder.as_deref() else {
            return (Outcome::Folder, None);
        };
        // Only what was listed: never a hidden chat's.
        let listed: HashSet<&str> = looking.look.chats.iter().map(|c| c.conv.as_str()).collect();
        let picked = chats
            .into_iter()
            .filter(|c| listed.contains(c.as_str()))
            .map(ConvId::new)
            .collect();
        // Nor one hidden since.
        let Some(picked) = (self.0.app.shown)(picked) else {
            return (Outcome::Data, None);
        };
        let picked: HashSet<ConvId> = picked.into_iter().collect();
        match self.open_file(uid, folder, &looking.file, &looking.password) {
            Ok((contents, _)) => {
                let outcome = self.put_back(uid, session, look::only(contents, &picked));
                let used = Used {
                    at: looking.look.at,
                    skipped: 0,
                };
                (outcome, Some(used))
            }
            Err(e) => (e, None),
        }
    }

    /// Brings back the chats cache and the drafts: only this account's, and only those.
    fn restore(
        &self,
        uid: &str,
        session: u64,
        setup: &Setup,
        password: &Password,
    ) -> (Outcome, Option<Used>) {
        let opened = match self.open_newest(uid, setup, password) {
            Ok(opened) => opened,
            Err(e) => return (e, None),
        };
        let used = opened.used;
        match self.put_back(uid, session, opened.contents) {
            Outcome::Restored => (Outcome::Restored, Some(used)),
            e => (e, None),
        }
    }

    /// Adds what was read from a backup to what is here.
    fn put_back(&self, uid: &str, session: u64, contents: Contents) -> Outcome {
        let (snapshot, drafts, messages, stickers, writing, locked) = contents;
        if self.gone(uid, session) {
            return Outcome::Data;
        }
        if let (Some(messages), Some(data)) = (messages, self.0.dirs.data.as_deref()) {
            if let Err(e) = crate::cache::history::import(data, uid, session, &messages) {
                log::warn!("cannot restore the message history: {}", e.kind());
                return Outcome::Data;
            }
            // The synced copy may hold what was removed since the backup was made.
            crate::real::scrub_restored(data, uid);
        }
        if let Some(data) = self.0.dirs.data.as_deref() {
            let dirs = Dirs {
                data: Some(data.to_owned()),
                config: None,
            };
            let write = || archive::write_files(&dirs, &stickers);
            match crate::cache::unless_signed_out(data, uid, session, write) {
                Some(Ok(())) => {}
                Some(Err(e)) => {
                    log::warn!("cannot restore own stickers: {}", e.kind());
                    return Outcome::Data;
                }
                None => return Outcome::Data,
            }
        }
        // Also when the account signed out and in again while this ran.
        if self.gone(uid, session) {
            return Outcome::Data;
        }
        // Before anything of it is on the screen.
        if locked {
            zalor_ui::restored_lock::ask(uid);
        }
        (self.0.app.restore)(uid, snapshot, drafts, writing);
        Outcome::Restored
    }
}

/// What a restore brings back.
/// The chat cache, the drafts, the message history and the files of own stickers of a backup,
/// and whether it was made with an app lock.
type Contents = (
    Option<Snapshot>,
    Drafts,
    Option<Vec<u8>>,
    Vec<(String, Vec<u8>)>,
    Option<WritingData>,
    bool,
);

/// A backup read from the folder.
struct Opened {
    contents: Contents,
    chats: look::Chats,
    used: Used,
    file: String,
}

/// What became of a backup that was written.
#[derive(Default)]
struct Made {
    /// Older history did not fit.
    cut: bool,
    file: String,
    messages: Option<u64>,
    to_remove: u32,
}

/// The chats cache and drafts of `uid` in an archive's files.
fn contents(files: &[(String, Vec<u8>)], uid: &str) -> Result<Contents, Outcome> {
    let drafts = format!("{DRAFTS_DIR}/{uid}.json");
    let cache = format!("{CACHE_DIR}/{uid}.json");
    let find = |wanted: &str| files.iter().find(|(name, _)| name == wanted);
    let drafts = match find(&drafts).map(|(_, data)| serde_json::from_slice::<Drafts>(data)) {
        Some(Ok(mut drafts)) => {
            let decode = |draft: &mut StoredDraft| {
                draft.images.retain_mut(|image| {
                    let name = format!("{DRAFTS_DIR}/{uid}/{}.png", image.hash);
                    let pixels = find(&name)
                        .and_then(|(_, png)| zalor_ui::picture::decode_own(png).ok())
                        .map(image::DynamicImage::into_rgba8)
                        .filter(|p| p.dimensions() == (image.width, image.height));
                    match pixels {
                        Some(pixels) => {
                            image.rgba = pixels.into_raw().into();
                            true
                        }
                        None => false,
                    }
                });
            };
            for draft in drafts.values_mut() {
                decode(draft);
                if let Some(older) = &mut draft.older {
                    decode(older);
                }
            }
            drafts
        }
        Some(Err(_)) => return Err(Outcome::Verify),
        None => Drafts::new(),
    };
    let snapshot = match find(&cache) {
        Some((_, data)) => match serde_json::from_slice::<Snapshot>(data) {
            // The name says whose; the cache says it too, and both must.
            Ok(mut snapshot) if snapshot.account.user_id.as_str() == uid => {
                let now = Timestamp(chrono::Utc::now().timestamp_millis());
                snapshot.arrangement.drop_overdue(now);
                Some(snapshot)
            }
            _ => return Err(Outcome::Verify),
        },
        None => None,
    };
    let messages = format!("{MESSAGES_DIR}/{uid}.json");
    let messages = find(&messages).map(|(_, data)| data.clone());
    let stickers = [MY_STICKERS_DIR, OWN_STICKERS_DIR]
        .iter()
        .filter_map(|dir| find(&format!("{dir}/{uid}.json")).cloned())
        .collect();
    let writing = format!("{WRITING_DIR}/{uid}.json");
    let writing = match find(&writing).map(|(_, data)| WritingData::from_file(data)) {
        Some(Ok(writing)) => Some(writing),
        Some(Err(_)) => return Err(Outcome::Verify),
        None => None,
    };
    let locked = archive::had_app_lock(files, uid);
    Ok((snapshot, drafts, messages, stickers, writing, locked))
}

/// Whether the setup at `path` says its key is in the secret store.
pub(crate) fn says_kept(path: &Path) -> bool {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Setup>(&bytes).ok())
        .is_some_and(|setup| setup.kept)
}

/// Writes a setup: atomically and for its owner only.
fn write_setup(path: &Path, setup: &Setup) {
    let written = serde_json::to_vec(setup)
        .map_err(io::Error::other)
        .and_then(|bytes| {
            fs::create_dir_all(path.parent().unwrap_or(path))?;
            zalo_client::session::write_private_with(path, &bytes, true).map_err(io::Error::other)
        });
    if let Err(e) = written {
        log::warn!("the backup settings are not saved: {e}");
    }
}

/// [`archive::read_archive`] gives the files by name.
fn sorted(mut files: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    files.sort();
    files
}

impl zalor_ui::auto_backup::AutoBackup for AutoBackup {
    fn view(&self) -> Option<View> {
        let shared = self.shared();
        shared.account.as_ref()?;
        let setup = &shared.setup;
        Some(View {
            schedule: setup.schedule,
            folder: setup.folder.as_ref().map(|_| setup.folder_name.clone()),
            has_passphrase: setup.kept
                || shared
                    .account
                    .as_ref()
                    .is_some_and(|uid| shared.held.contains_key(uid)),
            kept: setup.kept,
            used: setup.used,
            busy: shared.busy,
            last: setup.last,
            waiting: shared.waiting,
            knows_wifi: shared.knows_wifi,
            knows_charging: shared.knows_charging,
            history_bytes: shared.history_bytes,
            history_cut: setup.schedule.history && setup.history_cut,
            checked: setup.checked,
            look: shared.looking.as_ref().map(|l| Arc::clone(&l.look)),
            thinning: setup.thin,
            to_remove: setup.to_remove,
        })
    }

    fn request(&self, request: Request) {
        // Not under the model's lock: the account is the one last followed.
        let followed = {
            let shared = self.shared();
            shared.account.clone().map(|uid| (uid, shared.session))
        };
        match followed {
            Some((uid, session)) if self.session_of(&uid) == session => self.handle(&uid, request),
            // Signed in since the last look: look now, on a thread that may ask the model.
            _ => {
                let backups = self.clone();
                let spawned = std::thread::Builder::new()
                    .name("zalor-autobackup-ask".into())
                    .spawn(move || {
                        backups.follow_account();
                        let uid = backups.shared().account.clone();
                        if let Some(uid) = uid {
                            backups.handle(&uid, request);
                            (backups.0.app.wake)();
                        }
                    });
                if let Err(e) = spawned {
                    log::warn!("the backup request is not taken: {e}");
                }
            }
        }
    }
}

impl AutoBackup {
    fn handle(&self, uid: &str, request: Request) {
        match request {
            Request::Schedule(schedule) => self.edit(uid, move |s| s.schedule = schedule),
            Request::Folder { path, name } => self.edit(uid, move |s| {
                s.folder = Some(path);
                s.folder_name = name;
                s.saved_ms = None;
                s.last = None;
                // Another folder's backups.
                s.checked_file.clear();
                s.to_remove = 0;
            }),
            Request::ChooseFolder => self.0.host.choose_folder(),
            Request::Passphrase(password) => self.start(Job::Passphrase(password)),
            Request::Now => self.start(Job::Backup { by_itself: false }),
            Request::Test(password) => self.start(Job::Test(password)),
            Request::Restore(password) => self.start(Job::Restore(password)),
            Request::RestoreChats(chats) => self.start(Job::RestoreChats(chats)),
            Request::CloseLook => self.shared().looking = None,
            Request::Thin(on) => {
                self.edit(uid, move |s| s.thin = Some(on));
                if on {
                    self.start(Job::Thin);
                }
            }
        }
    }

    /// A change from the UI thread, which may hold the model's lock: it shows at once and is
    /// written on a thread of its own ([`Self::change`] asks the model who is signed in).
    fn edit(&self, uid: &str, edit: impl FnOnce(&mut Setup)) {
        {
            let mut shared = self.shared();
            if shared.account.as_deref() != Some(uid) {
                return;
            }
            edit(&mut shared.setup);
        }
        let session = self.shared().session;
        let backups = self.clone();
        let uid = uid.to_owned();
        let spawned = std::thread::Builder::new()
            .name("zalor-autobackup-save".into())
            .spawn(move || {
                backups.change(&uid, session, |_| {});
            });
        if let Err(e) = spawned {
            log::warn!("the backup settings are not saved: {e}");
        }
    }
}

#[cfg(test)]
mod tests;
