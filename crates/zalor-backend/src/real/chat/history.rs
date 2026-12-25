//! Loading the chat list and histories, sending text, receipts and names.

use crate::real::{
    Arc, BTreeMap, ClientEvent, ConvId, GroupDelivered, GroupMsg, ListContext, Live, LocalId,
    MAX_HISTORY, MsgId, Profile, RECEIPT_DELAY, SendGroupText, SendText, SubtabSeen, ThreadKind,
    Transport, UnboundedReceiver, UserId, avatar_renew, chat_list, cloud_segments, contacts, e2ee,
    fetch_chat_list_reporting, fetch_group_history, fetch_names, group_avatars, group_cache,
    is_self, local_history, map, merge_synced_rows, presence,
};
use zalo_client::list_cache::ListCache;

pub(in crate::real) fn text_now_for<T: Transport + 'static>(
    live: &Live<T>,
    c: &zalo_realtime::ControlEvent,
) -> Option<String> {
    let names = live.names();
    zalo_client::content::group_event_text_with(
        &c.act,
        &c.data,
        &live.uid,
        |uid| names.user(uid).map(str::to_owned),
        &zalor_ui::system_line::phrase,
    )
}

/// Looks up user names the cache does not have and emits them as profiles.
pub(in crate::real) async fn resolve_users<T: Transport + 'static>(
    live: Arc<Live<T>>,
    uids: Vec<String>,
) {
    let (users, _) = live
        .names()
        .take_missing(uids.iter().map(String::as_str), []);
    look_up_users(&live, &users).await;
}

/// Fetches the mini profiles of `users` (already marked as asked), records their names and
/// account types, and emits the names as profiles.
pub(in crate::real) async fn look_up_users<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    users: &[String],
) {
    if users.is_empty() {
        return;
    }
    match fetch_names(&live.api, &live.codec, users, &[]).await {
        Ok(found) => {
            live.names().insert_fetched(&found);
            {
                let now = u64::try_from(map::now().millis()).unwrap_or(0);
                let mut cache = live.list_cache();
                cache.prune(now);
                for (uid, name) in &found.users {
                    cache.store_mini(
                        uid,
                        zalo_client::list_cache::MiniEntry {
                            name: name.clone(),
                            official: found.official.contains(uid),
                            verified: found.verified.contains(uid),
                            fetched_ms: now,
                        },
                    );
                }
            }
            live.save_list_cache();
            let profiles: Vec<Profile> = found
                .users
                .into_iter()
                .map(|(uid, name)| Profile {
                    user_id: UserId::new(uid),
                    display_name: name,
                    avatar_url: None,
                })
                .collect();
            if !profiles.is_empty() {
                live.emit(ClientEvent::ProfilesLoaded(profiles));
            }
        }
        Err(e) => log::warn!("cannot look up names: {e}"),
    }
}

/// Sends `deliveredv2` for arriving group messages, batched per group after [`RECEIPT_DELAY`].
pub(in crate::real) async fn receipts_loop<T: Transport + 'static>(
    live: Arc<Live<T>>,
    mut rx: UnboundedReceiver<(ThreadKind, GroupMsg)>,
) {
    while let Some(first) = rx.recv().await {
        let mut batch = vec![first];
        let deadline = tokio::time::sleep(RECEIPT_DELAY);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = &mut deadline => break,
                m = rx.recv() => match m {
                    Some(m) => batch.push(m),
                    None => break,
                },
            }
        }
        let mut by_group: BTreeMap<String, Vec<GroupMsg>> = BTreeMap::new();
        let mut direct = Vec::new();
        for (thread, m) in batch {
            if thread == ThreadKind::Group {
                by_group.entry(m.id_to.to_string()).or_default().push(m);
            } else {
                direct.push(m);
            }
        }
        let (encrypted, direct): (Vec<GroupMsg>, Vec<GroupMsg>) =
            direct.into_iter().partition(e2ee::is_e2ee_msg);
        // A backlog arrives all at once: the receipts go in requests of the size and at the
        // pace of Zalo PC, one after another.
        let mut pace = Pace::default();
        for part in direct.chunks(RECEIPT_BATCH) {
            pace.wait().await;
            presence::send_user_delivered(&live, part).await;
        }
        for part in encrypted.chunks(RECEIPT_BATCH) {
            pace.wait().await;
            e2ee::send_delivered(&live, part).await;
        }
        for (grid, msgs) in by_group {
            for part in msgs.chunks(RECEIPT_BATCH) {
                pace.wait().await;
                let call = GroupDelivered::delivered(&grid, part);
                if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
                    log::warn!("delivery receipt for group {grid} failed: {e}");
                }
            }
        }
    }
}

