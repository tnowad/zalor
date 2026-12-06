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
//! - A text to an E2EE peer is encrypted for each of its devices and each other device of the
//!   account (541/543 first where a session is missing), then sent with
//!   `/api/e2ee/pc/message/sms` (`SendE2eeText`).
//!
//! The store is `<data dir>/e2ee/<uid>.json`, mode 0600.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rand_core::OsRng;
use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::e2ee::SendE2eeText;
use zalo_e2ee::protocol::{self, BundleError, DeviceParams, SessionItem, cmd};
use zalo_e2ee::{Address, E2eeStore, LocalIdentity, PreKeyBundle, device};
use zalo_realtime::{ChatMessage, E2eeSessionEvent, RealtimeHandle, ThreadKind};
use zalor_model::e2ee::UNREADABLE_TEXT;
use zalor_model::{ClientEvent, ConvId, E2eeStatus, LocalId, MsgId};

use super::{Live, map};

/// Directory of the stores, below the data directory.
const STORE_DIR: &str = "e2ee";
/// `ZALOR_E2EE=register` allows registering this computer's keys.
const REGISTER_ENV: &str = "ZALOR_E2EE";

/// The chat is E2EE and this computer has no keys.
pub(super) const NOT_SET_UP: &str = "End-to-end encrypted chat. This computer is not set up for \
     encrypted chats, so zalor cannot read or send messages here: read and reply on your phone. \
     To set this computer up, restart zalor with ZALOR_E2EE=register, then open Zalo on your \
     phone and keep it online until it has accepted this computer.";
/// Registered, but the phone (or the contact) has no session with this computer yet.
pub(super) const WAITING_FOR_PHONE: &str = "End-to-end encrypted chat. Your phone has not \
     accepted this computer yet: open Zalo on your phone, keep it online for a minute, then try \
     again. Messages from before this computer was set up stay on the phone (Sync messages from \
     phone copies them).";
/// The server has another key for this computer's slot (another Zalo PC registered).
pub(super) const REPLACED: &str = "End-to-end encrypted chat. Another Zalo PC has registered \
     encryption keys since zalor did, so this computer cannot read new encrypted messages. \
     Restart zalor with ZALOR_E2EE=register to register again.";
/// `error_code` 10002 on a send: the chat needs a trusted device.
pub(super) const TRUSTED_DEVICE: &str = "This chat needs a trusted device (Zalo error 10002). \
     Open Zalo on your phone and confirm this computer, or read and reply on the phone.";
/// An E2EE group message (sender keys are not wired yet).
const GROUP_UNREADABLE: &str = "Encrypted group message: zalor cannot read encrypted groups yet. \
     Open it on your phone.";

/// The E2EE state of the signed-in account.
pub(super) struct E2ee {
    path: Option<PathBuf>,
    store: Mutex<E2eeStore>,
    realtime: Mutex<Option<RealtimeHandle>>,
    register: bool,
    /// Why this computer cannot take part (one of the texts above), when it cannot.
    blocked: Mutex<Option<&'static str>>,
    /// One session setup or send at a time.
    work: tokio::sync::Mutex<()>,
}

impl E2ee {
    /// Opens the store of `uid` below `root` (memory only without a data directory).
    pub(super) fn open(root: Option<&Path>, uid: &str) -> Self {
        let path = root.map(|r| store_path(r, uid));
        let store = path.as_deref().map_or_else(E2eeStore::default, |p| {
            E2eeStore::load(p).unwrap_or_else(|e| {
                log::warn!("e2ee: cannot read the key store, starting empty: {e}");
                E2eeStore::default()
            })
        });
        let register = std::env::var(REGISTER_ENV).is_ok_and(|v| v == "register");
        Self {
            path,
            store: Mutex::new(store),
            realtime: Mutex::new(None),
            register,
            blocked: Mutex::new(None),
            work: tokio::sync::Mutex::new(()),
        }
    }

