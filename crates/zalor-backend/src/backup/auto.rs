//! Backups made on a schedule into a folder the user chose, for the desktop and Android apps.
//!
//! Each account has its own setup in `<data>/auto-backup/<uid>.json`, which sign-out removes:
//! the schedule, the folder, the key derived from the passphrase (never the passphrase itself)
//! and how the last job went. A backup is the archive of [`super::archive`], sealed, so the
//! desktop's "Restore" opens it too. After writing, it is read back and opened again; older
//! automatic backups of the same account beyond the number kept are removed. Nothing else in the
//! folder is touched.
//!
//! The work runs while the app runs: a thread looks every few seconds at who is signed in and
//! once a minute at what is due.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use zalor_model::{ClientEvent, ConvId, Snapshot, StoredDraft};
use zalor_ui::auto_backup::{Outcome, Request, Schedule, View, Waiting};
use zalor_ui::{Password, SharedModel, Waker};

use super::archive::{self, Dirs, Key};
use super::{CACHE_DIR, DRAFTS_DIR};

/// The folder of the setups in the data directory.
pub const DIR: &str = "auto-backup";
/// A failed backup is tried again after this long.
const RETRY_MS: i64 = 60 * 60 * 1000;
const PREFIX: &str = "zalor-auto-";
const SUFFIX: &str = ".zalorbak";
/// How often the signed-in account is looked at, and every how many looks what is due. Seldom:
/// on a phone the thread wakes for this as long as the app is delivering messages.
const LOOK: Duration = Duration::from_secs(5);
const LOOKS_PER_CHECK: u32 = 12;

/// What the platform does for the backups. The folder is a path on the desktop and a document
/// tree's address on Android. Every method may block: none is called on the UI thread but
/// [`Self::choose_folder`].
pub trait Host: Send + Sync {
    /// The names of the files in `folder`.
    fn list(&self, folder: &str) -> io::Result<Vec<String>>;
    fn read(&self, folder: &str, name: &str) -> io::Result<Vec<u8>>;
    /// Writes a new file.
    fn write(&self, folder: &str, name: &str, bytes: &[u8]) -> io::Result<()>;
    fn remove(&self, folder: &str, name: &str) -> io::Result<()>;
    /// Opens the system's folder picker, which answers with [`Request::Folder`].
    fn choose_folder(&self) {}
    /// Whether the network is an unmetered Wi-Fi; `None` where that cannot be told.
    fn unmetered_wifi(&self) -> Option<bool> {
        None
    }
    fn charging(&self) -> Option<bool> {
        None
    }
    /// A backup made by itself failed: tell the user.
    fn failed(&self) {}
}

/// The drafts of an archive, by conversation.
pub type Drafts = BTreeMap<String, StoredDraft>;

type Restore = Box<dyn Fn(&str, Option<Snapshot>, Drafts) + Send + Sync>;

/// The running app, as far as backups need it.
pub struct App {
    /// The signed-in account.
    pub account: Box<dyn Fn() -> Option<String> + Send + Sync>,
    /// Puts a restored chat cache and drafts into the running app. Only adds: what the app has
    /// now is newer than any backup.
    pub restore: Restore,
    /// Draws a frame: the status changed.
    pub wake: Box<dyn Fn() + Send + Sync>,
}