/// The most messages in one delivery receipt (PC `sendDelivered`: `splice(0, 50)`).
const RECEIPT_BATCH: usize = 50;
/// The pause between two receipt requests (PC `ack_seen.queue_delay`, 150 ms).
const RECEIPT_GAP: std::time::Duration = std::time::Duration::from_millis(150);

/// Waits [`RECEIPT_GAP`] before every request but the first.
#[derive(Default)]
struct Pace(bool);

impl Pace {
    async fn wait(&mut self) {
        if std::mem::replace(&mut self.0, true) {
            tokio::time::sleep(RECEIPT_GAP).await;
        }
    }
}

/// The kept list a load starts from. With a group taken as left, the server is asked for the
/// groups again.
fn kept_list<T: Transport + 'static>(live: &Live<T>) -> ListCache {
    let mut prior = live.list_cache().clone();
    if live.outbox.has_left() {
        prior.groups_listed_ms = 0;
    }
    prior
}

/// Only a list the server just gave says where the account is.
fn heard_groups<T: Transport + 'static>(
    live: &Live<T>,
    cache: &ListCache,
    now: u64,
    asked: std::time::Instant,
) {
    if cache.groups_listed_ms == now {
        live.outbox
            .member_of(cache.group_ids.keys().map(String::as_str), asked);
    }
}

/// The chat list as the PC client builds it (`compose::ChatList::finish`): conversations with
/// activity (`get-last-msgs` and the synced store), "My Documents", pins, hidden chats, the
/// "Other" tab and strangers.
#[expect(
    clippy::too_many_lines,
    reason = "one load, from the request to the rows"
)]
pub(in crate::real) async fn load_conversations<T: Transport + 'static>(live: Arc<Live<T>>) {
    let now = u64::try_from(map::now().millis()).unwrap_or(0);
    let prior = kept_list(&live);
    let hidden = |keys: Option<&_>, raw: &serde_json::Value| {
        chat_list::report_hidden(&live, keys, raw);
        if keys.is_none() {
            chat_list::retry_hidden(&live);
        }
    };
    let asked = std::time::Instant::now();
    let fetched = fetch_chat_list_reporting(&live.api, &live.codec, &prior, now, hidden).await;
    let list = match fetched {
        Ok((list, cache)) => {
            heard_groups(&live, &cache, now, asked);
            *live.list_cache() = cache;
            live.save_list_cache();
            list
        }
        Err(e) => {
            live.emit(ClientEvent::Error {
                message: zalor_ui::i18n::tf("err.chat_list", &[("e", &e.to_string())]),
            });
            return;
        }
    };
    {
        let mut names = live.names();
        names.learn_profiles(&list.friends);
        names.learn_groups(&list.groups);
    }
    live.emit(ClientEvent::ProfilesLoaded(
        list.friends.iter().map(map::profile).collect(),
    ));
    live.emit(ClientEvent::Contacts(
        zalor_model::ContactsEvent::BirthdaysLoaded(contacts::birthdays(&list.friends)),
    ));
    live.emit(ClientEvent::Contacts(
        zalor_model::ContactsEvent::FriendsLoaded(contacts::with_phones(&list.friends)),
    ));
    live.emit(ClientEvent::Contacts(
        zalor_model::ContactsEvent::BusinessFriends(contacts::business(&list.friends)),
    ));
    live.emit(ClientEvent::Contacts(
        zalor_model::ContactsEvent::OwnedGroups(contacts::owned_groups(&list.groups, &live.uid)),
    ));
    live.emit(ClientEvent::LastOnline {
        users: presence::friend_activity(&list.friends),
    });
    live.learn_senders(list.last.group_msgs.iter().chain(&list.last.msgs));
    live.remember(&list.last.group_msgs);
    let mut rows = list.rows(&live.uid);
    let stored = live.stored_conversations().await;
    merge_synced_rows(&mut rows, &stored, &live.uid, &live.names());
    // Non-friends: their names and whether they are official accounts (strangers are the
    // others). Group senders without a name: their names.
    let send2me = live.send2me_id.as_deref();
    let peers = list.non_friend_peers(&rows, send2me);
    let users = {
        let mut names = live.names();
        // Mini profiles read within the last day are not asked for again.
        {
            let cache = live.list_cache();
            for uid in &peers {
                if let Some(m) = cache.mini(uid, now) {
                    names.seed_profiled(uid, &m.name, m.official, m.verified);
                }
            }
        }
        let mut users = names.take_unprofiled(peers.iter().map(String::as_str));
        let senders = rows
            .iter()
            .filter(|r| r.group && !is_self(&r.from_uid, &live.uid))
            .map(|r| r.from_uid.as_str());
        users.extend(names.take_missing(senders, []).0);
        users
    };
    look_up_users(&live, &users).await;
    let rows = list.finish(
        rows,
        &ListContext {
            self_uid: &live.uid,
            send2me_id: send2me,
            names: &live.names(),
        },
    );
    log::info!(
        "chat list: {} conversation(s), {} pinned, {} in Other, {} stranger(s)",
        rows.len(),
        rows.iter().filter(|r| r.pin_ts.is_some()).count(),
        rows.iter().filter(|r| r.other_tab).count(),
        rows.iter().filter(|r| r.stranger).count()
    );
    live.emit(ClientEvent::ConversationsLoaded(
        rows.iter().map(map::conversation).collect(),
    ));
    live.emit(group_cache::listed(
        &list.group_ids,
        !list.group_list.is_null(),
    ));
    chat_list::after_load(&live);
    group_avatars::spawn(&live, &list.groups);
    avatar_renew::spawn(&live);
    group_cache::start_timer(&live);
}

