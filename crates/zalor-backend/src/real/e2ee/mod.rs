//! End-to-end encrypted 1-1 chats (`docs/re/e2ee.md`), on top of `zalo-e2ee`.
//!
//! - On every realtime connection the list of E2EE peers is read (ws 563, read-only, as Zalo
//!   Web does on every start); those chats get a lock. If this computer has registered keys,
//!   ws 564 checks that the server still has them.
//! - Registering this computer as an E2EE device (ws 540 bundle, then 541/543 session setup with
//!   the account's other devices) changes the account's state, so it happens only when the user
//!   confirms it in the app ([`setup`]). Without it, E2EE chats say how to read them.
//! - Incoming messages of E2EE cmds/queues (551, 513/515/713/715, 535) are decrypted before they
//!   reach the model; an unreadable one shows [`UNREADABLE_TEXT`].
//! - Session setup items (`eesession`, cmds 543/544 pushed or pulled) are processed and
//!   acknowledged (544/545) when registered.
//! - A message to an E2EE peer (text, formatted text, reply, sticker, photo, file) is encrypted
//!   for each of its devices and each other device of the account (541/543 first where a
//!   session is missing), then sent with `/api/e2ee/pc/message/<kind>`
//!   ([`send_to_peer`]; photos and files are encrypted before upload, [`attach`]).
//! - Lifecycle: 549 prekey requests (542 refill, 540 renewal), 548 key deletions, 550
//!   unsupported devices, 580/581 E2EE off/on with a peer.
//! - Groups ([`group`]): sender keys over 561, `/api/e2ee/pc/group/sms`, 552/514 messages.
//! - Trust ([`trust`]): messages that came in the clear are marked, changed keys are told
//!   once, and a chat whose encryption was turned off holds sends until the user has seen it.
//! - Delivery receipts of E2EE 1-1 messages go to `/api/e2ee/pc/t/message/delivered`.
//!
//! The store is `<data dir>/e2ee/<uid>.json`, mode 0600, sealed with AES-256-GCM under a key
//! kept in the OS keyring (`e2ee:<uid>` of the `zalor` service); without a keyring it stays a
//! plain 0600 file (with a warning in the log). Other processes can have the same store open:
//! each use of it is one locked read-change-write ([`shared`]).

pub(super) mod attach;
pub(super) mod contact;
pub(super) mod group;
pub(super) mod off;
mod pending;
mod reopen;
mod send;
mod sent;
mod sessions;
pub(super) mod setup;
pub(in crate::real) mod shared;
pub(super) mod trust;
mod vault;

#[cfg(test)]
pub(in crate::real) use reopen::NO_TIMER;
pub(in crate::real) use reopen::watch;
pub(in crate::real) use send::*;
pub(in crate::real) use sessions::*;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
pub(in crate::real) use vault::*;

use rand_core::{OsRng, RngCore};
use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::GroupMsg;
use zalo_client::api::e2ee::{
    E2eeDelivered, E2eeKind, GetE2eeGroups, SendE2ee, e2ee_group_ids, sent_msg_id,
};
use zalo_client::session::SecretBackend;
use zalo_e2ee::content;
use zalo_e2ee::identity::{PrekeyAction, PrekeyRequest};
use zalo_e2ee::journal::envelope_id;
use zalo_e2ee::media::{self, MediaKey};
use zalo_e2ee::outgoing::{self, Entry};
use zalo_e2ee::protocol::{self, BundleError, DeleteKind, SessionControl, SessionItem, cmd};
use zalo_e2ee::{Address, E2eeStore, LocalIdentity, PreKeyBundle, device};
use zalo_realtime::{ChatMessage, E2eeSessionEvent, RealtimeHandle, ThreadKind};
use zalor_model::e2ee::{GROUP_UNREADABLE_TEXT, SetupCommand, SetupStep, UNREADABLE_TEXT};
use zalor_model::{ClientEvent, ConvId, E2eeStatus, LocalId, MsgId};

use super::{Live, map};

/// The cmds of live 1-1 and group pushes.
const LIVE_PUSHES: [i64; 2] = [501, 521];

/// Directory of the stores, below the data directory.
const STORE_DIR: &str = "e2ee";
/// `ZALOR_E2EE=register` registers this computer's keys on connection, without asking: for
/// development. Users do it in the app.
const REGISTER_ENV: &str = "ZALOR_E2EE";

// The notices are i18n keys (`crates/zalor-ui/assets/lang/*.txt`): the UI shows their text
// in the user's language (`zalor_ui::e2ee`).

/// The chat is E2EE and this computer has no keys.
pub(super) const NOT_SET_UP: &str = "e2ee.not_set_up";
/// Registered, but the phone (or the contact) has no session with this computer yet.
pub(super) const WAITING_FOR_PHONE: &str = "e2ee.waiting_for_phone";
/// The server has another key for this computer's slot (another Zalo PC registered).
pub(super) const REPLACED: &str = "e2ee.replaced";
/// `error_code` 10002 on a send: the chat needs a trusted device.
pub(super) const TRUSTED_DEVICE: &str = "e2ee.trusted_device";
/// The key store exists but cannot be opened (keyring locked or unavailable, damaged file).
#[cfg(not(target_os = "android"))]
pub(super) const STORE_LOCKED: &str = "e2ee.store_locked";
/// A phone has no keyring to name.
#[cfg(target_os = "android")]
pub(super) const STORE_LOCKED: &str = "e2ee.store_locked_phone";

