//! End-to-end encrypted groups (`docs/re/e2ee.md` §9): sender keys.
//!
//! - Our sender key for a group goes to every member device (and our other devices) over the
//!   pairwise sessions, with 561 `INIT_SESSION_GROUP`; a device gets it once
//!   (`GroupInfo::distributed`). `REINIT` asks a device we have no key from to send its own.
//! - A text is one entry for the whole group, its fields encrypted with our sender key, posted
//!   to `/api/e2ee/pc/group/sms`.
//! - Incoming 552/514 messages are decrypted with the sender's key; a 561 from a member stores
//!   their key (and a `CREATE`/`REINIT` is answered with ours).
//! - A member who leaves or is removed: their keys are dropped **and our key is replaced**
//!   (so they cannot read what follows; PC keeps its key). We leave or the group is
//!   downgraded (582): everything about the group is forgotten.
//!
//! Zalo ships group E2EE switched off (`e2ee.group.deactivated` defaults to true); a group is
//! only treated as E2EE when the server lists it (`getlg/e2ee`), a member's 561 arrives, or an
//! E2EE group message does.

use std::sync::Arc;

use rand_core::OsRng;
use zalo_client::Transport;
use zalo_client::api::GetGroupInfo;
use zalo_client::api::composer::MentionWire;
use zalo_client::api::e2ee::{E2eeKind, EncryptUserIds, SendE2eeGroup, id_map, sent_msg_id};
use zalo_e2ee::content;
use zalo_e2ee::group::member_device;
use zalo_e2ee::outgoing::{self, Entry, GroupMention, QuoteFields};
use zalo_e2ee::protocol::{self, SessionItem, cmd, group_init};
use zalo_e2ee::{Address, E2eeStore, device};
use zalo_realtime::{ChatMessage, ThreadKind};
use zalor_model::e2ee::GROUP_UNREADABLE_TEXT;
use zalor_model::{AdminEvent, ClientEvent, ConvId, E2eeStatus, LocalId, MsgId};

use super::{Live, ensure_member_sessions, ensure_sessions, finish_decrypt, map, registered};

fn group_conv(group: &str) -> ConvId {
    map::conv_id(ThreadKind::Group, group)
}

/// Marks `group` as E2EE (and tells the model) when it was not.
pub(super) fn learn<T: Transport + 'static>(live: &Live<T>, group: &str) {
    let new = {
        let mut store = live.e2ee.store();
        let new = store.learn_group(group);
        if new {
            live.e2ee.save(&store);
        }
        new
    };
    super::trust::turned_on(live, &group_conv(group));
    if new {
        live.emit(ClientEvent::E2eeStatus {
            conv: group_conv(group),
            status: Some(live.e2ee.status()),
        });
    }
}

/// A 552/514 group message: decrypted with the sender's key. Returns as
/// [`super::incoming`] does.
pub(in crate::real) fn incoming<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    m: &mut ChatMessage,
) -> Option<bool> {
    let group = m.thread_id.clone();
    learn(live, &group);
    let sender_device = protocol::sender_device(&m.raw);
    let own = m.is_self || m.uid_from == "0";
    if own && sender_device == Some(device::PC) {
        return None;
    }
    let sender = if own {
        live.uid.clone()
    } else {
        m.uid_from.clone()
    };
    let result = sender_device
        .ok_or(zalo_e2ee::Error::Malformed("platformType"))
        .and_then(|d| {
            let mut store = live.e2ee.store();
            let mut raw = m.raw.clone();
            let out = content::decrypt_message(&mut raw, |c| {
                live.e2ee
                    .once(&mut store, c, |s| s.group_decrypt(&group, &sender, d, c))
            })?;
            live.e2ee.save(&store);
            m.raw = raw;
            Ok(out)
        });
    super::trust::deliver(
        live,
        Some(&group_conv(&group)),
        std::slice::from_ref(&sender),
    );
    Some(finish_decrypt(live, m, result, GROUP_UNREADABLE_TEXT))
}

