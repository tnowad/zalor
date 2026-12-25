//! Encryption sessions with peers: the server's session events and prekeys.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::Ordering;

use super::{
    Address, Arc, ClientEvent, DeleteKind, E2eeSessionEvent, Live, OsRng, PrekeyAction,
    PrekeyRequest, RealtimeHandle, SessionControl, SessionItem, Transport, Value, cmd, conv,
    device, ensure_sessions, group, learn_peer, map, off, protocol, registered, trust,
};

/// An `eesession` item: a session init or ack (543/544), a prekey request (549), a key
/// deletion (548), E2EE turned off or on with a peer (580/581), a group sender key (561).
pub(in crate::real) fn session_event<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    event: &E2eeSessionEvent,
) {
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
                disable_peer(live, peer, false);
            }
        }
        SessionControl::Enable if !item.ignore => learn_peer(live, &item.data, None),
        // A group's sender key or downgrade says which way the group is, also to a computer
        // that has no keys of its own.
        SessionControl::GroupInit => {
            if let Some(g) = &item.group_id {
                group::learn(live, g);
            }
        }
        SessionControl::Other if item.cmd == i64::from(cmd::DOWNGRADE_E2EE_GROUP) => {
            if let Some(g) = &item.thread_id {
                group::downgraded(live, g);
            }
        }
        SessionControl::Init | SessionControl::Ack if item.uid_from != live.uid => {
            learn_peer(live, &item.uid_from, Some(item.device));
        }
        _ => {}
    }
    if !registered(live) {
        // With the store not open, this may be ours and only unread: nothing from here on is
        // acknowledged, so that the queue gives it again.
        if live.e2ee.busy() {
            live.e2ee.lost.store(true, Ordering::SeqCst);
        }
        // The items of this slot belong to whoever registered it (maybe the official Zalo
        // PC): neither processed nor acknowledged here.
        return log::debug!("e2ee: session item ignored: this computer is not registered");
    }
    // A job per item: the queue's cursor is not saved before it is handled.
    let (jobs, live) = (live.clone(), live.clone());
    let spawn = |job: Pin<Box<dyn Future<Output = ()> + Send>>| jobs.e2ee.spawn_job(job);
    match control {
        SessionControl::Init | SessionControl::Ack => {
            spawn(Box::pin(process_session_item(live, item)));
        }
        SessionControl::RequestPrekeys(kind) => {
            spawn(Box::pin(request_prekeys(live, item, kind, from_offline)));
        }
        SessionControl::DeleteKey(kind) => {
            spawn(Box::pin(delete_key(live, item, kind)));
        }
        SessionControl::Enable if !item.ignore && !item.data.is_empty() => {
            spawn(Box::pin(async move {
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
            }));
        }
        SessionControl::GroupInit => {
            spawn(Box::pin(async move {
                group::on_sender_key(&live, &item).await;
                done(&live, &item).await;
            }));
        }
        SessionControl::Disable | SessionControl::Enable | SessionControl::Other => {
            if control == SessionControl::Other {
                log::debug!("e2ee: session item of cmd {} not handled", item.cmd);
            }
            spawn(Box::pin(async move { done(&live, &item).await }));
        }
    }
}

/// 545 `DONE_PROCESS_SESSION` for a processed item.
pub(super) async fn done<T: Transport + 'static>(live: &Live<T>, item: &SessionItem) {
    let Some(rt) = live.e2ee.realtime() else {
        return;
    };
    // Not before what it changed is on disk: the server forgets the item.
    if !live.e2ee.flush() {
        return log::warn!("e2ee: a session item is not acknowledged: its state is not saved");
    }
    let body = protocol::done_process_body(std::slice::from_ref(item));
    if let Err(e) = rt.request(cmd::DONE_PROCESS_SESSION, 0, body).await {
        log::info!("e2ee: session done failed: {e}");
    }
}

/// 580: E2EE was turned off with `peer`. Unless the user asked for it here (`by_user`), the
/// chat says so and holds sends until they have seen it.
pub(super) fn disable_peer<T: Transport + 'static>(live: &Live<T>, peer: &str, by_user: bool) {
    let was = {
        let mut store = live.e2ee.store();
        let was = store.disable_peer(peer);
        if was {
            // Under the same lock: no send may find the chat plain and not held.
            if !by_user {
                store.trust.set_off(conv(peer).as_str());
            }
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
        if !by_user {
            trust::announce_off(live, &conv(peer));
        }
    }
}