/// The E2EE state of the signed-in account.
pub(super) struct E2ee {
    /// Messages waiting for a key ([`pending`]).
    pending: pending::Pending,
    path: Option<PathBuf>,
    /// Unset while another process has kept the store since the start ([`Self::busy`]).
    vault: OnceLock<Vault>,
    /// The key of the file, to look into it while busy; nothing is written with it.
    peek: Option<WrapKey>,
    /// Used only through [`Self::store`] and [`Self::save`].
    store: Mutex<shared::Kept>,
    realtime: Mutex<Option<RealtimeHandle>>,
    register: bool,
    /// Where setting this computer up stands ([`setup`]).
    step: Mutex<SetupStep>,
    /// A setup request is under way.
    setting_up: AtomicBool,
    /// Why this computer cannot take part (one of the texts above), when it cannot.
    blocked: Mutex<Option<&'static str>>,
    /// Envelopes decrypted since the last checkpoint ([`Self::once`]).
    decrypted: Mutex<Vec<String>>,
    /// The session items being handled: a checkpoint waits for those that began before it.
    jobs: Mutex<Vec<Arc<AtomicBool>>>,
    /// The store holds something the file does not ([`Self::flush`]). Changed only with the
    /// store locked.
    unwritten: AtomicBool,
    /// A change could not be written, so another process's write would drop it.
    unsaved: AtomicBool,
    /// Such a change was dropped: nothing received is acknowledged any more.
    lost: AtomicBool,
    /// One session setup or send at a time.
    work: tokio::sync::Mutex<()>,
    /// Global user ids already mapped to this account's ids (`/api/gid/decrypt`).
    global_ids: Mutex<std::collections::HashMap<String, String>>,
    /// Contacts already asked about turning encryption off ([`off`]).
    offered: Mutex<std::collections::HashSet<String>>,
    /// Server id to `cliMsgId` of what this computer sent encrypted: those are not echoed
    /// back, and a recall or delete has to name them.
    sent: Mutex<std::collections::HashMap<String, i64>>,
    /// Whether the server's list of encrypted chats arrived since the start.
    listed: std::sync::atomic::AtomicBool,
    /// The server's list of encrypted groups has arrived.
    groups_listed: std::sync::atomic::AtomicBool,
}

/// How long a session item may take: far above its few requests and their timeouts.
const JOB_LIMIT: Duration = Duration::from_secs(120);

/// Opens the store at `path`, whose lock the caller holds (memory only without one).
fn load(path: Option<&Path>, uid: &str, keyring: Option<&dyn SecretBackend>) -> (E2eeStore, Vault) {
    if let Some(path) = path {
        shared::remove_partial(path);
    }
    if let (Some(path), Some(keyring)) = (path, keyring) {
        set_aside_orphan(path, keyring, &vault_account(uid));
    }
    let sealed = path.is_some_and(E2eeStore::is_sealed);
    let vault = match keyring.map(|k| wrap_key(k, &vault_account(uid), sealed)) {
        Some(Ok(Some(k))) => Vault::Sealed(k),
        Some(Err(e)) => {
            log::warn!("e2ee: cannot open the key store: {e}");
            Vault::Locked
        }
        None if sealed => Vault::Locked,
        Some(Ok(None)) | None => Vault::Plain,
    };
    let key = match &vault {
        Vault::Sealed(k) => Some(&k.0),
        _ => None,
    };
    let (store, vault) = match (&vault, path) {
        (Vault::Locked, _) | (_, None) => (E2eeStore::default(), vault),
        (_, Some(p)) => match E2eeStore::load_with(p, key) {
            Ok(s) => (s, vault),
            Err(e) => {
                log::warn!("e2ee: cannot read the key store (left as it is): {e}");
                (E2eeStore::default(), Vault::Locked)
            }
        },
    };
    if let (false, Vault::Sealed(k), Some(p)) = (sealed, &vault, path) {
        seal_in_place(&store, p, &k.0);
    }
    (store, vault)
}

/// Removes the plaintexts kept in the store of `uid` (sign-out keeps the store itself).
/// `false` when the file could not be written.
pub(super) fn purge_journal(root: &Path, uid: &str, keyring: Option<&dyn SecretBackend>) -> bool {
    let path = store_path(root, uid);
    if !path.parent().is_some_and(Path::is_dir) {
        return true;
    }
    if !path.exists() {
        // What a killed process left while writing the store holds them too.
        let mut gate = shared::Gate::default();
        if gate.lock(&path, shared::WAIT_OPEN) {
            shared::remove_partial(&path);
            gate.unlock();
            return true;
        }
        return false;
    }
    let e2ee = E2ee::open(Some(root), uid, keyring);
    if e2ee.busy() {
        // Tried again at the next start.
        return false;
    }
    if e2ee.blocked() == Some(STORE_LOCKED) {
        // Sealed, and nobody can open it now.
        return true;
    }
    let mut store = e2ee.store();
    // A copy that may be behind the file cannot say there is nothing to remove.
    store.is_current() && (!store.clear_plaintexts() || e2ee.save(&store))
}