impl App {
    pub fn of(model: SharedModel, waker: Waker) -> Self {
        let account_of = model.clone();
        Self {
            account: Box::new(move || {
                let core = account_of.lock();
                core.state()
                    .account()
                    .map(|a| a.user_id.as_str().to_owned())
            }),
            restore: Box::new(move |uid, snapshot, drafts| {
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
    /// The passphrase's salt and the key derived with it, base64.
    salt: String,
    key: String,
    last: Option<(Outcome, i64)>,
    /// When a backup was last saved.
    saved_ms: Option<i64>,
}

impl Setup {
    fn key(&self) -> Option<Key> {
        Some(Key {
            salt: STANDARD.decode(&self.salt).ok()?.try_into().ok()?,
            key: STANDARD.decode(&self.key).ok()?.try_into().ok()?,
        })
    }

    /// Whether a backup is to be made at `now`, conditions aside.
    fn due(&self, now: i64) -> bool {
        if !self.schedule.enabled || self.folder.is_none() || self.key().is_none() {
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
    /// The signed-in account's setup, as last read or written.
    setup: Setup,
    busy: bool,
    waiting: Option<Waiting>,
    knows_wifi: bool,
    knows_charging: bool,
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
    Passphrase(Password),
}

fn setup_path(data: &Path, uid: &str) -> Option<PathBuf> {
    crate::cache::path_for(data, uid)?;
    Some(data.join(DIR).join(format!("{uid}.json")))
}

/// The start of the names of `uid`'s backups: it must not name the account.
fn name_prefix(uid: &str) -> String {
    use md5::{Digest, Md5};
    let hash = Md5::digest(uid.as_bytes());
    let tag = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    format!("{PREFIX}{tag:08x}-")
}

/// Whether `rest` is what follows the prefix in a name made here. A copy a sync tool or the
/// user made of a backup is not one, and is never removed.
fn made_here(rest: &str) -> bool {
    rest.strip_suffix(SUFFIX).is_some_and(|time| {
        time.len() == 18
            && time.bytes().enumerate().all(|(i, b)| {
                if i == 8 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
    })
}

/// The names among `names` that are `uid`'s backups, the newest first.
fn backups_of(names: Vec<String>, uid: &str) -> Vec<String> {
    let prefix = name_prefix(uid);
    let mut names: Vec<String> = names
        .into_iter()
        .filter(|n| n.strip_prefix(&prefix).is_some_and(made_here))
        .collect();
    // The names end in the time they were made.
    names.sort_unstable_by(|a, b| b.cmp(a));
    names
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
                let mut looks = 0u32;
                loop {
                    std::thread::sleep(LOOK);
                    let changed = backups.follow_account();
                    looks += 1;
                    // Soon after a sign-in too: a missed backup is made then.
                    if changed || looks >= LOOKS_PER_CHECK {
                        looks = 0;
                        backups.check(chrono::Utc::now().timestamp_millis());
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("no automatic backups: {e}");
        }
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.0.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn load(&self, uid: &str) -> Setup {
        let Some(path) = self.0.dirs.data.as_deref().and_then(|d| setup_path(d, uid)) else {
            return Setup::default();
        };
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("the backup settings cannot be read: {e}");
                Setup::default()
            }),
            Err(_) => Setup::default(),
        }
    }

    /// Changes `uid`'s setup and writes it, if `uid` is still signed in: nothing of an account
    /// is written after it signed out.
    fn change(&self, uid: &str, change: impl FnOnce(&mut Setup)) {
        // Asked before locking: it locks the model, under which the UI calls `view`.
        let signed_in = (self.0.app.account)();
        let mut shared = self.shared();
        if shared.account.as_deref() != Some(uid) || signed_in.as_deref() != Some(uid) {
            return;
        }
        change(&mut shared.setup);
        let Some(path) = self.0.dirs.data.as_deref().and_then(|d| setup_path(d, uid)) else {
            return;
        };
        let written = serde_json::to_vec(&shared.setup)
            .map_err(io::Error::other)
            .and_then(|bytes| {
                fs::create_dir_all(path.parent().unwrap_or(&path))?;
                zalo_client::session::write_private_with(&path, &bytes, true)
                    .map_err(io::Error::other)
            });
        if let Err(e) = written {
            log::warn!("the backup settings are not saved: {e}");
        }
    }

    /// Takes in a sign-in or sign-out. Returns whether someone else is signed in now.
    pub fn follow_account(&self) -> bool {
        let account = (self.0.app.account)();
        if self.shared().account == account {
            return false;
        }
        let setup = account.as_deref().map(|uid| self.load(uid));
        let knows = (
            self.0.host.unmetered_wifi().is_some(),
            self.0.host.charging().is_some(),
        );
        let mut shared = self.shared();
        shared.account = account;
        shared.setup = setup.unwrap_or_default();
        shared.waiting = None;
        (shared.knows_wifi, shared.knows_charging) = knows;
        true
    }

    /// Makes the backup that is due at `now`, if its conditions hold.
    pub fn check(&self, now: i64) {
        let setup = {
            let shared = self.shared();
            if shared.busy || shared.account.is_none() {
                return;
            }
            shared.setup.clone()
        };
        let due = setup.due(now);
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

    fn start(&self, job: Job) {
        // Together: another account may be followed before the thread runs.
        let (uid, setup) = {
            let mut shared = self.shared();
            let Some(uid) = shared.account.clone().filter(|_| !shared.busy) else {
                return;
            };
            shared.busy = true;
            (uid, shared.setup.clone())
        };
        let backups = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-autobackup-job".into())
            .spawn(move || backups.run(&uid, &setup, job));
        if let Err(e) = spawned {
            log::warn!("cannot start the backup: {e}");
            self.shared().busy = false;
        }
    }

    fn run(&self, uid: &str, setup: &Setup, job: Job) {
        let now = chrono::Utc::now();
        match job {
            Job::Passphrase(password) => match Key::new(&password.0) {
                Some(key) => self.change(uid, |s| {
                    s.salt = STANDARD.encode(key.salt);
                    s.key = STANDARD.encode(key.key);
                    s.last = None;
                    // The next backup is made with the new passphrase.
                    s.saved_ms = None;
                }),
                None => log::warn!("cannot derive the backup key"),
            },
            Job::Backup { by_itself } => {
                let outcome = self.back_up(uid, setup, now);
                let at = now.timestamp_millis();
                self.change(uid, |s| {
                    s.last = Some((outcome, at));
                    if outcome == Outcome::Saved {
                        s.saved_ms = Some(at);
                    }
                });
                // Once, not at every retry of the same trouble.
                if by_itself && outcome.failed() && !setup.last.is_some_and(|(l, _)| l.failed()) {
                    self.0.host.failed();
                }
                log::info!("automatic backup: {outcome:?}");
            }
            Job::Test(password) => {
                let outcome = match self.open_newest(uid, setup, &password) {
                    Ok(_) => Outcome::Tested,
                    Err(e) => e,
                };
                self.change(uid, |s| {
                    s.last = Some((outcome, now.timestamp_millis()));
                });
            }
            Job::Restore(password) => {
                let outcome = self.restore(uid, setup, &password);
                self.change(uid, |s| {
                    s.last = Some((outcome, now.timestamp_millis()));
                });
            }
        }
        self.shared().busy = false;
        (self.0.app.wake)();
    }

    fn back_up(&self, uid: &str, setup: &Setup, now: chrono::DateTime<chrono::Utc>) -> Outcome {
        let (Some(folder), Some(key)) = (setup.folder.as_deref(), setup.key()) else {
            return Outcome::Folder;
        };
        let files = match archive::collect_files(&self.0.dirs, uid) {
            Ok(files) if !files.is_empty() => files,
            Ok(_) => return Outcome::Data,
            Err(e) => {
                log::warn!("cannot collect the backup: {e}");
                return Outcome::Data;
            }
        };
        let Some(sealed) = archive::write_archive(&files, now.timestamp_millis())
            .ok()
            .and_then(|plain| key.seal(&plain))
        else {
            return Outcome::Data;
        };
        // Signed out meanwhile: the account's data must not leave after that.
        if (self.0.app.account)().as_deref() != Some(uid) {
            return Outcome::Data;
        }
        let name = format!(
            "{}{}{SUFFIX}",
            name_prefix(uid),
            now.format("%Y%m%d-%H%M%S%3f")
        );
        let host = self.0.host.as_ref();
        if let Err(e) = host.write(folder, &name, &sealed) {
            log::warn!("cannot write the backup: {}", e.kind());
            let _ = host.remove(folder, &name);
            return Outcome::Folder;
        }
        // The restore test: what is in the folder opens and holds what was put in.
        let back = host
            .read(folder, &name)
            .ok()
            .and_then(|bytes| key.open(&bytes))
            .and_then(|plain| archive::read_archive(&plain).ok());
        if back.as_ref() != Some(&sorted(files)) {
            let _ = host.remove(folder, &name);
            return Outcome::Verify;
        }
        let keep = usize::from(setup.schedule.keep.max(1));
        match host.list(folder) {
            Ok(names) => {
                // The new one counts among those kept and is never removed, even where a clock
                // that was wrong left names that sort after it.
                let older = backups_of(names, uid).into_iter().filter(|n| *n != name);
                for old in older.skip(keep - 1) {
                    if let Err(e) = host.remove(folder, &old) {
                        log::warn!("an old backup is not removed: {}", e.kind());
                    }
                }
            }
            Err(e) => log::warn!("old backups are not removed: {}", e.kind()),
        }
        Outcome::Saved
    }

    /// The files of the newest backup of `uid`, opened with `password`.
    fn open_newest(
        &self,
        uid: &str,
        setup: &Setup,
        password: &Password,
    ) -> Result<Vec<(String, Vec<u8>)>, Outcome> {
        let folder = setup.folder.as_deref().ok_or(Outcome::Folder)?;
        let host = self.0.host.as_ref();
        let names = host.list(folder).map_err(|_| Outcome::Folder)?;
        let name = backups_of(names, uid)
            .into_iter()
            .next()
            .ok_or(Outcome::NoBackup)?;
        let bytes = host.read(folder, &name).map_err(|_| Outcome::Folder)?;
        let plain = archive::open(&bytes, &password.0).ok_or(Outcome::WrongPassphrase)?;
        archive::read_archive(&plain).map_err(|_| Outcome::Verify)
    }

    /// Brings back the chats cache and the drafts: only this account's, and only those.
    fn restore(&self, uid: &str, setup: &Setup, password: &Password) -> Outcome {
        let files = match self.open_newest(uid, setup, password) {
            Ok(files) => files,
            Err(e) => return e,
        };
        if (self.0.app.account)().as_deref() != Some(uid) {
            return Outcome::Data;
        }
        let drafts = format!("{DRAFTS_DIR}/{uid}.json");
        let cache = format!("{CACHE_DIR}/{uid}.json");
        let find = |wanted: &str| files.iter().find(|(name, _)| name == wanted);
        let drafts = match find(&drafts).map(|(_, data)| serde_json::from_slice::<Drafts>(data)) {
            Some(Ok(drafts)) => drafts,
            Some(Err(_)) => return Outcome::Verify,
            None => Drafts::new(),
        };
        let snapshot = match find(&cache) {
            Some((_, data)) => match serde_json::from_slice::<Snapshot>(data) {
                // The name says whose; the cache says it too, and both must.
                Ok(snapshot) if snapshot.account.user_id.as_str() == uid => Some(snapshot),
                _ => return Outcome::Verify,
            },
            None => None,
        };
        (self.0.app.restore)(uid, snapshot, drafts);
        Outcome::Restored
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
            has_passphrase: !setup.key.is_empty(),
            busy: shared.busy,
            last: setup.last,
            waiting: shared.waiting,
            knows_wifi: shared.knows_wifi,
            knows_charging: shared.knows_charging,
        })
    }

    fn request(&self, request: Request) {
        // Not under the model's lock: the account is the one last followed.
        let Some(uid) = self.shared().account.clone() else {
            return;
        };
        match request {
            Request::Schedule(schedule) => self.edit(&uid, move |s| s.schedule = schedule),
            Request::Folder { path, name } => self.edit(&uid, move |s| {
                s.folder = Some(path);
                s.folder_name = name;
                s.saved_ms = None;
                s.last = None;
            }),
            Request::ChooseFolder => self.0.host.choose_folder(),
            Request::Passphrase(password) => self.start(Job::Passphrase(password)),
            Request::Now => self.start(Job::Backup { by_itself: false }),
            Request::Test(password) => self.start(Job::Test(password)),
            Request::Restore(password) => self.start(Job::Restore(password)),
        }
    }
}

impl AutoBackup {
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
        let backups = self.clone();
        let uid = uid.to_owned();
        let spawned = std::thread::Builder::new()
            .name("zalor-autobackup-save".into())
            .spawn(move || backups.change(&uid, |_| {}));
        if let Err(e) = spawned {
            log::warn!("the backup settings are not saved: {e}");
        }
    }
}

/// The folder as a directory: the desktop.
#[derive(Default)]
pub struct FsHost {
    /// Told when a scheduled backup fails.
    pub on_failed: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Host for FsHost {
    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        fs::read_dir(folder)?
            .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
            .collect()
    }

    fn read(&self, folder: &str, name: &str) -> io::Result<Vec<u8>> {
        fs::read(Path::new(folder).join(name))
    }

    fn write(&self, folder: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
        // A folder that went (an unplugged disk) is not made anew.
        if !Path::new(folder).is_dir() {
            return Err(io::ErrorKind::NotFound.into());
        }
        zalo_client::session::write_private_with(&Path::new(folder).join(name), bytes, true)
            .map_err(io::Error::other)
    }

    fn remove(&self, folder: &str, name: &str) -> io::Result<()> {
        fs::remove_file(Path::new(folder).join(name))
    }

    /// Linux: on mains power, or a machine without a battery.
    fn charging(&self) -> Option<bool> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let supplies = fs::read_dir("/sys/class/power_supply").ok()?;
        let mut battery = false;
        for supply in supplies.flatten() {
            let read = |file| fs::read_to_string(supply.path().join(file)).unwrap_or_default();
            // A mouse's battery is not the computer's.
            if read("scope").trim() == "Device" {
                continue;
            }
            match read("type").trim() {
                "Battery" => battery = true,
                _ if read("online").trim() == "1" => return Some(true),
                _ => {}
            }
        }
        Some(!battery)
    }

    fn failed(&self) {
        if let Some(on_failed) = &self.on_failed {
            on_failed();
        }
    }
}

#[cfg(test)]
mod tests;