/// 549 `REQUEST_PREKEYS` (`handleRequestPrekeys`): 20 more one-time prekeys (542), or a new
/// bundle (540) when the server asks for one outside the offline queue.
pub(super) async fn request_prekeys<T: Transport + 'static>(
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
        // Keys that are not kept are not uploaded: nobody could read what is sent to them.
        if !live.e2ee.save(&store) {
            return;
        }
        action
    };
    apply_prekey_action(&live, action).await;
    done(&live, &item).await;
}

/// Sends what a prekey decision asks for: 542 with new one-time prekeys, or a new bundle.
pub(super) async fn apply_prekey_action<T: Transport + 'static>(
    live: &Live<T>,
    action: PrekeyAction,
) {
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
pub(super) async fn renew<T: Transport + 'static>(live: &Live<T>, rt: &RealtimeHandle) {
    let next = {
        let store = live.e2ee.store();
        // A new bundle is not sent when the store could not keep it afterwards.
        if !live.e2ee.save(&store) {
            return;
        }
        store.local.clone()
    };
    let Some(mut next) = next else {
        return;
    };
    let old = next.registration_id;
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
        // Another process set new keys while this was on its way: those stay, and the next
        // connection's 564 says which the server has.
        if store.local.as_ref().map(|l| l.registration_id) != Some(old) {
            return;
        }
        store.local = Some(next);
        live.e2ee.save(&store);
    }
    // Our other devices learn the new registration with a fresh init.
    if let Err(why) = ensure_sessions(live, rt, &live.uid.clone()).await {
        log::info!("e2ee: re-init with this account's other devices after renewal: {why}");
    }
}

/// After a decrypt that used up a one-time prekey: refill early when few are left.
pub(super) fn after_prekey_use<T: Transport + 'static>(live: &Arc<Live<T>>) {
    let action = {
        let mut store = live.e2ee.store();
        let action = store
            .local
            .as_mut()
            .map_or(PrekeyAction::None, |l| l.after_use(&mut OsRng));
        if action != PrekeyAction::None && !live.e2ee.save(&store) {
            return;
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
pub(super) async fn delete_key<T: Transport + 'static>(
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
    trust::deliver(&live, None, &[]);
    done(&live, &item).await;
}

/// 550 `SUBDEVICE_UNSUPPORT`: devices of a peer could not take our message; their sessions
/// go stale so the next send re-checks them (`handleAckMessage`).
pub(in crate::real) fn unsupported<T: Transport + 'static>(live: &Live<T>, json: &Value) {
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

pub(super) async fn process_session_item<T: Transport + 'static>(
    live: Arc<Live<T>>,
    item: SessionItem,
) {
    let addr = Address::new(item.uid_from.as_str(), item.device);
    let result = {
        let mut store = live.e2ee.store();
        let before = store.local.as_ref().map_or(0, |l| l.prekeys.len());
        let r = live.e2ee.once(&mut store, &item.data, |s| {
            s.decrypt(&mut OsRng, &addr, &item.data, map::now().millis())
        });
        if store.local.as_ref().map_or(0, |l| l.prekeys.len()) < before {
            // Written before the store is let go: another process may write it next.
            live.e2ee.save(&store);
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
    trust::deliver(&live, None, &[]);
    if result.is_ok() {
        super::pending::retry(&live, None, &item.uid_from);
        if item.uid_from == live.uid {
            if item.device == device::MOBILE {
                super::setup::phone_answered(&live);
            }
            super::setup::announce(&live);
        }
    }
    let Some(rt) = live.e2ee.realtime() else {
        return;
    };
    if !live.e2ee.flush() {
        return;
    }
    // An init (543) is acknowledged with 544; an ack (544) is only marked done.
    if item.cmd != i64::from(cmd::ACK_INIT_SESSION) {
        let ack = match &result {
            Ok(_) => {
                let mut store = live.e2ee.store();
                let mine = store.my_devices.clone();
                let env = store
                    .encrypt(&addr, protocol::init_plaintext(&mine).as_bytes())
                    .map(|e| e.envelope);
                if !live.e2ee.save(&store) {
                    return;
                }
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