/// Marks a job that panicked as handled: run again after a restart it would panic again, and
/// nothing after it would ever be acknowledged. One cancelled because the app is closing stays
/// not done.
struct Done(Arc<AtomicBool>);

impl Drop for Done {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

impl E2ee {
    /// Opens the store of `uid` below `root` (memory only without a data directory), sealed
    /// with a key from `keyring` when there is one.
    pub(super) fn open(
        root: Option<&Path>,
        uid: &str,
        keyring: Option<&dyn SecretBackend>,
    ) -> Self {
        let path = root.map(|r| store_path(r, uid));
        // Opening can make a key, seal the file or set it aside: one process at a time.
        let mut gate = shared::Gate::default();
        let mine = path
            .as_deref()
            .is_none_or(|p| gate.lock(p, shared::WAIT_OPEN));
        let (store, vault) = match (mine, path.as_deref()) {
            (true, path) => {
                let (store, vault) = load(path, uid, keyring);
                (store, Some(vault))
            }
            (false, _) => (E2eeStore::default(), None),
        };
        // Only an entry that is there: a key is never made for a file another process has.
        let peek = keyring
            .filter(|_| !mine)
            .and_then(|k| wrap_key(k, &vault_account(uid), true).ok().flatten());
        let seen = gate.stamp().unwrap_or_default();
        gate.unlock();
        let locked = matches!(vault, Some(Vault::Locked) | None);
        let register = std::env::var(REGISTER_ENV).is_ok_and(|v| v == "register");
        let registered = store.local.as_ref().is_some_and(|l| l.registered);
        let step = if registered && store.setup.awaiting_phone {
            SetupStep::WaitingForPhone
        } else {
            SetupStep::Idle
        };
        let replaced = store.setup.replaced.then_some(REPLACED);
        Self {
            pending: pending::Pending::default(),
            path,
            vault: vault.map(OnceLock::from).unwrap_or_default(),
            peek,
            store: Mutex::new(shared::Kept {
                store,
                gate,
                seen: std::cell::Cell::new(seen),
            }),
            realtime: Mutex::new(None),
            register,
            step: Mutex::new(step),
            setting_up: AtomicBool::new(false),
            blocked: Mutex::new(locked.then_some(STORE_LOCKED).or(replaced)),
            decrypted: Mutex::default(),
            jobs: Mutex::default(),
            unwritten: AtomicBool::new(false),
            unsaved: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            work: tokio::sync::Mutex::new(()),
            global_ids: Mutex::new(std::collections::HashMap::new()),
            offered: Mutex::default(),
            sent: Mutex::default(),
            listed: std::sync::atomic::AtomicBool::new(false),
            groups_listed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// What may be done with the file; nothing while another process keeps it.
    fn vault(&self) -> &Vault {
        static BUSY: Vault = Vault::Locked;
        self.vault.get().unwrap_or(&BUSY)
    }

    /// Another process has kept the store since the start ([`reopen`]).
    pub(super) fn busy(&self) -> bool {
        self.path.is_some() && self.vault.get().is_none()
    }

    /// The `cliMsgId` of an encrypted message this computer sent since it started.
    pub(super) fn sent_client_id(&self, msg_id: &str) -> Option<i64> {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(msg_id)
            .copied()
    }

    fn note_sent(&self, msg_id: &MsgId, client_id: i64) {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(msg_id.as_str().to_owned(), client_id);
    }

    /// `decrypt`, once per envelope: an envelope that comes again before its message was saved
    /// (the queue is pulled again after a restart) gives the plaintext kept the first time, not
    /// a "duplicate message" error. Save the store afterwards: the plaintext and the ratchet
    /// state then reach the disk in one write.
    fn once(
        &self,
        store: &mut shared::StoreGuard<'_>,
        envelope: &str,
        decrypt: impl FnOnce(&mut E2eeStore) -> zalo_e2ee::Result<Vec<u8>>,
    ) -> zalo_e2ee::Result<Vec<u8>> {
        let plain = if let Some(plain) = store.kept_plaintext(envelope) {
            plain
        } else {
            let plain = decrypt(store).inspect_err(|_| {
                // Another process holds the store, and this copy may lack the key: the
                // message is to come again.
                if !store.is_current() {
                    self.lost.store(true, Ordering::SeqCst);
                }
            })?;
            store.keep_plaintext(envelope, &plain);
            plain
        };
        self.decrypted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(envelope_id(envelope));
        Ok(plain)
    }

    /// The envelopes decrypted and the jobs still running, for a checkpoint.
    pub(super) fn checkpoint(&self) -> (Vec<String>, Vec<Arc<AtomicBool>>) {
        let decrypted = std::mem::take(
            &mut *self
                .decrypted
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.retain(|done| !done.load(Ordering::SeqCst));
        (decrypted, jobs.clone())
    }

    /// The messages those envelopes were in are saved. The file is written by the next
    /// [`Self::flush`], one write for a whole backlog of marks.
    pub(super) fn forget_decrypted(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let mut store = self.store();
        if store.forget_plaintexts(ids) {
            self.unwritten.store(true, Ordering::SeqCst);
        }
    }

    /// Forgets every kept plaintext (sign-out: nothing is pulled again). Written with the next
    /// save.
    pub(super) fn drop_plaintexts(&self) {
        self.store().clear_plaintexts();
    }

    /// Writes the store when the file is behind it. `false`: it still cannot be written, so
    /// nothing received may be acknowledged yet (the ratchet state would be lost with the
    /// process), or a change was dropped ([`Self::lost`]).
    pub(super) fn flush(&self) -> bool {
        if self.unwritten.load(Ordering::SeqCst) {
            let store = self.store();
            // Reading it again may have settled that.
            if self.unwritten.load(Ordering::SeqCst) {
                self.save(&store);
            }
        }
        !self.unwritten.load(Ordering::SeqCst) && !self.lost()
    }

    /// Something this process read into the store was dropped for another process's file:
    /// what it covers stays on the server until the next start.
    pub(super) fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Runs `job`, the handling of a session item. Checkpoints made while it runs wait for it,
    /// and one the app closes under is never acknowledged. One still running after
    /// [`JOB_LIMIT`] is given up: it would hold back every later acknowledgement.
    fn spawn_job(&self, job: impl Future<Output = ()> + Send + 'static) {
        let done = Arc::new(AtomicBool::new(false));
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(done.clone());
        let done = Done(done);
        tokio::spawn(async move {
            if tokio::time::timeout(JOB_LIMIT, job).await.is_err() {
                log::warn!("e2ee: a session item took too long and was given up");
            }
            done.0.store(true, Ordering::SeqCst);
        });
    }

    fn realtime(&self) -> Option<RealtimeHandle> {
        self.realtime
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|h| !h.is_closed())
    }

    fn blocked(&self) -> Option<&'static str> {
        *self.blocked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_blocked(&self, why: Option<&'static str>) {
        *self.blocked.lock().unwrap_or_else(PoisonError::into_inner) = why;
    }

    /// What this computer can do in E2EE chats now.
    fn status(&self) -> E2eeStatus {
        let registered = self.store().local.as_ref().is_some_and(|l| l.registered);
        match (registered, self.blocked()) {
            (_, Some(why)) => E2eeStatus::NotReady(why.to_owned()),
            (true, None) => E2eeStatus::Ready,
            (false, None) => E2eeStatus::NotReady(NOT_SET_UP.to_owned()),
        }
    }

    fn is_peer(&self, uid: &str) -> bool {
        self.store().is_peer(uid)
    }
}

/// Seals the plain stores of every account, not only of the one that signs in. Only where a
/// kept key is kept for good (a phone). Blocks.
pub(super) fn seal_stores(root: &Path, keyring: &dyn SecretBackend) {
    if !keyring.loss_is_final() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root.join("e2ee")) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(uid) = path.file_stem().and_then(|uid| uid.to_str()) else {
            continue;
        };
        // What an interrupted plain save left is a copy of the keys.
        let mut gate = shared::Gate::default();
        if gate.lock(&path, shared::WAIT) {
            shared::remove_partial(&path);
            gate.unlock();
        }
        if !E2eeStore::is_sealed(&path) {
            drop(E2ee::open(Some(root), uid, Some(keyring)));
        }
    }
}

/// A sealed store whose key is gone for good is renamed, so that a new one can start.
fn set_aside_orphan(path: &Path, keyring: &dyn SecretBackend, account: &str) {
    if keyring.loss_is_final()
        && E2eeStore::is_sealed(path)
        && matches!(keyring.get(account), Ok(None))
    {
        log::warn!("e2ee: the key store's key is gone; the old store is kept aside");
        if let Err(e) = zalo_client::seal::set_aside(path) {
            log::warn!("e2ee: cannot move the old key store: {e}");
        }
    }
}

/// Seals a plain store from before there was a key for it. The plain file is replaced only by a
/// copy that was read back and holds the same.
fn seal_in_place(store: &E2eeStore, path: &Path, key: &[u8; 32]) {
    if !path.exists() {
        return;
    }
    let copy = path.with_extension("sealing");
    let sealed = store
        .save_sealed(&mut OsRng, &copy, key)
        .and_then(|()| E2eeStore::load_with(&copy, Some(key)))
        .map_err(|e| e.to_string())
        .and_then(|back| {
            let same = serde_json::to_value(&back).ok() == serde_json::to_value(store).ok();
            same.then_some(())
                .ok_or_else(|| "the sealed copy differs".to_owned())
        })
        .and_then(|()| std::fs::rename(&copy, path).map_err(|e| e.to_string()));
    if let Err(e) = sealed {
        let _ = std::fs::remove_file(&copy);
        log::warn!("e2ee: the key store stays unsealed: {e}");
    }
}

/// `<root>/e2ee/<uid>.json` (the uid reduced to digits).
pub(super) fn store_path(root: &Path, uid: &str) -> PathBuf {
    let safe: String = uid.chars().filter(char::is_ascii_alphanumeric).collect();
    root.join(STORE_DIR).join(format!("{safe}.json"))
}

fn conv(peer: &str) -> ConvId {
    map::conv_id(ThreadKind::User, peer)
}

fn emit_statuses<T: Transport + 'static>(live: &Live<T>) {
    let status = live.e2ee.status();
    let (peers, groups): (Vec<String>, Vec<String>) = {
        let store = live.e2ee.store();
        (
            store.peers.keys().cloned().collect(),
            store.groups().keys().cloned().collect(),
        )
    };
    for peer in peers {
        live.emit(ClientEvent::E2eeStatus {
            conv: conv(&peer),
            status: Some(status.clone()),
        });
    }
    for g in groups {
        live.emit(ClientEvent::E2eeStatus {
            conv: map::conv_id(ThreadKind::Group, &g),
            status: Some(status.clone()),
        });
    }
    trust::announce_all(live);
    setup::announce(live);
}

