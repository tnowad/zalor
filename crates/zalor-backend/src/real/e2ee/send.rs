//! Sending to end-to-end encrypted chats.

use super::{
    Address, Arc, ClientEvent, ConvId, E2eeDelivered, E2eeKind, E2eeStatus, E2eeStore, Entry,
    GroupMsg, Live, LocalId, MsgId, SendE2ee, TRUSTED_DEVICE, ThreadKind, Transport, Value,
    WAITING_FOR_PHONE, cmd, conv, ensure_sessions, group, map, outgoing, protocol, sent_msg_id,
};

// ---- sending ---------------------------------------------------------------------------------

/// A 1-1 text: through `/api/e2ee/pc/message/sms` when the peer is on E2EE, else the plain
/// `message/sms` ([`super::super::send_user_text`]).
pub(in crate::real) async fn send_user_text<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    peer: String,
    local_id: LocalId,
    text: String,
) {
    if !live.e2ee.is_peer(&peer) {
        if super::trust::refused_plain(&live, &conv, local_id) {
            return;
        }
        return super::super::send_user_text(live, conv, peer, local_id, text).await;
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
pub(in crate::real) fn is_e2ee_chat<T: Transport + 'static>(live: &Live<T>, conv: &ConvId) -> bool {
    match map::parse_conv(conv) {
        Some((ThreadKind::User, peer)) => live.e2ee.is_peer(peer),
        Some((ThreadKind::Group, group)) => live.e2ee.store().is_group(group),
        None => false,
    }
}

/// A text that is not a composer send (a forward's text, its note) to the E2EE chat `conv`,
/// encrypted as the composer's would be. On success the row is added as our own message (the
/// echo of an E2EE send does not come back to the device that sent it).
pub(in crate::real) async fn send_text_to<T: Transport + 'static>(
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
        None => Err(zalor_ui::i18n::t("err.no_such_conv").to_owned()),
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
pub(in crate::real) fn on_plain_send_error<T: Transport + 'static>(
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
pub(in crate::real) type BuildEntry<'a> = dyn FnMut(
        &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
        &protocol::E2eeExt,
        &str,
        u32,
    ) -> zalo_e2ee::Result<Entry>
    + Send
    + 'a;

/// Makes sure every device of `peer` and of this account has a session (541/543 where one is
/// missing or the device re-registered).
pub(super) async fn prepare_peer<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
) -> Result<(), String> {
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
            .ok_or(zalor_ui::i18n::t("err.e2ee_offline"))?;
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
pub(in crate::real) async fn send_to_peer<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    kind: E2eeKind,
    build: &mut BuildEntry<'_>,
) -> Result<MsgId, String> {
    let id = u64::try_from(client_id).unwrap_or_default();
    let _work = live.e2ee.work.lock().await;
    if live.e2ee.busy() {
        live.outbox.note_unsent(id);
        return Err(super::trust::STATE_UNKNOWN.to_owned());
    }
    let prepared = prepare_peer(live, peer).await;
    super::trust::deliver(live, Some(&conv(peer)), &[peer.to_owned()]);
    if prepared.is_err() {
        live.outbox.note_unsent(id);
    }
    prepared?;
    // Asked before the store is taken: the times' lock comes before it (`lock_order`).
    let ttl = live.ttl_of(ThreadKind::User, peer);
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
                Ok(mut e) => {
                    e.set_ttl(ttl);
                    entries.push(e);
                }
                Err(e) => log::warn!("e2ee: cannot encrypt for a device: {e}"),
            }
        }
        let saved = live.e2ee.save(&store);
        // Before the queue is told anything: its lock is never taken with the store held.
        drop(store);
        if !saved {
            live.outbox.note_unsent(id);
            return Err(zalor_ui::i18n::t("e2ee.setup_storage").to_owned());
        }
        if !entries
            .iter()
            .any(|e| e.get("toId").and_then(Value::as_str) == Some(peer))
        {
            live.outbox.note_unsent(id);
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
            .ok_or_else(|| zalor_ui::i18n::t("err.no_message_id").to_owned()),
        Err(e) => {
            live.outbox.note(id, &e);
            Err(on_plain_send_error(live, peer, &e))
        }
    }
}

/// A 1-1 text entry: `message, textProperties?, e2eeExt, ttl, toId, platform`.
pub(super) fn text_entry(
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

pub(in crate::real) async fn send_encrypted<T: Transport + 'static>(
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
pub(in crate::real) async fn send_styled<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    text: &str,
    styles: Option<&str>,
) -> Result<MsgId, String> {
    let to = crate::real::map::conv_id(ThreadKind::User, peer);
    live.outbox.may_send(&to).map_err(str::to_owned)?;
    let mut build =
        |enc: &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
         ext: &protocol::E2eeExt,
         to: &str,
         device: u32| text_entry(enc, text, styles, ext, to, device);
    let id = send_to_peer(live, peer, client_id, E2eeKind::Sms, &mut build).await?;
    super::sent::text(live, &super::user(peer), &id, client_id, text);
    Ok(id)
}

// ---- receipts and media ----------------------------------------------------------------------

/// Whether a received 1-1 message is end-to-end encrypted (its cmd or its `e2ee` ext).
pub(in crate::real) fn is_e2ee_msg(m: &GroupMsg) -> bool {
    m.extra.get("e2ee").is_some_and(Value::is_string)
        || [cmd::RECEIVE_ONEONE, cmd::PUSH_MISS]
            .iter()
            .chain(cmd::E2EE_QUEUES.iter())
            .any(|&c| i64::from(c) == m.cmd)
}

/// Delivery receipts for E2EE 1-1 messages (`/api/e2ee/pc/t/message/delivered`): the plain
/// item plus `fDI` (the sender's device) and `rGmi` (the real message id).
pub(in crate::real) async fn send_delivered<T: Transport + 'static>(
    live: &Live<T>,
    msgs: &[GroupMsg],
) {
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
