//! End-to-end encrypted 1-1 chats (`docs/re/e2ee.md`), on top of `zalo-e2ee`.
//!
//! - On every realtime connection the list of E2EE peers is read (ws 563, read-only, as Zalo
//!   Web does on every start); those chats get a lock. If this computer has registered keys,
//!   ws 564 checks that the server still has them.
//! - Registering this computer as an E2EE device (ws 540 bundle, then 541/543 session setup with
//!   the account's other devices) changes the account's state, so it happens only when zalor
//!   is started with `ZALOR_E2EE=register`. Without it, E2EE chats say how to read them.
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
//! - Delivery receipts of E2EE 1-1 messages go to `/api/e2ee/pc/t/message/delivered`.
//!
//! The store is `<data dir>/e2ee/<uid>.json`, mode 0600, sealed with AES-256-GCM under a key
//! kept in the OS keyring (`e2ee:<uid>` of the `zalor` service); without a keyring it stays a
//! plain 0600 file (with a warning in the log).

pub(super) mod attach;
pub(super) mod group;
pub(super) mod off;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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
use zalo_e2ee::media::{self, MediaKey};
use zalo_e2ee::outgoing::{self, Entry};
use zalo_e2ee::protocol::{self, BundleError, DeleteKind, SessionControl, SessionItem, cmd};
use zalo_e2ee::{Address, E2eeStore, LocalIdentity, PreKeyBundle, device};
use zalo_realtime::{ChatMessage, E2eeSessionEvent, RealtimeHandle, ThreadKind};
use zalor_model::e2ee::UNREADABLE_TEXT;
use zalor_model::{ClientEvent, ConvId, E2eeStatus, LocalId, MsgId};

use super::{Live, map};

/// Directory of the stores, below the data directory.
const STORE_DIR: &str = "e2ee";
/// `ZALOR_E2EE=register` allows registering this computer's keys.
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
pub(super) const STORE_LOCKED: &str = "e2ee.store_locked";
/// The keyring account that holds the store's wrapping key.
pub(super) fn vault_account(uid: &str) -> String {
    format!("e2ee:{uid}")
}

/// The store's wrapping key (zeroed when dropped).
struct WrapKey([u8; 32]);

impl Drop for WrapKey {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

/// How the store is kept, decided when it is opened.
enum Vault {
    /// Sealed under a key from the keyring.
    Sealed(WrapKey),
    /// A plain 0600 file (no keyring, or the keyring refused the key).
    Plain,
    /// The file is sealed but its key is not available (keyring locked, entry gone), or it
    /// could not be read: nothing is written, so it is not overwritten.
    Locked,
}

/// The wrapping key from the keyring: an existing one, or a new one stored there. `Ok(None)`
/// when the keyring cannot hold one (then the store stays plain).
fn wrap_key(
    backend: &dyn SecretBackend,
    account: &str,
    sealed: bool,
) -> Result<Option<WrapKey>, String> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    match backend.get(account) {
        Ok(Some(s)) => b64
            .decode(s.trim())
            .ok()
            .and_then(|k| <[u8; 32]>::try_from(k.as_slice()).ok())
            .map(|k| Some(WrapKey(k)))
            .ok_or_else(|| "the keyring entry is not a key".to_owned()),
        Ok(None) if sealed => {
            Err("the store is sealed and its key is gone from the keyring".into())
        }
        Ok(None) => {
            let mut k = WrapKey([0; 32]);
            OsRng.fill_bytes(&mut k.0);
            match backend.set(account, &b64.encode(k.0)) {
                Ok(()) => Ok(Some(k)),
                Err(e) => {
                    log::warn!(
                        "e2ee: the keyring cannot keep the key store's key ({e}); the store stays \
                         a plain file readable only by you"
                    );
                    Ok(None)
                }
            }
        }
        Err(e) if sealed => Err(format!("the keyring is not available: {e}")),
        Err(e) => {
            log::warn!(
                "e2ee: no keyring ({e}); the key store stays a plain file readable only by you"
            );
            Ok(None)
        }
    }
}