/// Marks `peer` as an E2EE peer (when it was not) and tells the model.
fn learn_peer<T: Transport + 'static>(live: &Live<T>, peer: &str, device: Option<u32>) {
    if peer.is_empty() || peer == live.uid || peer == "0" {
        return;
    }
    trust::turned_on(live, &conv(peer));
    let new = {
        let mut store = live.e2ee.store();
        let new = !store.is_peer(peer);
        let entry = store.peers.entry(peer.to_owned()).or_default();
        if let Some(d) = device {
            entry.devices.entry(d).or_insert(0);
        }
        if new {
            live.e2ee.save(&store);
        }
        new
    };
    if new {
        live.emit(ClientEvent::E2eeStatus {
            conv: conv(peer),
            status: Some(live.e2ee.status()),
        });
    }
}

// ---- connection --------------------------------------------------------------------------

/// A realtime connection is up: keep its handle and refresh the E2EE state.
pub(super) fn connected<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    handle: Option<RealtimeHandle>,
) {
    *live
        .e2ee
        .realtime
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = handle;
    emit_statuses(live);
    trust::deliver(live, None, &[]);
    tokio::spawn(refresh(live.clone()));
}

/// A store that was busy at the start is open: says what is known now, and asks the server
/// what a start would have.
fn opened_late<T: Transport + 'static>(live: &Arc<Live<T>>) {
    emit_statuses(live);
    trust::announce_notices(live);
    trust::deliver(live, None, &[]);
    tokio::spawn(refresh(live.clone()));
}