    fn store(&self) -> MutexGuard<'_, E2eeStore> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, store: &E2eeStore) {
        if let Some(path) = &self.path
            && let Err(e) = store.save(path)
        {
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
    let peers: Vec<String> = live.e2ee.store().peers.keys().cloned().collect();
    for peer in peers {
        live.emit(ClientEvent::E2eeStatus {
            conv: conv(&peer),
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
    let registered = live
        .e2ee
        .store()
        .local
        .as_ref()
        .is_some_and(|l| l.registered);
    if live.e2ee.register && !registered {
        let _work = live.e2ee.work.lock().await;
        register(&live, &rt).await;
    }
    emit_statuses(&live);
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
/// message for each new session. Returns the devices of `uid` with a session.
async fn ensure_sessions<T: Transport + 'static>(
    live: &Live<T>,
    rt: &RealtimeHandle,
    uid: &str,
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
        } else {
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

/// Decrypts an incoming E2EE message in place. Returns `false` when the message should not
/// reach the model (our own send, echoed back to the device that sent it).
pub(super) fn incoming<T: Transport + 'static>(live: &Live<T>, m: &mut ChatMessage) -> bool {
    if !protocol::is_e2ee_message(&m.raw) {
        return true;
    }
    if m.thread == ThreadKind::Group {
        set_text(m, GROUP_UNREADABLE.to_owned());
        return true;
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
    let plain = sender_device.and_then(|d| decrypt_content(live, &sender, d, &m.content));
    set_text(m, plain.unwrap_or_else(|| UNREADABLE_TEXT.to_owned()));
    true
}

/// Replaces the message's content with `text`, in the typed field and in `raw` (which the
/// mapping reads). Other encrypted fields (`quote`, `mentions`, styles) are dropped.
fn set_text(m: &mut ChatMessage, text: String) {
    m.content = Value::String(text);
    if let Some(o) = m.raw.as_object_mut() {
        o.insert("content".to_owned(), m.content.clone());
        o.remove("quote");
        o.remove("mentions");
        o.remove("textProperties");
    }
}

/// The text of an E2EE message: `content` is the envelope (plain text), or an object whose
/// `title` is (formatted text; its `params` would be the next cipher).
fn decrypt_content<T: Transport + 'static>(
    live: &Live<T>,
    uid: &str,
    device: u32,
    content: &Value,
) -> Option<String> {
    let envelope = match content {
        Value::String(s) => s.as_str(),
        Value::Object(o) => o.get("title")?.as_str()?,
        _ => return None,
    };
    let mut store = live.e2ee.store();
    store.local.as_ref()?;
    match store.decrypt(
        &mut OsRng,
        &Address::new(uid, device),
        envelope,
        map::now().millis(),
    ) {
        Ok(plain) => {
            live.e2ee.save(&store);
            Some(String::from_utf8_lossy(&plain).into_owned())
        }
        Err(e) => {
            log::info!("e2ee: cannot decrypt a message from device {device}: {e}");
            None
        }
    }
}

/// An `eesession` item (an init from a peer or from our phone, or an ack of ours).
pub(super) fn session_event<T: Transport + 'static>(live: &Arc<Live<T>>, event: &E2eeSessionEvent) {
    let Some(item) = SessionItem::parse(&event.raw) else {
        return log::debug!("e2ee: a session item without the expected fields");
    };
    if item.uid_from != live.uid {
        learn_peer(live, &item.uid_from, Some(item.device));
    }
    if !live
        .e2ee
        .store()
        .local
        .as_ref()
        .is_some_and(|l| l.registered)
    {
        return log::debug!("e2ee: session item ignored: this computer is not registered");
    }
    tokio::spawn(process_session_item(live.clone(), item));
}

async fn process_session_item<T: Transport + 'static>(live: Arc<Live<T>>, item: SessionItem) {
    let addr = Address::new(item.uid_from.as_str(), item.device);
    let result = {
        let mut store = live.e2ee.store();
        let r = store.decrypt(&mut OsRng, &addr, &item.data, map::now().millis());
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
    let done = protocol::done_process_body(std::slice::from_ref(&item));
    if let Err(e) = rt.request(cmd::DONE_PROCESS_SESSION, 0, done).await {
        log::info!("e2ee: session done failed: {e}");
    }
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

async fn send_encrypted<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    local_id: LocalId,
    text: &str,
) -> Result<MsgId, String> {
    if let E2eeStatus::NotReady(why) = live.e2ee.status() {
        return Err(why);
    }
    let _work = live.e2ee.work.lock().await;
    let rt = live.e2ee.realtime();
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
        let rt = rt.ok_or("Not connected: encrypted sends need the realtime connection.")?;
        if need_peer {
            ensure_sessions(live, &rt, peer).await?;
        }
        if need_mine && let Err(why) = ensure_sessions(live, &rt, &live.uid.clone()).await {
            log::info!("e2ee: own devices unavailable for this send: {why}");
        }
    }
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
        let mut entries = Vec::new();
        targets.retain(|a| store.has_session(a));
        for addr in &targets {
            match store.encrypt(addr, text.as_bytes()) {
                Ok(e) => entries.push(DeviceParams::text(
                    &addr.uid,
                    addr.device,
                    e.envelope,
                    e.remote_registration_id,
                    ours,
                )),
                Err(e) => log::warn!("e2ee: cannot encrypt for a device: {e}"),
            }
        }
        live.e2ee.save(&store);
        if !entries.iter().any(|e| e.to_id == peer) {
            return Err(WAITING_FOR_PHONE.to_owned());
        }
        protocol::list_params(&entries)
    };
    let call = SendE2eeText {
        list_params: list,
        thread_id: peer.to_owned(),
        client_id: i64::try_from(local_id.0).unwrap_or(i64::MAX),
    };
    match live.api.call_api(&call, &live.codec).await {
        Ok(sent) if !sent.msg_id.is_empty() => Ok(MsgId::new(sent.msg_id.as_str())),
        Ok(_) => Err("the server returned no message id".into()),
        Err(e) => Err(on_plain_send_error(live, peer, &e)),
    }
}