/// The E2EE state of the signed-in account.
pub(super) struct E2ee {
    path: Option<PathBuf>,
    vault: Vault,
    store: Mutex<E2eeStore>,
    realtime: Mutex<Option<RealtimeHandle>>,
    register: bool,
    /// Why this computer cannot take part (one of the texts above), when it cannot.
    blocked: Mutex<Option<&'static str>>,
    /// One session setup or send at a time.
    work: tokio::sync::Mutex<()>,
    /// Global user ids already mapped to this account's ids (`/api/gid/decrypt`).
    global_ids: Mutex<std::collections::HashMap<String, String>>,
    /// Contacts already asked about turning encryption off ([`off`]).
    offered: Mutex<std::collections::HashSet<String>>,
    /// Server id to `cliMsgId` of what this computer sent encrypted: those are not echoed
    /// back, and a recall or delete has to name them.
    sent: Mutex<std::collections::HashMap<String, i64>>,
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
        let sealed = path.as_deref().is_some_and(E2eeStore::is_sealed);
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
        let (store, vault) = match (&vault, path.as_deref()) {
            (Vault::Locked, _) | (_, None) => (E2eeStore::default(), vault),
            (_, Some(p)) => match E2eeStore::load_with(p, key) {
                Ok(s) => (s, vault),
                Err(e) => {
                    log::warn!("e2ee: cannot read the key store (left as it is): {e}");
                    (E2eeStore::default(), Vault::Locked)
                }
            },
        };
        let locked = matches!(vault, Vault::Locked);
        let register = std::env::var(REGISTER_ENV).is_ok_and(|v| v == "register");
        Self {
            path,
            vault,
            store: Mutex::new(store),
            realtime: Mutex::new(None),
            register: register && !locked,
            blocked: Mutex::new(locked.then_some(STORE_LOCKED)),
            work: tokio::sync::Mutex::new(()),
            global_ids: Mutex::new(std::collections::HashMap::new()),
            offered: Mutex::default(),
            sent: Mutex::default(),
        }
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

    fn store(&self) -> MutexGuard<'_, E2eeStore> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, store: &E2eeStore) {
        let Some(path) = &self.path else {
            return;
        };
        let result = match &self.vault {
            Vault::Sealed(k) => store.save_sealed(&mut OsRng, path, &k.0),
            Vault::Plain => store.save(path),
            Vault::Locked => return,
        };
        if let Err(e) = result {
            log::warn!("e2ee: cannot save the key store: {e}");
        }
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
}

/// Marks `peer` as an E2EE peer (when it was not) and tells the model.
fn learn_peer<T: Transport + 'static>(live: &Live<T>, peer: &str, device: Option<u32>) {
    if peer.is_empty() || peer == live.uid || peer == "0" {
        return;
    }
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
    tokio::spawn(refresh(live.clone()));
}

async fn refresh<T: Transport + 'static>(live: Arc<Live<T>>) {
    let Some(rt) = live.e2ee.realtime() else {
        return;
    };
    match fetch_list(&rt).await {
        Ok(list) => apply_list(&live, list),
        Err(e) => log::info!("e2ee: the list of encrypted chats is unavailable: {e}"),
    }
    check_registration(&live, &rt).await;
    if live.e2ee.register && !registered(&live) {
        let _work = live.e2ee.work.lock().await;
        register(&live, &rt).await;
    }
    // The E2EE groups matter only to a registered computer (group E2EE is off by default).
    if registered(&live) {
        fetch_groups(&live).await;
    }
    emit_statuses(&live);
}

/// `getlg/e2ee` (read-only): the account's E2EE groups.
async fn fetch_groups<T: Transport + 'static>(live: &Live<T>) {
    match live.api.call_api(&GetE2eeGroups, &live.codec).await {
        Ok(data) => {
            let mut store = live.e2ee.store();
            let mut changed = false;
            for g in e2ee_group_ids(&data) {
                changed |= store.learn_group(&g);
            }
            if changed {
                live.e2ee.save(&store);
            }
        }
        Err(e) => log::debug!("e2ee: the list of encrypted groups is unavailable: {e}"),
    }
}

/// The 563 list replaces the known peers (and their devices).
fn apply_list<T: Transport + 'static>(live: &Live<T>, list: protocol::E2eeList) {
    let mut store = live.e2ee.store();
    store.peers.clear();
    for (uid, devices) in list.threads {
        store.peers.entry(uid).or_default().devices = devices.into_iter().collect();
    }
    for uid in list.uids {
        store.peers.entry(uid).or_default();
    }
    store.peers.remove(&live.uid);
    live.e2ee.save(&store);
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
    match protocol::parse_key_id(&answer) {
        Ok(Some((server, _))) if server == ours => live.e2ee.set_blocked(None),
        Ok(other) => {
            log::warn!("e2ee: the server has other keys for this computer ({other:?})");
            let mut store = live.e2ee.store();
            if let Some(l) = store.local.as_mut() {
                l.registered = false;
            }
            live.e2ee.save(&store);
            live.e2ee.set_blocked(Some(REPLACED));
        }
        Err(e) => log::info!("e2ee: key check answered {e}"),
    }
}