async fn refresh<T: Transport + 'static>(live: Arc<Live<T>>) {
    let Some(rt) = live.e2ee.realtime() else {
        return;
    };
    // Keys that a setup made after this were just given to the server: nothing to ask about
    // them, and nothing to put between its requests.
    let had_keys = registered(&live);
    match fetch_list(&rt).await {
        Ok(list) => apply_list(&live, list),
        Err(e) => log::info!("e2ee: the list of encrypted chats is unavailable: {e}"),
    }
    if !setup::resume(&live, &rt).await && had_keys {
        check_registration(&live, &rt).await;
        setup::ask_owed(&live, &rt).await;
    }
    if live.e2ee.register && !live.e2ee.busy() && !registered(&live) {
        setup::run(&live, SetupCommand::Register).await;
    }
    // The E2EE groups matter to a registered computer (group E2EE is off by default), and to
    // one that cannot open its store and so knows none.
    if registered(&live) || matches!(live.e2ee.vault(), Vault::Locked) {
        fetch_groups(&live).await;
    }
    emit_statuses(&live);
}

/// `getlg/e2ee` (read-only): the account's E2EE groups.
async fn fetch_groups<T: Transport + 'static>(live: &Live<T>) {
    match live.api.call_api(&GetE2eeGroups, &live.codec).await {
        Ok(data) => {
            let groups = e2ee_group_ids(&data);
            {
                let mut store = live.e2ee.store();
                let mut changed = false;
                for g in &groups {
                    changed |= store.learn_group(g);
                }
                if changed {
                    live.e2ee.save(&store);
                }
            }
            for g in groups {
                trust::turned_on(live, &map::conv_id(ThreadKind::Group, &g));
            }
            live.e2ee
                .groups_listed
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Err(e) => log::debug!("e2ee: the list of encrypted groups is unavailable: {e}"),
    }
}

/// The 563 list is merged into the known peers, as PC does (`mergeMetaListFromServer`): every
/// contact listed, waiting ones included, is on E2EE with the devices listed. A contact it no
/// longer has stays: PC does not turn encryption off for that, so only a 580 does.
fn apply_list<T: Transport + 'static>(live: &Live<T>, list: protocol::E2eeList) {
    let listed: Vec<String> = {
        let mut store = live.e2ee.store();
        let mut listed = std::collections::BTreeSet::new();
        for (uid, devices) in list.threads {
            listed.insert(uid.clone());
            store.peers.entry(uid).or_default().devices = devices.into_iter().collect();
        }
        for uid in list.uids.into_iter().chain(list.wait_uids) {
            listed.insert(uid.clone());
            store.peers.entry(uid).or_default();
        }
        listed.remove(&live.uid);
        store.peers.remove(&live.uid);
        live.e2ee.save(&store);
        let omitted = store.peers.keys().filter(|p| !listed.contains(*p)).count();
        if omitted > 0 {
            log::info!("e2ee: the list omits {omitted} encrypted chat(s); they stay encrypted");
        }
        listed.into_iter().collect()
    };
    for peer in listed {
        trust::turned_on(live, &conv(&peer));
    }
    live.e2ee
        .listed
        .store(true, std::sync::atomic::Ordering::Relaxed);
}