/// A member's sender key (561 `eesession`, `processInitGroup`): decrypted with the pairwise
/// session and stored; a `CREATE` or `REINIT` is answered with our key.
pub(super) async fn on_sender_key<T: Transport + 'static>(live: &Arc<Live<T>>, item: &SessionItem) {
    let Some(group) = item.group_id.clone() else {
        return log::debug!("e2ee: a group sender key without its group");
    };
    let addr = Address::new(item.uid_from.as_str(), item.device);
    let new_group = !live.e2ee.store().is_group(&group);
    let stored = {
        let mut store = live.e2ee.store();
        let r = live
            .e2ee
            .once(&mut store, &item.data, |s| {
                s.decrypt(&mut OsRng, &addr, &item.data, map::now().millis())
            })
            .and_then(|dist| {
                store.process_distribution(&group, &item.uid_from, item.device, &dist)
            });
        if r.is_ok() {
            live.e2ee.save(&store);
        }
        r
    };
    match stored {
        Ok(_) => {
            super::trust::turned_on(live, &group_conv(&group));
            super::trust::deliver(
                live,
                Some(&group_conv(&group)),
                std::slice::from_ref(&item.uid_from),
            );
            if new_group {
                live.emit(ClientEvent::E2eeStatus {
                    conv: group_conv(&group),
                    status: Some(live.e2ee.status()),
                });
            }
            super::pending::retry(live, Some(&group), &item.uid_from);
            if item.kind != group_init::RESPONSE && item.uid_from != live.uid {
                let _work = live.e2ee.work.lock().await;
                send_key(
                    live,
                    &group,
                    &item.uid_from,
                    item.device,
                    group_init::RESPONSE,
                    true,
                )
                .await;
            }
        }
        Err(e) => {
            log::info!("e2ee: cannot read a member's sender key: {e}");
            if let Some(rt) = live.e2ee.realtime() {
                // `ACK_PROCESS_INIT_GROUP_FAILED`: the member re-sends its key.
                let body = serde_json::json!({"groupId": group, "uidTo": item.uid_from,
                    "toDeviceId": item.device, "ts": item.ts.to_string(), "err": -1});
                if let Err(e) = rt
                    .request(cmd::ACK_PROCESS_INIT_GROUP_FAILED, 0, body)
                    .await
                {
                    log::debug!("e2ee: 559 failed: {e}");
                }
            }
        }
    }
}

/// 561 with our sender key for one member device. `force` sends it even when the device
/// already has it.
async fn send_key<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    uid: &str,
    device: u32,
    kind: i64,
    force: bool,
) -> bool {
    let Some(rt) = live.e2ee.realtime() else {
        return false;
    };
    let member = member_device(uid, device);
    let envelope = {
        let mut store = live.e2ee.store();
        if !force && store.is_distributed(group, &member) {
            return true;
        }
        let dist = store.own_distribution(&mut OsRng, group, &live.uid, device::PC);
        let env = store.encrypt(&Address::new(uid, device), &dist);
        if !live.e2ee.save(&store) {
            return false;
        }
        match env {
            Ok(e) => e.envelope,
            Err(e) => {
                log::info!("e2ee: no session to send a sender key over: {e}");
                return false;
            }
        }
    };
    let body = protocol::init_group_body(kind, uid, device, &envelope, map::now().millis(), group);
    match rt.request(cmd::INIT_SESSION_GROUP, 0, body).await {
        Ok(a) if a["data"]["err"].as_i64().unwrap_or(0) == 0 => {
            let mut store = live.e2ee.store();
            store.mark_distributed(group, member);
            live.e2ee.save(&store);
            true
        }
        Ok(a) => {
            log::info!("e2ee: a sender key was refused ({})", a["data"]["err"]);
            false
        }
        Err(e) => {
            log::info!("e2ee: sending a sender key failed: {e}");
            false
        }
    }
}

/// A group text: encrypted with our sender key when the group is E2EE (its members' devices
/// get the key first), else the plain group send.
pub(in crate::real) async fn send_text<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    group: String,
    local_id: LocalId,
    text: String,
) {
    if !live.e2ee.store().is_group(&group) {
        if super::trust::refused_plain(&live, &conv, local_id) {
            return;
        }
        return crate::real::send_group_text(live, conv, group, local_id, text).await;
    }
    let client_id = i64::try_from(local_id.0).unwrap_or(i64::MAX);
    let event = match send_encrypted(&live, &group, client_id, &text).await {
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

pub(in crate::real) async fn send_encrypted<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    client_id: i64,
    text: &str,
) -> Result<MsgId, String> {
    let to = crate::real::map::conv_id(zalo_realtime::ThreadKind::Group, group);
    live.outbox.may_send(&to).map_err(str::to_owned)?;
    let mut build = |enc: &mut Enc<'_>| outgoing::group_text(enc, text, None, group, client_id);
    let id = send_entry(live, group, E2eeKind::Sms, client_id, &mut build).await?;
    super::sent::text(live, &dest(group), &id, client_id, text);
    Ok(id)
}

fn dest(group: &str) -> zalo_client::api::upload::Dest {
    zalo_client::api::upload::Dest {
        group: true,
        id: group.to_owned(),
    }
}

/// Encrypts one field with our sender key.
pub(in crate::real) type Enc<'a> = dyn FnMut(&[u8]) -> zalo_e2ee::Result<String> + 'a;

/// A sticker to an encrypted group.
pub(in crate::real) async fn send_sticker<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    client_id: i64,
    (id, cate_id, kind): (i64, i64, i64),
) -> Result<MsgId, String> {
    let mut build =
        |enc: &mut Enc<'_>| outgoing::group_sticker(enc, id, cate_id, kind, group, client_id);
    let sent_id = send_entry(live, group, E2eeKind::Sticker, client_id, &mut build).await?;
    super::sent::sticker(live, &dest(group), &sent_id, client_id, (id, cate_id, kind));
    Ok(sent_id)
}