/// ws 540 with a new identity (`delSS` 1: peers drop their old sessions with this slot), then
/// session setup with the account's other devices. Only with `ZALOR_E2EE=register`.
async fn register<T: Transport + 'static>(live: &Live<T>, rt: &RealtimeHandle) {
    log::info!("e2ee: registering this computer's encryption keys (ZALOR_E2EE=register)");
    let mut local = LocalIdentity::generate(&mut OsRng, device::PC, map::now().millis());
    let answer = rt
        .request(
            cmd::SUBMIT_BUNDLE,
            0,
            protocol::submit_bundle_body(&local, true),
        )
        .await;
    match answer.as_ref().map(protocol::parse_submit_bundle) {
        Ok(Ok(_)) => {}
        Ok(Err(code)) => return log::warn!("e2ee: the server refused the keys (error {code})"),
        Err(e) => return log::warn!("e2ee: registering keys failed: {e}"),
    }
    local.registered = true;
    {
        let mut store = live.e2ee.store();
        // New keys: every old session is void.
        *store = E2eeStore::with_identity(local);
        live.e2ee.save(&store);
    }
    live.e2ee.set_blocked(None);
    if let Err(why) = ensure_sessions(live, rt, &live.uid.clone()).await {
        log::warn!("e2ee: session setup with this account's other devices: {why}");
    }
    // The peers come back with the next list.
    if let Ok(list) = fetch_list(rt).await {
        apply_list(live, list);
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
        for b in &bundles {
            if mine && b.device_id == device::PC {
                continue;
            }
            let addr = Address::new(uid, b.device_id);
            // No session, or one with keys the device has since replaced (a re-login).
            let current = store.remote_registration_id(&addr) == Some(b.registration_id);
            if !current {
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
        live.e2ee.save(&store);
    }
    let devices = devices.into_iter().map(|(d, _)| d).collect();
    if !inits.is_empty() {
        let body = protocol::init_session_body(uid, false, &inits);
        match rt.request(cmd::INIT_SESSION, 0, body).await {
            Ok(a) if a.get("err").and_then(Value::as_i64).unwrap_or(0) == 0 => {}
            Ok(a) => log::warn!("e2ee: init session answered {}", a["err"]),
            Err(e) => log::warn!("e2ee: init session failed: {e}"),
        }
    }
    Ok(devices)
}

// ---- incoming --------------------------------------------------------------------------------

/// Decrypts an incoming E2EE message in place (every encrypted field of its type,
/// `zalo_e2ee::content`). Returns `false` when the message should not reach the model (our
/// own send, echoed back to the device that sent it).
pub(super) fn incoming<T: Transport + 'static>(live: &Arc<Live<T>>, m: &mut ChatMessage) -> bool {
    if !protocol::is_e2ee_message(&m.raw) {
        return true;
    }
    if m.thread == ThreadKind::Group {
        return group::incoming(live, m);
    }
    let sender_device = protocol::sender_device(&m.raw);
    learn_peer(live, &m.thread_id, None);
    if m.is_self && sender_device == Some(device::PC) {
        // Encrypted for the other devices: Zalo PC skips it too ("sender chain").
        return false;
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
                return Err(zalo_e2ee::Error::NoIdentity);
            }
            let addr = Address::new(sender.as_str(), d);
            let now = map::now().millis();
            let mut raw = m.raw.clone();
            let out =
                content::decrypt_message(&mut raw, |c| store.decrypt(&mut OsRng, &addr, c, now))?;
            live.e2ee.save(&store);
            m.raw = raw;
            Ok(out)
        });
    finish_decrypt(live, m, result, UNREADABLE_TEXT);
    true
}

/// After decrypting a message: the typed content follows `raw`, global ids are mapped (from
/// the cache; unknown ones are looked up for next time). A failure leaves `unreadable`.
fn finish_decrypt<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    m: &mut ChatMessage,
    result: zalo_e2ee::Result<content::DecryptedMessage>,
    unreadable: &str,
) {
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
        }
        Err(e) => {
            log::info!("e2ee: cannot decrypt a message ({}): {e}", m.msg_type);
            set_unreadable(m, unreadable);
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

/// An `eesession` item: a session init or ack (543/544), a prekey request (549), a key
/// deletion (548), E2EE turned off or on with a peer (580/581), a group sender key (561).
pub(super) fn session_event<T: Transport + 'static>(live: &Arc<Live<T>>, event: &E2eeSessionEvent) {
    let Some(mut item) = SessionItem::parse(&event.raw) else {
        return log::debug!("e2ee: a session item without the expected fields");
    };
    if let Some(c) = event.cmd {
        item.cmd = c;
    }
    let from_offline = matches!(event.frame_cmd, 516 | 517);
    let control = item.control();
    // The peer list follows 580/581 even when this computer is not registered (the lock).
    match control {
        SessionControl::Disable if !item.ignore => {
            if let Some(peer) = &item.thread_id {
                disable_peer(live, peer);
            }
        }
        SessionControl::Enable if !item.ignore => learn_peer(live, &item.data, None),
        SessionControl::Init | SessionControl::Ack if item.uid_from != live.uid => {
            learn_peer(live, &item.uid_from, Some(item.device));
        }
        _ => {}
    }
    if !registered(live) {
        // The items of this slot belong to whoever registered it (maybe the official Zalo
        // PC): neither processed nor acknowledged here.
        return log::debug!("e2ee: session item ignored: this computer is not registered");
    }
    let live = live.clone();
    match control {
        SessionControl::Init | SessionControl::Ack => {
            tokio::spawn(process_session_item(live, item));
        }
        SessionControl::RequestPrekeys(kind) => {
            tokio::spawn(request_prekeys(live, item, kind, from_offline));
        }
        SessionControl::DeleteKey(kind) => {
            tokio::spawn(delete_key(live, item, kind));
        }
        SessionControl::Enable if !item.ignore && !item.data.is_empty() => {
            tokio::spawn(async move {
                let peer = item.data.clone();
                {
                    let _work = live.e2ee.work.lock().await;
                    if let Some(rt) = live.e2ee.realtime()
                        && let Err(why) = ensure_sessions(&live, &rt, &peer).await
                    {
                        log::info!("e2ee: enabled by a peer, but no session yet: {why}");
                    }
                }
                done(&live, &item).await;
            });
        }
        SessionControl::GroupInit => {
            tokio::spawn(async move {
                group::on_sender_key(&live, &item).await;
                done(&live, &item).await;
            });
        }
        SessionControl::Other if item.cmd == i64::from(cmd::DOWNGRADE_E2EE_GROUP) => {
            if let Some(g) = &item.thread_id {
                group::downgraded(&live, g);
            }
            tokio::spawn(async move { done(&live, &item).await });
        }
        SessionControl::Disable | SessionControl::Enable | SessionControl::Other => {
            if control == SessionControl::Other {
                log::debug!("e2ee: session item of cmd {} not handled", item.cmd);
            }
            tokio::spawn(async move { done(&live, &item).await });
        }
    }
}