/// ws 563, every page.
async fn fetch_list(rt: &RealtimeHandle) -> Result<protocol::E2eeList, String> {
    let mut all = protocol::E2eeList::default();
    let mut last: Option<String> = None;
    for _ in 0..50 {
        let answer = rt
            .request(
                cmd::GET_LIST_USER_E2EE,
                0,
                protocol::list_user_e2ee_body(last.as_deref()),
            )
            .await
            .map_err(|e| e.to_string())?;
        let page = protocol::parse_list_user_e2ee(&answer).map_err(|e| format!("error {e}"))?;
        all.threads.extend(page.threads);
        all.uids.extend(page.uids);
        all.wait_uids.extend(page.wait_uids);
        match page.last_id.filter(|_| page.has_more) {
            Some(id) => last = Some(id),
            None => break,
        }
    }
    Ok(all)
}

/// ws 564: does the server still have our registration id?
async fn check_registration<T: Transport + 'static>(live: &Live<T>, rt: &RealtimeHandle) {
    let Some(ours) = live
        .e2ee
        .store()
        .local
        .as_ref()
        .filter(|l| l.registered)
        .map(|l| l.registration_id)
    else {
        return;
    };
    let answer = match rt
        .request(cmd::GET_KEY_ID, 0, protocol::get_key_id_body(device::PC))
        .await
    {
        Ok(a) => a,
        Err(e) => return log::info!("e2ee: cannot check this computer's keys: {e}"),
    };
    // Set up again while the question was on its way.
    let now = live.e2ee.store().local.as_ref().map(|l| l.registration_id);
    if now != Some(ours) {
        return;
    }
    match protocol::parse_key_id(&answer) {
        Ok(Some((server, _))) if server == ours => live.e2ee.set_blocked(None),
        Ok(other) => {
            log::warn!("e2ee: the server has other keys for this computer ({other:?})");
            let mut store = live.e2ee.store();
            if let Some(l) = store.local.as_mut() {
                l.registered = false;
            }
            store.setup.replaced = true;
            store.setup.awaiting_phone = false;
            live.e2ee.save(&store);
            drop(store);
            live.e2ee.set_step(SetupStep::Idle);
            live.e2ee.set_blocked(Some(REPLACED));
        }
        Err(e) => log::info!("e2ee: key check answered {e}"),
    }
}

/// ws 541 for every device of `uid`, sessions for those without one, and ws 543 with an init
/// message for each new session. Returns the devices of `uid` with a session. `uid` becomes
/// an E2EE peer (its devices are recorded); see [`ensure_member_sessions`] for group members.
async fn ensure_sessions<T: Transport + 'static>(
    live: &Live<T>,
    rt: &RealtimeHandle,
    uid: &str,
) -> Result<Vec<u32>, &'static str> {
    ensure_sessions_for(live, rt, uid, true).await
}

/// [`ensure_sessions`] for a group member: the 1-1 chat with them is not marked E2EE.
async fn ensure_member_sessions<T: Transport + 'static>(
    live: &Live<T>,
    rt: &RealtimeHandle,
    uid: &str,
) -> Result<Vec<u32>, &'static str> {
    ensure_sessions_for(live, rt, uid, false).await
}

async fn ensure_sessions_for<T: Transport + 'static>(
    live: &Live<T>,
    rt: &RealtimeHandle,
    uid: &str,
    record: bool,
) -> Result<Vec<u32>, &'static str> {
    Ok(reach(live, rt, uid, record, false).await?.devices)
}

/// What [`reach`] got to.
struct Reached {
    /// The devices of the user with a session.
    devices: Vec<u32>,
    /// Every init message there was to send was accepted.
    told: bool,
}

/// [`ensure_sessions_for`]; with `again`, a new session and init message for every device,
/// also where there is one.
async fn reach<T: Transport + 'static>(
    live: &Live<T>,
    rt: &RealtimeHandle,
    uid: &str,
    record: bool,
    again: bool,
) -> Result<Reached, &'static str> {
    let answer = rt
        .request(
            cmd::GET_BUNDLE,
            0,
            protocol::get_bundle_body(uid, None, true),
        )
        .await
        .map_err(|e| {
            log::info!("e2ee: bundle request failed: {e}");
            WAITING_FOR_PHONE
        })?;
    let bundles: Vec<PreKeyBundle> = match protocol::parse_get_bundle(&answer, uid) {
        Ok(b) => b,
        Err(BundleError::MySubdevicesKeyNotExist | BundleError::MySubdevicesNotSupported) => {
            return Err(WAITING_FOR_PHONE);
        }
        Err(e) => {
            log::info!("e2ee: bundle answer for a peer: {e:?}");
            return Err(WAITING_FOR_PHONE);
        }
    };
    let mine = uid == live.uid;
    let mut inits = Vec::new();
    let mut devices = Vec::new();
    {
        let mut store = live.e2ee.store();
        store.trust.observe_list(
            uid,
            bundles
                .iter()
                .filter(|b| !(mine && b.device_id == device::PC) && b.verify())
                .map(|b| (b.device_id, b.identity_key.to_bytes())),
        );
        for b in &bundles {
            if mine && b.device_id == device::PC {
                continue;
            }
            let addr = Address::new(uid, b.device_id);
            // No session, or one with keys the device has since replaced (a re-login).
            let current = store.remote_registration_id(&addr) == Some(b.registration_id);
            if again || !current {
                if let Err(e) = store.build_session(&mut OsRng, &addr, b, map::now().millis()) {
                    log::warn!("e2ee: cannot start a session with a device: {e}");
                    continue;
                }
                match store.encrypt(&addr, protocol::init_plaintext(&[]).as_bytes()) {
                    Ok(init) => inits.push((b.device_id, init.envelope)),
                    Err(e) => log::warn!("e2ee: cannot encrypt the init message: {e}"),
                }
            }
            devices.push((b.device_id, b.registration_id));
        }
        if mine {
            store.my_devices = devices.iter().map(|(d, _)| *d).collect();
        } else if record || store.is_peer(uid) {
            store.peers.entry(uid.to_owned()).or_default().devices =
                devices.iter().copied().collect();
        }
        if !live.e2ee.save(&store) && !inits.is_empty() {
            // Not kept, so not sent: the first message carries the session's start too.
            return Ok(Reached {
                devices: devices.into_iter().map(|(d, _)| d).collect(),
                told: false,
            });
        }
    }
    let devices = devices.into_iter().map(|(d, _)| d).collect();
    let mut told = true;
    if !inits.is_empty() {
        let body = protocol::init_session_body(uid, false, &inits);
        match rt.request(cmd::INIT_SESSION, 0, body).await {
            Ok(a) if a.get("err").and_then(Value::as_i64).unwrap_or(0) == 0 => {}
            Ok(a) => {
                told = false;
                log::warn!("e2ee: init session answered {}", a["err"]);
            }
            Err(e) => {
                told = false;
                log::warn!("e2ee: init session failed: {e}");
            }
        }
    }
    Ok(Reached { devices, told })
}