/// A text with styles, mentions and/or a quoted message to an encrypted group. The people named
/// (mentions and the quoted owner) go as encrypted global ids (`/api/gid/encrypt`).
pub(in crate::real) async fn send_rich<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    client_id: i64,
    text: &str,
    styles: Option<&str>,
    mentions: &[MentionWire],
    quote: Option<(String, QuoteFields)>,
) -> Result<MsgId, String> {
    let mut users: Vec<String> = mentions.iter().map(|m| m.uid.clone()).collect();
    users.extend(quote.as_ref().map(|(owner, _)| owner.clone()));
    let ids = if users.is_empty() {
        std::collections::HashMap::new()
    } else {
        let call = EncryptUserIds { user_ids: users };
        let answer = live.api.call_api(&call, &live.codec).await.map_err(|e| {
            live.outbox
                .note(u64::try_from(client_id).unwrap_or_default(), &e);
            format!("cannot look up who is named: {e}")
        })?;
        id_map(&answer)
    };
    let global = |uid: &str| {
        ids.get(uid)
            .cloned()
            // `@All` is not a person: its id stays as it is.
            .or_else(|| (uid == "-1").then(|| uid.to_owned()))
            .ok_or("the server gave no global id for a person named in the message")
    };
    let mut named = Vec::with_capacity(mentions.len());
    for m in mentions {
        named.push(GroupMention {
            pos: m.pos,
            len: m.len,
            kind: m.kind,
            global_id: global(&m.uid)?,
        });
    }
    let quote = match quote {
        Some((owner, mut q)) => {
            q.owner_global_id = global(&owner)?;
            Some(q)
        }
        None => None,
    };
    let kind = match (&quote, named.is_empty()) {
        (Some(_), _) => E2eeKind::Quote,
        (None, false) => E2eeKind::Mention,
        (None, true) => E2eeKind::Sms,
    };
    let mut build = |enc: &mut Enc<'_>| match &quote {
        Some(q) => outgoing::group_quote(enc, text, styles, q, &named, group, client_id),
        None if !named.is_empty() => {
            outgoing::group_mention(enc, text, styles, &named, group, client_id)
        }
        None => outgoing::group_text(enc, text, styles, group, client_id),
    };
    let id = send_entry(live, group, kind, client_id, &mut build).await?;
    super::sent::text(live, &dest(group), &id, client_id, text);
    Ok(id)
}