/// 545 `DONE_PROCESS_SESSION` for a processed item.
async fn done<T: Transport + 'static>(live: &Live<T>, item: &SessionItem) {
    let Some(rt) = live.e2ee.realtime() else {
        return;
    };
    let body = protocol::done_process_body(std::slice::from_ref(item));
    if let Err(e) = rt.request(cmd::DONE_PROCESS_SESSION, 0, body).await {
        log::info!("e2ee: session done failed: {e}");
    }
}

/// 580: E2EE was turned off with `peer` (by them or by our other device).
fn disable_peer<T: Transport + 'static>(live: &Live<T>, peer: &str) {
    let was = {
        let mut store = live.e2ee.store();
        let was = store.disable_peer(peer);
        if was {
            live.e2ee.save(&store);
        }
        was
    };
    if was {
        log::info!("e2ee: end-to-end encryption was turned off with a contact");
        live.emit(ClientEvent::E2eeStatus {
            conv: conv(peer),
            status: None,
        });
    }
}

/// 549 `REQUEST_PREKEYS` (`handleRequestPrekeys`): 20 more one-time prekeys (542), or a new
/// bundle (540) when the server asks for one outside the offline queue.
async fn request_prekeys<T: Transport + 'static>(
    live: Arc<Live<T>>,
    item: SessionItem,
    kind: i64,
    from_offline: bool,
) {
    log::info!("e2ee: the server asked for keys (type {kind}, offline {from_offline})");
    let action = {
        let mut store = live.e2ee.store();
        let action = store.local.as_mut().map_or(PrekeyAction::None, |l| {
            l.on_request(&mut OsRng, PrekeyRequest::from_type(kind), from_offline)
        });
        live.e2ee.save(&store);
        action
    };
    apply_prekey_action(&live, action).await;
    done(&live, &item).await;
}

/// Sends what a prekey decision asks for: 542 with new one-time prekeys, or a new bundle.
async fn apply_prekey_action<T: Transport + 'static>(live: &Live<T>, action: PrekeyAction) {
    let Some(rt) = live.e2ee.realtime() else {
        return;
    };
    match action {
        PrekeyAction::None => {}
        PrekeyAction::Submit(ids) => {
            let body = {
                let store = live.e2ee.store();
                let Some(local) = store.local.as_ref() else {
                    return;
                };
                protocol::submit_prekeys_body(local, &local.prekeys_by_id(&ids))
            };
            match rt.request(cmd::SUBMIT_PREKEYS, 0, body).await {
                Ok(a) if a["data"]["err"].as_i64().unwrap_or(0) == 0 => {
                    log::info!("e2ee: uploaded {} one-time prekeys", ids.len());
                }
                Ok(a) => log::warn!(
                    "e2ee: the server refused one-time prekeys ({})",
                    a["data"]["err"]
                ),
                Err(e) => log::warn!("e2ee: uploading one-time prekeys failed: {e}"),
            }
        }
        PrekeyAction::Renew => {
            let _work = live.e2ee.work.lock().await;
            renew(live, &rt).await;
        }
    }
}

/// A new bundle for this computer (same identity key, new registration id and prekeys),
/// sent with 540 `delSS` 0. The new keys replace the old ones only once the server took them;
/// the old ones stay to read messages already sent to them.
async fn renew<T: Transport + 'static>(live: &Live<T>, rt: &RealtimeHandle) {
    let Some(mut next) = live.e2ee.store().local.clone() else {
        return;
    };
    if let Err(e) = next.renew(&mut OsRng, map::now().millis()) {
        return log::warn!("e2ee: cannot make a new bundle: {e}");
    }
    log::info!("e2ee: the server asked for a new bundle; sending one");
    let answer = rt
        .request(
            cmd::SUBMIT_BUNDLE,
            0,
            protocol::submit_bundle_body(&next, false),
        )
        .await;
    match answer.as_ref().map(protocol::parse_submit_bundle) {
        Ok(Ok(_)) => {}
        Ok(Err(code)) => {
            return log::warn!("e2ee: the server refused the new bundle (error {code})");
        }
        Err(e) => return log::warn!("e2ee: sending the new bundle failed: {e}"),
    }
    next.registered = true;
    {
        let mut store = live.e2ee.store();
        store.local = Some(next);
        live.e2ee.save(&store);
    }
    // Our other devices learn the new registration with a fresh init.
    if let Err(why) = ensure_sessions(live, rt, &live.uid.clone()).await {
        log::info!("e2ee: re-init with this account's other devices after renewal: {why}");
    }
}