/// 1-1 history: the history on this device, which the phone sync's copy goes into, or a notice
/// that points at the sync. The server keeps none.
pub(in crate::real) async fn load_synced_history<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    uid: String,
    before: Option<MsgId>,
    limit: u32,
) {
    if before.is_none() {
        local_history::take_synced(&live, &conv, false, &uid).await;
    }
    let page = local_history::page(&live, &conv, before.as_ref(), limit).await;
    let shown = page.as_ref().map_or(0, |p| p.messages.len());
    log::debug!("history on this device for {conv}: {shown} message(s)");
    match page {
        Some(page) if !page.messages.is_empty() => local_history::show(&live, conv, page),
        _ if before.is_some() => live.emit(ClientEvent::HistoryLoaded {
            conv,
            messages: Vec::new(),
            has_older: false,
        }),
        _ => live.emit(ClientEvent::HistoryUnavailable {
            conv,
            reason: map::ONE_TO_ONE_HISTORY.into(),
        }),
    }
}

/// What this device holds of a group before `before`, when the server gives nothing. Returns
/// whether that was shown.
async fn show_local_group_history<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
    group: &str,
    before: Option<&MsgId>,
    limit: u32,
) -> bool {
    if before.is_none() {
        local_history::take_synced(live, conv, true, group).await;
    }
    match local_history::page(live, conv, before, limit).await {
        Some(page) if !page.messages.is_empty() => {
            log::debug!(
                "history for {conv}: {} stored message(s)",
                page.messages.len()
            );
            local_history::show(live, conv.clone(), page);
            true
        }
        _ => false,
    }
}

pub(in crate::real) async fn load_group_history<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    group: String,
    before: Option<MsgId>,
    limit: u32,
) {
    log::debug!("history request for {conv}: before {before:?}, limit {limit}");
    let page = fetch_group_history(
        &live.api,
        &live.codec,
        &group,
        before.as_ref().map(MsgId::as_str),
        limit.clamp(1, MAX_HISTORY),
    )
    .await;
    match page {
        Ok(page) => {
            log::debug!(
                "history for {conv}: {} message(s), hasMore {}, isFiltered {}",
                page.group_msgs.len(),
                page.has_more,
                page.is_filtered
            );
            if let (true, Some(before)) = (page.group_msgs.is_empty(), &before) {
                live.emit(ClientEvent::HistoryEmptyBefore {
                    conv: conv.clone(),
                    before: before.clone(),
                });
            }
            if page.group_msgs.is_empty()
                && show_local_group_history(&live, &conv, &group, before.as_ref(), limit).await
            {
                // The server hides it, or keeps nothing that old.
                return;
            }
            if page.group_msgs.is_empty() && before.is_none() {
                // Nothing to show and no cursor to page back from: say why instead of an empty
                // log that looks like a bug.
                let reason = if page.is_filtered != 0 {
                    map::GROUP_HISTORY_HIDDEN
                } else {
                    map::GROUP_HISTORY_EMPTY
                };
                live.emit(ClientEvent::HistoryUnavailable {
                    conv,
                    reason: reason.into(),
                });
                return;
            }
            live.learn_senders(&page.group_msgs);
            live.remember(&page.group_msgs);
            live.know(&conv, &page.group_msgs);
            if before.is_none() {
                live.group_call_cards(&group, &page.group_msgs);
            }
            live.emit(cloud_segments::page_event(
                &conv,
                before.as_ref(),
                &page.group_msgs,
                page.has_more != 0,
                map::now(),
            ));
            // Not marked (`docs/re/e2ee.md` §13.1); counted to check the rule later.
            let bare = page
                .group_msgs
                .iter()
                .filter(|m| !e2ee::is_e2ee_msg(m))
                .count();
            if bare > 0 && e2ee::trust::known_encrypted(&live, &conv) {
                log::info!(
                    "e2ee: {bare} message(s) without an encryption marker in an encrypted group's history"
                );
            }
            live.emit(ClientEvent::HistoryLoaded {
                conv: conv.clone(),
                messages: page
                    .group_msgs
                    .iter()
                    .map(|m| live.to_incoming(m))
                    .collect(),
                // An empty page has no oldest message to page back from.
                has_older: page.has_more != 0 && !page.group_msgs.is_empty(),
            });
            live.resolve_notices(&conv, &page.group_msgs);
        }
        Err(e) => {
            log::warn!("history for {conv} failed: {e}");
            if show_local_group_history(&live, &conv, &group, before.as_ref(), limit).await {
                return;
            }
            live.emit(ClientEvent::HistoryUnavailable {
                conv,
                reason: zalor_ui::i18n::tf("err.history", &[("e", &e.to_string())]),
            });
        }
    }
}