// ---- incoming --------------------------------------------------------------------------------

/// Decrypts an incoming E2EE message in place (every encrypted field of its type,
/// `zalo_e2ee::content`). Returns `None` when the message should not reach the model (our
/// own send, echoed back to the device that sent it), else whether what it shows came
/// without encryption into an encrypted chat.
pub(super) fn incoming<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    m: &mut ChatMessage,
) -> Option<bool> {
    let chat = map::conv_id(m.thread, &m.thread_id);
    if !protocol::is_e2ee_message(&m.raw) {
        let pushed = m
            .raw
            .get("cmd")
            .and_then(Value::as_i64)
            .is_some_and(|c| LIVE_PUSHES.contains(&c));
        let marked = trust::unencrypted(live, &chat, pushed);
        if marked || (!pushed && trust::known_encrypted(live, &chat)) {
            // Content-free: helps to check the rule against real traffic.
            log::info!(
                "e2ee: no encryption marker in an encrypted chat (cmd {}, type {}, marked {marked})",
                m.raw.get("cmd").and_then(Value::as_i64).unwrap_or(-1),
                m.msg_type,
            );
        }
        return Some(marked);
    }
    if m.thread == ThreadKind::Group {
        return group::incoming(live, m);
    }
    learn_peer(live, &m.thread_id, None);
    decrypt_direct(live, m)
}

/// The decryption of a 1-1 message, without what its arrival says about the chat: also run
/// again when a key arrives later ([`pending`]), when the chat may have been turned off since.
fn decrypt_direct<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    m: &mut ChatMessage,
) -> Option<bool> {
    let chat = map::conv_id(m.thread, &m.thread_id);
    let sender_device = protocol::sender_device(&m.raw);
    if m.is_self && sender_device == Some(device::PC) {
        // Encrypted for the other devices: Zalo PC skips it too ("sender chain").
        return None;
    }
    let sender = if m.is_self {
        live.uid.clone()
    } else {
        m.uid_from.clone()
    };
    let result = sender_device
        .ok_or(zalo_e2ee::Error::Malformed("platformType"))
        .and_then(|d| {
            let mut store = live.e2ee.store();
            if store.local.is_none() {
                // Another process has the keys: the message is to come again.
                if !store.is_current() {
                    live.e2ee.lost.store(true, Ordering::SeqCst);
                }
                return Err(zalo_e2ee::Error::NoIdentity);
            }
            let addr = Address::new(sender.as_str(), d);
            let now = map::now().millis();
            let mut raw = m.raw.clone();
            let out = content::decrypt_message(&mut raw, |c| {
                live.e2ee
                    .once(&mut store, c, |s| s.decrypt(&mut OsRng, &addr, c, now))
            })?;
            live.e2ee.save(&store);
            m.raw = raw;
            Ok(out)
        });
    trust::deliver(live, Some(&chat), std::slice::from_ref(&sender));
    Some(finish_decrypt(live, m, result, UNREADABLE_TEXT))
}

/// After decrypting a message: the typed content follows `raw`, global ids are mapped (from
/// the cache; unknown ones are looked up for next time). A failure leaves `unreadable`.
/// Returns whether the message claimed to be encrypted and what it shows was not.
fn finish_decrypt<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    m: &mut ChatMessage,
    result: zalo_e2ee::Result<content::DecryptedMessage>,
    unreadable: &str,
) -> bool {
    match result {
        Ok(out) => {
            m.content = m.raw["content"].clone();
            if !out.global_ids.is_empty() {
                let known = live
                    .e2ee
                    .global_ids
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                content::apply_user_ids(&mut m.raw, &known);
                let missing: Vec<String> = out
                    .global_ids
                    .into_iter()
                    .filter(|g| !known.contains_key(g))
                    .collect();
                if !missing.is_empty() {
                    tokio::spawn(lookup_global_ids(live.clone(), missing));
                }
            }
            if !content::is_checked_kind(&m.msg_type) {
                log::info!(
                    "e2ee: an encrypted message of type {} is not checked for a mark",
                    m.msg_type
                );
            } else if out.clear {
                log::info!(
                    "e2ee: nothing encrypted in an encrypted {} message",
                    m.msg_type
                );
            }
            out.clear
        }
        Err(e) => {
            log::info!("e2ee: cannot decrypt a message ({}): {e}", m.msg_type);
            live.e2ee.pending.keep(m);
            set_unreadable(m, unreadable);
            false
        }
    }
}