/// After a decrypt that used up a one-time prekey: refill early when few are left.
fn after_prekey_use<T: Transport + 'static>(live: &Arc<Live<T>>) {
    let action = {
        let mut store = live.e2ee.store();
        let action = store
            .local
            .as_mut()
            .map_or(PrekeyAction::None, |l| l.after_use(&mut OsRng));
        if action != PrekeyAction::None {
            live.e2ee.save(&store);
        }
        action
    };
    if action != PrekeyAction::None {
        let live = live.clone();
        tokio::spawn(async move { apply_prekey_action(&live, action).await });
    }
}

/// 548 `NOTIFY_DELETE_KEY` (`handleDeleteKey`): the device's session goes stale (rebuilt
/// before the next send); type 3 rebuilds it now. Acknowledged as 547.
async fn delete_key<T: Transport + 'static>(
    live: Arc<Live<T>>,
    item: SessionItem,
    kind: DeleteKind,
) {
    let addr = Address::new(item.uid_from.as_str(), item.device);
    log::info!("e2ee: a device changed its keys ({kind:?})");
    if kind != DeleteKind::Unknown {
        let mut store = live.e2ee.store();
        store.mark_stale(&addr, map::now().millis());
        group::forget_sender(&mut store, &item.uid_from, item.device);
        live.e2ee.save(&store);
    }
    if kind == DeleteKind::ForceReinit {
        let _work = live.e2ee.work.lock().await;
        if let Some(rt) = live.e2ee.realtime()
            && let Err(why) = ensure_sessions(&live, &rt, &item.uid_from).await
        {
            log::info!("e2ee: forced re-init failed: {why}");
        }
    }
    done(&live, &item).await;
}

/// 550 `SUBDEVICE_UNSUPPORT`: devices of a peer could not take our message; their sessions
/// go stale so the next send re-checks them (`handleAckMessage`).
pub(super) fn unsupported<T: Transport + 'static>(live: &Live<T>, json: &Value) {
    let Some((owner, devices, ts)) = protocol::parse_unsupported(json, &live.uid) else {
        return;
    };
    log::info!(
        "e2ee: {} device(s) of a contact do not support encrypted messages",
        devices.len()
    );
    let mut store = live.e2ee.store();
    for d in devices {
        store.mark_stale(
            &Address::new(owner.as_str(), d),
            ts.max(map::now().millis()),
        );
    }
    live.e2ee.save(&store);
    drop(store);
    off::offer(live, &owner);
}

async fn process_session_item<T: Transport + 'static>(live: Arc<Live<T>>, item: SessionItem) {
    let addr = Address::new(item.uid_from.as_str(), item.device);
    let result = {
        let mut store = live.e2ee.store();
        let before = store.local.as_ref().map_or(0, |l| l.prekeys.len());
        let r = store.decrypt(&mut OsRng, &addr, &item.data, map::now().millis());
        if store.local.as_ref().map_or(0, |l| l.prekeys.len()) < before {
            drop(store);
            after_prekey_use(&live);
            store = live.e2ee.store();
        }
        if let Ok(plain) = &r {
            let subs = protocol::parse_init_plaintext(plain);
            if item.uid_from == live.uid {
                for d in std::iter::once(item.device).chain(subs) {
                    if d != device::PC && !store.my_devices.contains(&d) {
                        store.my_devices.push(d);
                    }
                }
            }
            live.e2ee.save(&store);
        }
        r
    };
    let Some(rt) = live.e2ee.realtime() else {
        return;
    };
    // An init (543) is acknowledged with 544; an ack (544) is only marked done.
    if item.cmd != i64::from(cmd::ACK_INIT_SESSION) {
        let ack = match &result {
            Ok(_) => {
                let mut store = live.e2ee.store();
                let mine = store.my_devices.clone();
                let env = store
                    .encrypt(&addr, protocol::init_plaintext(&mine).as_bytes())
                    .map(|e| e.envelope);
                live.e2ee.save(&store);
                env.map_err(|_| store.local.as_ref().map_or(0, |l| l.registration_id))
            }
            Err(e) => {
                log::info!("e2ee: cannot process a session init: {e}");
                Err(live
                    .e2ee
                    .store()
                    .local
                    .as_ref()
                    .map_or(0, |l| l.registration_id))
            }
        };
        let body = protocol::ack_session_body(
            &item.uid_from,
            item.device,
            item.ts,
            ack.as_deref().map_err(|e| *e),
        );
        if let Err(e) = rt.request(cmd::ACK_INIT_SESSION, 0, body).await {
            log::info!("e2ee: session ack failed: {e}");
        }
    }
    done(&live, &item).await;
}