/// Gives every member device our sender key, then posts the entry `build` makes to
/// `/api/e2ee/pc/group/<kind>`. Returns the server's message id.
pub(super) async fn send_entry<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    kind: E2eeKind,
    client_id: i64,
    build: &mut (dyn FnMut(&mut Enc<'_>) -> zalo_e2ee::Result<Entry> + Send),
) -> Result<MsgId, String> {
    let id = u64::try_from(client_id).unwrap_or_default();
    let unsent = |why: String| {
        live.outbox.note_unsent(id);
        why
    };
    if live.e2ee.busy() {
        return Err(unsent(super::trust::STATE_UNKNOWN.to_owned()));
    }
    if let E2eeStatus::NotReady(why) = live.e2ee.status() {
        return Err(unsent(why));
    }
    if !registered(live) {
        return Err(unsent(super::NOT_SET_UP.to_owned()));
    }
    let _work = live.e2ee.work.lock().await;
    let rt = live
        .e2ee
        .realtime()
        .ok_or(zalor_ui::i18n::t("err.e2ee_offline"))?;
    let members = members(live, group).await.map_err(unsent)?;
    // Every member device (and our other devices) gets our key before the first message.
    let mut targets = Vec::new();
    for uid in &members {
        let devices = if *uid == live.uid {
            ensure_sessions(live, &rt, uid).await
        } else {
            ensure_member_sessions(live, &rt, uid).await
        };
        match devices {
            Ok(ds) => targets.extend(ds.into_iter().map(|d| (uid.clone(), d))),
            Err(why) => log::info!("e2ee: a member has no E2EE device yet: {why}"),
        }
    }
    // Keys that changed, among all the members: one notice.
    super::trust::deliver(live, Some(&group_conv(group)), &members);
    for (uid, d) in &targets {
        let init = if live.e2ee.store().has_sender_key(group, uid, *d) {
            group_init::RESPONSE
        } else {
            group_init::REINIT
        };
        send_key(live, group, uid, *d, init, false).await;
    }
    // `unsent` tells the queue, whose lock is never taken with the store held.
    let written = {
        let mut store = live.e2ee.store();
        let uid = live.uid.clone();
        let mut enc = |p: &[u8]| store.group_encrypt(&mut OsRng, group, &uid, device::PC, p);
        build(&mut enc).map(|e| (e, live.e2ee.save(&store)))
    };
    let (mut entry, saved) = written.map_err(|e| unsent(format!("cannot encrypt: {e}")))?;
    if !saved {
        return Err(unsent(zalor_ui::i18n::t("e2ee.setup_storage").to_owned()));
    }
    entry.set_ttl(live.ttl_of(ThreadKind::Group, group));
    let call = SendE2eeGroup {
        kind,
        entry_json: entry.to_json(),
    };
    let req = call.request().map_err(|e| unsent(e.to_string()))?;
    let data = live.api.call(&req, &live.codec).await.map_err(|e| {
        live.outbox.note(id, &e);
        e.to_string()
    })?;
    sent_msg_id(&data)
        .map(|id| MsgId::new(id.as_str()))
        .inspect(|id| live.e2ee.note_sent(id, client_id))
        .ok_or_else(|| zalor_ui::i18n::t("err.no_message_id").to_owned())
}

/// The group's member uids (`getmg-v2`).
async fn members<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
) -> Result<Vec<String>, String> {
    let info = live
        .api
        .call_api(&GetGroupInfo::all([group]), &live.codec)
        .await
        .map_err(|e| format!("cannot load the group's members: {e}"))?;
    let info = info
        .grid_info_map
        .get(group)
        .ok_or("the group is not in getmg-v2's answer")?;
    let mut uids: Vec<String> = info
        .mem_ver_list
        .iter()
        .filter_map(|e| e.split('_').next())
        .filter(|u| !u.is_empty())
        .map(str::to_owned)
        .collect();
    if uids.is_empty() {
        uids = info
            .member_ids
            .iter()
            .map(|u| u.as_str().to_owned())
            .collect();
    }
    if !uids.contains(&live.uid) {
        uids.push(live.uid.clone());
    }
    Ok(uids)
}

/// Group administration changed who is in a group: a removal, a block, leaving or disbanding
/// done here (`real::group_admin`'s commands) or seen in a realtime 601 `group` control. In an
/// E2EE group, who is gone loses our current sender key (a new one is made for the next send);
/// when the account itself is gone the group is forgotten.
pub(in crate::real) fn on_admin_event<T: Transport + 'static>(live: &Live<T>, event: &AdminEvent) {
    let (conv, gone): (&ConvId, Vec<String>) = match event {
        AdminEvent::MembersRemoved { conv, users, .. } => {
            (conv, users.iter().map(|u| u.as_str().to_owned()).collect())
        }
        AdminEvent::Left { conv } | AdminEvent::Disbanded { conv } => {
            (conv, vec![live.uid.clone()])
        }
        _ => return,
    };
    let Some((ThreadKind::Group, group)) = map::parse_conv(conv) else {
        return;
    };
    member_left(live, group, &gone);
}

/// Members `gone` left `group` (see [`on_admin_event`]).
pub(in crate::real) fn member_left<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
    gone: &[String],
) {
    let me_gone = gone.contains(&live.uid);
    {
        let mut store = live.e2ee.store();
        if !store.is_group(group) || gone.is_empty() {
            return;
        }
        if me_gone {
            store.forget_group(group);
        } else {
            for uid in gone {
                store.remove_group_member(group, uid);
            }
            store.reset_own_sender_key(group, &live.uid, device::PC);
        }
        live.e2ee.save(&store);
    }
    log::info!("e2ee: members left an encrypted group; its sender key is replaced");
    if me_gone {
        live.emit(ClientEvent::E2eeStatus {
            conv: group_conv(group),
            status: None,
        });
    }
}

/// 582 `DOWNGRADE_E2EE_GROUP` (or our leaving): the group is no longer E2EE.
pub(super) fn downgraded<T: Transport + 'static>(live: &Live<T>, group: &str) {
    {
        let mut store = live.e2ee.store();
        if !store.is_group(group) {
            return;
        }
        store.forget_group(group);
        // Under the same lock: no send may find the group plain and not held.
        store.trust.set_off(group_conv(group).as_str());
        live.e2ee.save(&store);
    }
    live.emit(ClientEvent::E2eeStatus {
        conv: group_conv(group),
        status: None,
    });
    super::trust::announce_off(live, &group_conv(group));
}

/// A device changed its keys (548): the sender keys it gave us are void.
pub(super) fn forget_sender(store: &mut E2eeStore, uid: &str, device: u32) {
    store.forget_sender_device(uid, device);
}