/// `/api/gid/decrypt` for global ids not seen yet; the answer fills the cache.
async fn lookup_global_ids<T: Transport + 'static>(live: Arc<Live<T>>, ids: Vec<String>) {
    let call = zalo_client::api::DecryptGlobalIds { global_uids: ids };
    match live.api.call_api(&call, &live.codec).await {
        Ok(map) => live
            .e2ee
            .global_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(
                map.data
                    .into_iter()
                    .map(|(g, u)| (g, u.as_str().to_owned())),
            ),
        Err(e) => log::debug!("e2ee: global id lookup failed: {e}"),
    }
}

/// Whether `m` is what [`set_unreadable`] leaves.
fn is_placeholder(m: &ChatMessage) -> bool {
    m.content
        .as_str()
        .is_some_and(|t| [UNREADABLE_TEXT, GROUP_UNREADABLE_TEXT].contains(&t))
}

/// Replaces an unreadable message by a text notice (the i18n key `unreadable`, or the
/// model's text), in the typed fields and in `raw` (which the mapping reads).
fn set_unreadable(m: &mut ChatMessage, unreadable: &str) {
    m.content = Value::String(unreadable.to_owned());
    "webchat".clone_into(&mut m.msg_type);
    if let Some(o) = m.raw.as_object_mut() {
        o.insert("content".to_owned(), m.content.clone());
        o.insert("msgType".to_owned(), Value::String("webchat".into()));
        o.remove("quote");
        o.remove("mentions");
        o.remove("textProperties");
    }
}

fn registered<T: Transport + 'static>(live: &Live<T>) -> bool {
    live.e2ee
        .store()
        .local
        .as_ref()
        .is_some_and(|l| l.registered)
}

/// The 1-1 chat with `peer` as a destination.
fn user(peer: &str) -> zalo_client::api::upload::Dest {
    zalo_client::api::upload::Dest {
        group: false,
        id: peer.to_owned(),
    }
}

/// Where to fetch a media URL and the key to decrypt it with: an E2EE URL
/// (`?e2esession=<key>`) is fetched without its key (`parseE2eeProtocol`).
pub(super) fn media_target(url: &str) -> Result<(String, Option<MediaKey>), String> {
    match MediaKey::from_url(url) {
        None => Ok((url.to_owned(), None)),
        Some(Ok((key, bare))) => Ok((bare, Some(key))),
        Some(Err(e)) => Err(format!("bad E2EE media key: {e}")),
    }
}

/// The plaintext of a fetched media body.
pub(super) fn media_plain(key: Option<&MediaKey>, body: Vec<u8>) -> Result<Vec<u8>, String> {
    match key {
        None => Ok(body),
        Some(k) => media::decrypt(k, &body).map_err(|e| format!("cannot decrypt the file: {e}")),
    }
}

#[cfg(test)]
mod journal_tests {
    use super::*;

    /// A session item whose task never ends is given up, so later messages are acknowledged.
    #[tokio::test(start_paused = true)]
    async fn a_job_that_never_ends_is_given_up() {
        let e2ee = E2ee::open(None, "1", None);
        e2ee.spawn_job(std::future::pending());
        let (_, jobs) = e2ee.checkpoint();
        assert!(!jobs[0].load(Ordering::SeqCst));
        tokio::time::sleep(JOB_LIMIT + Duration::from_secs(1)).await;
        assert!(jobs[0].load(Ordering::SeqCst));
    }

    #[test]
    fn a_store_that_cannot_be_written_is_not_flushed() {
        let dir = zalo_client::testing::TempDir::new("zalor-e2ee-flush");
        let e2ee = E2ee::open(Some(dir.path()), "1", None);
        let path = store_path(dir.path(), "1");
        // A folder where the file goes.
        std::fs::create_dir_all(&path).unwrap();
        e2ee.save(&e2ee.store());
        assert!(!e2ee.flush());
        std::fs::remove_dir(&path).unwrap();
        assert!(e2ee.flush());
        assert!(path.is_file());
    }

    #[test]
    fn purging_removes_the_kept_plaintexts() {
        let dir = zalo_client::testing::TempDir::new("zalor-e2ee-purge");
        let path = store_path(dir.path(), "1");
        let mut store = E2eeStore::default();
        store.keep_plaintext("env", b"secret");
        store.save(&path).unwrap();
        std::fs::write(path.with_extension("tmp"), "left over").unwrap();
        assert!(purge_journal(dir.path(), "1", None));
        assert_eq!(E2eeStore::load(&path).unwrap().kept_plaintext("env"), None);
        assert!(!path.with_extension("tmp").exists());
    }
}