// ---- sending ---------------------------------------------------------------------------------

/// A 1-1 text: through `/api/e2ee/pc/message/sms` when the peer is on E2EE, else the plain
/// `message/sms` ([`super::send_user_text`]).
pub(super) async fn send_user_text<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    peer: String,
    local_id: LocalId,
    text: String,
) {
    if !live.e2ee.is_peer(&peer) {
        return super::send_user_text(live, conv, peer, local_id, text).await;
    }
    let event = match send_encrypted(&live, &peer, local_id, &text).await {
        Ok(server_id) => ClientEvent::SendAcked {
            conv,
            local_id,
            server_id,
            ts: map::now(),
        },
        Err(reason) => ClientEvent::SendFailed {
            conv,
            local_id,
            reason,
        },
    };
    live.emit(event);
}

/// Whether `conv` is an E2EE chat: a peer on E2EE, or a group with sender keys.
pub(super) fn is_e2ee_chat<T: Transport + 'static>(live: &Live<T>, conv: &ConvId) -> bool {
    match map::parse_conv(conv) {
        Some((ThreadKind::User, peer)) => live.e2ee.is_peer(peer),
        Some((ThreadKind::Group, group)) => live.e2ee.store().is_group(group),
        None => false,
    }
}

/// A text that is not a composer send (a forward's text, its note) to the E2EE chat `conv`,
/// encrypted as the composer's would be. On success the row is added as our own message (the
/// echo of an E2EE send does not come back to the device that sent it).
pub(super) async fn send_text_to<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    text: &str,
) -> Result<MsgId, String> {
    let now = map::now();
    let client_id = now.millis();
    let sent = match map::parse_conv(conv) {
        Some((ThreadKind::User, peer)) => {
            let local = LocalId(u64::try_from(client_id).unwrap_or_default());
            send_encrypted(live, peer, local, text).await
        }
        Some((ThreadKind::Group, group)) => {
            group::send_encrypted(live, group, client_id, text).await
        }
        None => Err("unknown conversation".to_owned()),
    }?;
    live.emit(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: zalor_model::IncomingMessage {
            server_id: sent.clone(),
            local_id: None,
            sender: zalor_model::UserId::new(live.uid.as_str()),
            ts: now,
            body: zalor_model::MessageBody::Text(text.to_owned()),
            reactions: zalor_model::Reactions::default(),
        },
    });
    Ok(sent)
}

/// A plain send failed: 10002 means the chat needs a trusted device (and is likely E2EE).
pub(super) fn on_plain_send_error<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    e: &zalo_client::Error,
) -> String {
    if e.api_code().map(zalo_client::ApiCode::code) == Some(10002) {
        live.emit(ClientEvent::E2eeStatus {
            conv: conv(peer),
            status: Some(E2eeStatus::NotReady(TRUSTED_DEVICE.to_owned())),
        });
        return TRUSTED_DEVICE.to_owned();
    }
    e.to_string()
}

/// One device's entry of a 1-1 send: `enc` encrypts one field for that device.
pub(super) type BuildEntry<'a> = dyn FnMut(
        &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
        &protocol::E2eeExt,
        &str,
        u32,
    ) -> zalo_e2ee::Result<Entry>
    + Send
    + 'a;

/// Makes sure every device of `peer` and of this account has a session (541/543 where one is
/// missing or the device re-registered).
async fn prepare_peer<T: Transport + 'static>(live: &Live<T>, peer: &str) -> Result<(), String> {
    if let E2eeStatus::NotReady(why) = live.e2ee.status() {
        return Err(why);
    }
    // A device needs a session when it has none, or one for keys it no longer has (the
    // registration id the 563 list reports changed; 0 = not reported).
    let missing = |store: &E2eeStore, uid: &str, devices: &[(u32, u32)]| {
        devices.is_empty()
            || devices.iter().any(|&(d, iid)| {
                let addr = Address::new(uid, d);
                !store.has_session(&addr)
                    || (iid != 0 && store.remote_registration_id(&addr) != Some(iid))
            })
    };
    let (need_peer, need_mine) = {
        let store = live.e2ee.store();
        let p: Vec<(u32, u32)> = store
            .peers
            .get(peer)
            .map(|p| p.devices.iter().map(|(d, i)| (*d, *i)).collect())
            .unwrap_or_default();
        let mine: Vec<(u32, u32)> = store.my_devices.iter().map(|d| (*d, 0)).collect();
        (
            missing(&store, peer, &p),
            !mine.is_empty() && missing(&store, &live.uid, &mine),
        )
    };
    if need_peer || need_mine {
        let rt = live
            .e2ee
            .realtime()
            .ok_or("Not connected: encrypted sends need the realtime connection.")?;
        if need_peer {
            ensure_sessions(live, &rt, peer).await?;
        }
        if need_mine && let Err(why) = ensure_sessions(live, &rt, &live.uid.clone()).await {
            log::info!("e2ee: own devices unavailable for this send: {why}");
        }
    }
    Ok(())
}