pub(in crate::real) async fn send_group_text<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    group: String,
    local_id: LocalId,
    text: String,
) {
    let call = SendGroupText {
        // The model's local ids are millisecond timestamps, the shape of Zalo's clientId.
        client_id: i64::try_from(local_id.0).unwrap_or(i64::MAX),
        ttl: live.ttl_of(ThreadKind::Group, &group),
        ..SendGroupText::new(group, text)
    };
    match live.api.call_api(&call, &live.codec).await {
        Ok(sent) if !sent.msg_id.is_empty() => live.emit(ClientEvent::SendAcked {
            conv,
            local_id,
            server_id: MsgId::new(sent.msg_id.as_str()),
            ts: map::now(),
        }),
        Ok(_) => live.emit(ClientEvent::SendFailed {
            conv,
            local_id,
            reason: zalor_ui::i18n::t("err.no_message_id").to_owned(),
        }),
        Err(e) => {
            live.outbox.note(local_id.0, &e);
            live.emit(ClientEvent::SendFailed {
                conv,
                local_id,
                reason: e.to_string(),
            });
        }
    }
}

/// A 1-1 text: `message/sms` (`SendText`, docs/re/api-verification.md), answered like
/// [`send_group_text`]. A retry (`State::retry_send`) sends the same local id, so the server sees
/// the same `clientId`.
pub(in crate::real) async fn send_user_text<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    peer: String,
    local_id: LocalId,
    text: String,
) {
    let call = SendText {
        client_id: i64::try_from(local_id.0).unwrap_or(i64::MAX),
        ttl: live.ttl_of(ThreadKind::User, &peer),
        ..SendText::new(peer.as_str(), text)
    };
    let event = match live.api.call_api(&call, &live.codec).await {
        Ok(sent) if !sent.msg_id.is_empty() => ClientEvent::SendAcked {
            conv,
            local_id,
            server_id: MsgId::new(sent.msg_id.as_str()),
            ts: map::now(),
        },
        Ok(_) => ClientEvent::SendFailed {
            conv,
            local_id,
            reason: zalor_ui::i18n::t("err.no_message_id").to_owned(),
        },
        Err(e) => {
            live.outbox.note(local_id.0, &e);
            ClientEvent::SendFailed {
                reason: e2ee::on_plain_send_error(&live, &peer, &e),
                conv,
                local_id,
            }
        }
    };
    live.emit(event);
}

/// Read receipt for a group, as the web sent it when a chat was read (catalogue §0, §4.5):
/// `deliveredv2` with `seen` 1 for the message, then `subtab/seen`. `seen` 1 and the meaning of
/// `subtab/seen` are not verified.
pub(in crate::real) async fn mark_group_read<T: Transport + 'static>(
    live: Arc<Live<T>>,
    group: String,
    up_to: MsgId,
) {
    if let Some(m) = live.find_recent(&group, up_to.as_str()) {
        let mut call = GroupDelivered::delivered(&group, &[m]);
        call.msg_infos.seen = 1;
        if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
            log::warn!("read receipt for group {group} failed: {e}");
        }
    }
    if let Err(e) = live
        .api
        .call_api(&SubtabSeen::new(up_to.as_str()), &live.codec)
        .await
    {
        log::warn!("subtab/seen failed: {e}");
    }
}