/// Encrypts one message for every device of `peer` and every other device of this account
/// (`encryptForAllDevice`) and sends it to `/api/e2ee/pc/message/<kind>`. Returns the server's
/// message id.
pub(super) async fn send_to_peer<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    kind: E2eeKind,
    build: &mut BuildEntry<'_>,
) -> Result<MsgId, String> {
    let _work = live.e2ee.work.lock().await;
    prepare_peer(live, peer).await?;
    let list = {
        let mut store = live.e2ee.store();
        let ours = store.local.as_ref().map(|l| l.registration_id);
        let mut targets: Vec<Address> = store
            .peers
            .get(peer)
            .map(|p| p.devices.keys().map(|d| Address::new(peer, *d)).collect())
            .unwrap_or_default();
        targets.extend(
            store
                .my_devices
                .iter()
                .map(|d| Address::new(live.uid.as_str(), *d)),
        );
        targets.retain(|a| store.has_session(a));
        let mut entries = Vec::new();
        for addr in &targets {
            let remote = store.remote_registration_id(addr).unwrap_or(0);
            let ext = protocol::E2eeExt {
                sender_iid: ours,
                iid: Some(remote),
                ..protocol::E2eeExt::default()
            };
            let mut enc = |p: &[u8]| store.encrypt(addr, p).map(|e| e.envelope);
            match build(&mut enc, &ext, &addr.uid, addr.device) {
                Ok(e) => entries.push(e),
                Err(e) => log::warn!("e2ee: cannot encrypt for a device: {e}"),
            }
        }
        live.e2ee.save(&store);
        if !entries
            .iter()
            .any(|e| e.get("toId").and_then(Value::as_str) == Some(peer))
        {
            return Err(WAITING_FOR_PHONE.to_owned());
        }
        outgoing::list_params(&entries)
    };
    let call = SendE2ee {
        kind,
        list_params: list,
        thread_id: peer.to_owned(),
        client_id,
    };
    match live.api.call(&call.request(), &live.codec).await {
        Ok(data) => sent_msg_id(&data)
            .map(|id| MsgId::new(id.as_str()))
            .inspect(|id| live.e2ee.note_sent(id, client_id))
            .ok_or_else(|| "the server returned no message id".into()),
        Err(e) => Err(on_plain_send_error(live, peer, &e)),
    }
}

/// A 1-1 text entry: `message, textProperties?, e2eeExt, ttl, toId, platform`.
fn text_entry(
    enc: &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
    text: &str,
    styles: Option<&str>,
    ext: &protocol::E2eeExt,
    to: &str,
    device: u32,
) -> zalo_e2ee::Result<Entry> {
    let mut e = Entry::new();
    e.push("message", enc(text.as_bytes())?);
    if let Some(s) = styles.filter(|s| !s.is_empty()) {
        e.push("textProperties", enc(s.as_bytes())?);
    }
    e.device_tail(ext, to, device);
    Ok(e)
}

async fn send_encrypted<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    local_id: LocalId,
    text: &str,
) -> Result<MsgId, String> {
    send_styled(
        live,
        peer,
        i64::try_from(local_id.0).unwrap_or(i64::MAX),
        text,
        None,
    )
    .await
}

/// A text, formatted when `styles` (the `textProperties` JSON) is given.
pub(super) async fn send_styled<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    text: &str,
    styles: Option<&str>,
) -> Result<MsgId, String> {
    let mut build =
        |enc: &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
         ext: &protocol::E2eeExt,
         to: &str,
         device: u32| text_entry(enc, text, styles, ext, to, device);
    send_to_peer(live, peer, client_id, E2eeKind::Sms, &mut build).await
}

// ---- receipts and media ----------------------------------------------------------------------

/// Whether a received 1-1 message is end-to-end encrypted (its cmd or its `e2ee` ext).
pub(super) fn is_e2ee_msg(m: &GroupMsg) -> bool {
    m.extra.get("e2ee").is_some_and(Value::is_string)
        || [cmd::RECEIVE_ONEONE, cmd::PUSH_MISS]
            .iter()
            .chain(cmd::E2EE_QUEUES.iter())
            .any(|&c| i64::from(c) == m.cmd)
}

/// Delivery receipts for E2EE 1-1 messages (`/api/e2ee/pc/t/message/delivered`): the plain
/// item plus `fDI` (the sender's device) and `rGmi` (the real message id).
pub(super) async fn send_delivered<T: Transport + 'static>(live: &Live<T>, msgs: &[GroupMsg]) {
    if msgs.is_empty() {
        return;
    }
    let plain = zalo_client::api::unverified::UserDelivered::delivered(msgs);
    let data: Vec<Value> = plain
        .msg_infos
        .data
        .iter()
        .zip(msgs)
        .filter_map(|(item, m)| {
            let mut v = serde_json::to_value(item).ok()?;
            let o = v.as_object_mut()?;
            let device = m
                .params_ext
                .as_ref()
                .and_then(|p| serde_json::to_value(p).ok())
                .and_then(|p| p["platformType"].as_i64())
                .unwrap_or(-1);
            let real = m.real_msg_id.as_str();
            o.insert("fDI".into(), Value::from(device));
            o.insert(
                "rGmi".into(),
                Value::from(if real.is_empty() || real == "0" {
                    m.msg_id.as_str().to_owned()
                } else {
                    real.to_owned()
                }),
            );
            Some(v)
        })
        .collect();
    // `{seen, data}`: the item keys keep their struct order inside each object.
    let items: Vec<String> = data
        .iter()
        .map(|v| {
            let mut e = Entry::new();
            for k in [
                "cmi", "gmi", "si", "di", "mt", "st", "at", "cmd", "ts", "fDI", "rGmi",
            ] {
                if let Some(x) = v.get(k) {
                    e.push(k, x.clone());
                }
            }
            e.to_json()
        })
        .collect();
    let call = E2eeDelivered {
        msg_infos: format!(r#"{{"seen":0,"data":[{}]}}"#, items.join(",")),
    };
    if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
        log::warn!("E2EE delivery receipt failed: {e}");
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
mod vault_tests {
    //! The key store's keyring wrapping, with a fake keyring.
    use std::collections::HashMap;

    use super::*;

    /// A keyring in memory; `broken` refuses everything, as a missing Secret Service does.
    #[derive(Default)]
    struct FakeKeyring {
        entries: Mutex<HashMap<String, String>>,
        broken: bool,
    }

    impl SecretBackend for FakeKeyring {
        fn get(&self, account: &str) -> zalo_client::Result<Option<String>> {
            if self.broken {
                return Err(zalo_client::Error::Storage("no keyring".into()));
            }
            Ok(self.entries.lock().unwrap().get(account).cloned())
        }
        fn set(&self, account: &str, secret: &str) -> zalo_client::Result<()> {
            if self.broken {
                return Err(zalo_client::Error::Storage("no keyring".into()));
            }
            self.entries
                .lock()
                .unwrap()
                .insert(account.to_owned(), secret.to_owned());
            Ok(())
        }
        fn delete(&self, account: &str) -> zalo_client::Result<()> {
            self.entries.lock().unwrap().remove(account);
            Ok(())
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("zalor-e2ee-vault-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn put_identity(e: &E2ee) -> u32 {
        let mut store = e.store();
        let local = LocalIdentity::generate(&mut OsRng, device::PC, 0);
        let reg = local.registration_id;
        *store = E2eeStore::with_identity(local);
        e.save(&store);
        reg
    }

    #[test]
    fn the_store_is_sealed_under_a_keyring_key() {
        let root = dir("sealed");
        let keyring = FakeKeyring::default();
        let e = E2ee::open(Some(&root), "42", Some(&keyring));
        let reg = put_identity(&e);
        let path = store_path(&root, "42");
        assert!(E2eeStore::is_sealed(&path));
        assert!(keyring.entries.lock().unwrap().contains_key("e2ee:42"));
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("registration_id"));
        // Reopened with the same keyring: the keys are back.
        let again = E2ee::open(Some(&root), "42", Some(&keyring));
        assert_eq!(again.store().local.as_ref().unwrap().registration_id, reg);
        assert!(again.blocked().is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn without_a_keyring_the_store_stays_a_private_file() {
        let root = dir("plain");
        let keyring = FakeKeyring {
            broken: true,
            ..FakeKeyring::default()
        };
        let e = E2ee::open(Some(&root), "42", Some(&keyring));
        let reg = put_identity(&e);
        let path = store_path(&root, "42");
        assert!(!E2eeStore::is_sealed(&path));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // A keyring that works later seals it on the next save.
        let working = FakeKeyring::default();
        let e = E2ee::open(Some(&root), "42", Some(&working));
        assert_eq!(e.store().local.as_ref().unwrap().registration_id, reg);
        let store = e.store();
        e.save(&store);
        drop(store);
        assert!(E2eeStore::is_sealed(&path));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_sealed_store_without_its_key_is_left_alone() {
        let root = dir("locked");
        let keyring = FakeKeyring::default();
        let e = E2ee::open(Some(&root), "42", Some(&keyring));
        put_identity(&e);
        let path = store_path(&root, "42");
        let before = std::fs::read(&path).unwrap();
        for other in [
            FakeKeyring::default(),
            FakeKeyring {
                broken: true,
                ..FakeKeyring::default()
            },
        ] {
            let locked = E2ee::open(Some(&root), "42", Some(&other));
            assert_eq!(locked.blocked(), Some(STORE_LOCKED));
            assert!(locked.store().local.is_none());
            // Saving does not overwrite the sealed file.
            let store = locked.store();
            locked.save(&store);
            drop(store);
            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert!(!locked.register);
        }
        // No keyring at all: the same.
        assert_eq!(
            E2ee::open(Some(&root), "42", None).blocked(),
            Some(STORE_LOCKED)
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
