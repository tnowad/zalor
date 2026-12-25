//! What the signed-in account's tasks share: caches, names and arriving messages.

use std::cell::Cell;

use super::chat::name_queue;
use super::{
    Arc, ClientEvent, ConvId, GroupMsg, HistoryStore, Live, MsgId, MutexGuard, Names, PoisonError,
    Profile, RECENT_MESSAGES, StoredConversation, SyncPhase, SyncStatus, ThreadKind, Timestamp,
    Transport, UserId, WeakUnboundedSender, autodl, blocking, call, emit_to, group_cards, is_self,
    look_up_users, map, social, text_now_for,
};
use zalo_realtime::ChatMessage;

impl<T: Transport + 'static> Live<T> {
    pub(in crate::real) fn emit(&self, event: ClientEvent) {
        super::vanish::observe(&self.vanish, &event);
        // The synced history outlives the model's copy: what was taken back or deleted must
        // not come back from it, in the app or in an export. Done before the model hears.
        match &event {
            ClientEvent::MessageRecalled { conv, msg } => self.retract_stored(conv, msg, true),
            ClientEvent::MessageDeleted { conv, msg } => self.retract_stored(conv, msg, false),
            _ => {}
        }
        let (events, fence) = (&self.events, &self.fence);
        // A message of ours that arrived is told before the queue lets go of it: told after,
        // the failure of its send's answer could land in between and mark it failed.
        let arrived = matches!(
            event,
            ClientEvent::MessageReceived { .. }
                | ClientEvent::HistoryLoaded { .. }
                | ClientEvent::SendAcked { .. }
        );
        if arrived {
            self.fence.send(|| emit_to(events, event.clone()));
        }
        if self
            .outbox
            .observe(&event, events, fence, &self.attachments)
            && !arrived
        {
            self.fence.send(|| emit_to(&self.events, event));
        }
    }

    fn retract_stored(&self, conv: &ConvId, msg: &MsgId, recalled: bool) {
        let (Some(store), Some((kind, id))) = (self.history_store(), map::parse_conv(conv)) else {
            return;
        };
        let group = kind == ThreadKind::Group;
        if let Some(Err(e)) = self
            .fence
            .write(|| store.retract(group, id, msg.as_str(), recalled))
        {
            log::warn!("cannot take a message out of the synced history: {e}");
        }
    }

    pub(in crate::real) fn list_cache(
        &self,
    ) -> crate::lock_order::Ranked<MutexGuard<'_, zalo_client::list_cache::ListCache>> {
        crate::lock_order::ranked(crate::lock_order::Rank::ListCache, || {
            self.list_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        })
    }

    /// Writes the list cache in the background.
    pub(in crate::real) fn save_list_cache(&self) {
        let Some(root) = self.sync_root.clone() else {
            return;
        };
        let (ticket, cache) = {
            let cache = self.list_cache();
            (self.list_writer.ticket(), cache.clone())
        };
        let (uid, writer) = (self.uid.clone(), self.list_writer.clone());
        drop(tokio::task::spawn_blocking(move || {
            writer.save(&root, &uid, &cache, ticket);
        }));
    }

    pub(in crate::real) fn history_store(&self) -> Option<HistoryStore> {
        self.sync_root
            .as_ref()
            .map(|root| HistoryStore::open(HistoryStore::dir_in(root, &self.uid)))
    }

    /// Every synced conversation (none when there is no store or it cannot be read).
    pub(in crate::real) async fn stored_conversations(&self) -> Vec<StoredConversation> {
        let Some(store) = self.history_store() else {
            return Vec::new();
        };
        let (root, uid) = (self.sync_root.clone(), self.uid.clone());
        blocking(move || {
            if let Some(root) = root {
                crate::real::scrub::at_start(&root, &uid);
            }
            // Those that cannot be read were said at sign-in.
            store.list().map(|listed| listed.conversations)
        })
        .await
        .unwrap_or_else(|e| {
            log::warn!("cannot read the synced history: {e}");
            Vec::new()
        })
    }

    /// Says which drafts a late key has made readable.
    pub(in crate::real) fn drafts_recovered(&self, found: Vec<(ConvId, zalor_model::StoredDraft)>) {
        if !found.is_empty() {
            self.emit(ClientEvent::DraftsRecovered(found));
        }
    }

    pub(in crate::real) fn sync_progress(&self, phase: SyncPhase, text: impl Into<String>) {
        self.emit(ClientEvent::SyncProgress(SyncStatus {
            phase,
            text: text.into(),
        }));
    }

    pub(in crate::real) fn names(&self) -> crate::lock_order::Ranked<MutexGuard<'_, Names>> {
        crate::lock_order::ranked(crate::lock_order::Rank::Names, || {
            self.names.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    pub(in crate::real) fn known(
        &self,
    ) -> crate::lock_order::Ranked<MutexGuard<'_, social::KnownMessages>> {
        crate::lock_order::ranked(crate::lock_order::Rank::Known, || {
            self.known.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    pub(in crate::real) fn social(
        &self,
    ) -> crate::lock_order::Ranked<MutexGuard<'_, social::Social>> {
        crate::lock_order::ranked(crate::lock_order::Rank::Social, || {
            self.social.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    /// Remembers messages of `conv` for reactions and pins.
    pub(in crate::real) fn know<'a>(
        &self,
        conv: &ConvId,
        msgs: impl IntoIterator<Item = &'a GroupMsg>,
    ) {
        let mut known = self.known();
        for m in msgs {
            known.insert(conv, m);
        }
    }

    pub(in crate::real) fn remember<'a>(&self, msgs: impl IntoIterator<Item = &'a GroupMsg>) {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        for m in msgs {
            recent.push_back(m.clone());
            if recent.len() > RECENT_MESSAGES {
                recent.pop_front();
            }
        }
    }

    pub(in crate::real) fn find_recent(&self, group: &str, msg: &str) -> Option<GroupMsg> {
        self.recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .rev()
            .find(|m| m.id_to.as_str() == group && m.msg_id.as_str() == msg)
            .cloned()
    }

    /// The remembered 1-1 messages from `peer` up to `up_to` that no read receipt covered yet,
    /// oldest first. Marks them as covered.
    pub(in crate::real) fn unacked_from(&self, peer: &str, up_to: &str) -> Vec<GroupMsg> {
        let limit = up_to.parse::<u64>().unwrap_or(u64::MAX);
        let mut sent = self
            .seen_sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let done = sent.get(peer).copied().unwrap_or(0);
        let mut msgs: Vec<GroupMsg> = self
            .recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|m| m.uid_from.as_str() == peer)
            .filter(|m| {
                m.msg_id
                    .as_str()
                    .parse::<u64>()
                    .is_ok_and(|id| id > done && id <= limit)
            })
            .cloned()
            .collect();
        msgs.sort_by_key(|m| m.msg_id.as_str().parse::<u64>().unwrap_or(0));
        if let Some(newest) = msgs.last().and_then(|m| m.msg_id.as_str().parse().ok()) {
            sent.insert(peer.to_owned(), newest);
        }
        msgs
    }

    /// Records the senders' `dName`s and emits the new ones as profiles.
    pub(in crate::real) fn learn_senders<'a>(&self, msgs: impl IntoIterator<Item = &'a GroupMsg>) {
        let mut new = Vec::new();
        {
            let mut names = self.names();
            for m in msgs {
                let uid = m.uid_from.as_str();
                if !is_self(uid, &self.uid) && names.insert_user(uid, &m.d_name) {
                    new.push(Profile {
                        user_id: UserId::new(uid),
                        display_name: m.d_name.clone(),
                        avatar_url: None,
                    });
                }
            }
        }
        if !new.is_empty() {
            self.emit(ClientEvent::ProfilesLoaded(new));
        }
    }

    /// A group control event (member joined, group renamed, ...) as a system line in the
    /// group's log. Its id is local (`ev:...`); the model never sends it to the server.
    pub(in crate::real) fn group_event(self: &Arc<Self>, c: &zalo_realtime::ControlEvent) {
        let Some(group) = zalo_client::content::group_event_group(&c.data) else {
            return;
        };
        self.learn_event_names(&c.data);
        let Some(text) = text_now_for(self, c) else {
            log::debug!("group event {} not shown", c.act);
            return;
        };
        let unknown = {
            let names = self.names();
            zalo_client::content::group_event_unknown_users(&c.data, &self.uid, |uid| {
                names.user(uid).map(str::to_owned)
            })
        };
        let ts = c.ts.map_or_else(map::now, Timestamp);
        let id = c
            .action_id
            .clone()
            .unwrap_or_else(|| format!("{}-{}", ts.millis(), c.act));
        let sender = zalo_client::content::group_event_actor(&c.data);
        let conv = map::conv_id(ThreadKind::Group, &group);
        let server_id = MsgId::new(format!("ev:{id}"));
        self.emit(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: zalor_model::IncomingMessage {
                server_id: server_id.clone(),
                local_id: None,
                sender: UserId::new(if sender.is_empty() { &group } else { &sender }),
                ts,
                body: zalor_model::MessageBody::Notice(text.clone()),
                reactions: zalor_model::Reactions::default(),
            },
        });
        if unknown.is_empty() {
            return;
        }
        // Names nobody has yet: ask for them, then rewrite the line.
        let (live, c) = (self.clone(), c.clone());
        tokio::spawn(async move {
            let (users, _) = live
                .names()
                .take_missing(unknown.iter().map(String::as_str), []);
            look_up_users(&live, &users).await;
            if let Some(now) = text_now_for(&live, &c)
                && now != text
            {
                live.emit(ClientEvent::NoticeUpdated {
                    conv,
                    msg: server_id,
                    text: now,
                });
            }
        });
    }

    /// Records the names a group event carries (`updateMembers[].dName`) and emits the new
    /// ones as profiles.
    pub(in crate::real) fn learn_event_names(&self, data: &serde_json::Value) {
        let mut new = Vec::new();
        {
            let mut names = self.names();
            for m in data
                .get("updateMembers")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
            {
                let id = m
                    .get("id")
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned));
                let name = m
                    .get("dName")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                if let Some(id) = id
                    && !is_self(&id, &self.uid)
                    && names.insert_user(&id, name)
                {
                    new.push(Profile {
                        user_id: UserId::new(id),
                        display_name: name.to_owned(),
                        avatar_url: None,
                    });
                }
            }
        }
        if !new.is_empty() {
            self.emit(ClientEvent::ProfilesLoaded(new));
        }
    }

    /// [`map::incoming`] with the names this client knows for system lines.
    pub(in crate::real) fn to_incoming(&self, g: &GroupMsg) -> zalor_model::IncomingMessage {
        let names = self.names();
        map::incoming_named(g, &self.uid, &|uid| names.user(uid).map(str::to_owned))
    }

    /// Looks up the users the system lines among `msgs` mention without a name, then rewrites
    /// the lines (a `NoticeUpdated` each) that now read differently.
    pub(in crate::real) fn resolve_notices(self: &Arc<Self>, conv: &ConvId, msgs: &[GroupMsg]) {
        let pending: Vec<(GroupMsg, zalor_model::IncomingMessage, Vec<String>)> = msgs
            .iter()
            .filter_map(|g| {
                let unnamed = zalo_client::content::notice_unnamed_users(g);
                let names = self.names();
                let unknown: Vec<String> = unnamed
                    .into_iter()
                    .filter(|u| names.user(u).is_none())
                    .collect();
                drop(names);
                (!unknown.is_empty()).then(|| (g.clone(), self.to_incoming(g), unknown))
            })
            .collect();
        if pending.is_empty() {
            return;
        }
        let (live, conv) = (self.clone(), conv.clone());
        tokio::spawn(async move {
            let all: Vec<&str> = pending
                .iter()
                .flat_map(|(_, _, u)| u.iter().map(String::as_str))
                .collect();
            let (users, _) = live.names().take_missing(all, []);
            look_up_users(&live, &users).await;
            for (g, before, _) in pending {
                let now = live.to_incoming(&g);
                if now.body != before.body
                    && let zalor_model::MessageBody::Notice(text) = now.body
                {
                    live.emit(ClientEvent::NoticeUpdated {
                        conv: conv.clone(),
                        msg: before.server_id,
                        text,
                    });
                }
            }
        });
    }

    /// Tells the call task about the group calls the lines of group `group_id` announce.
    pub(in crate::real) fn group_call_cards(&self, group_id: &str, msgs: &[GroupMsg]) {
        let Some(tx) = self.call_task.get().and_then(WeakUnboundedSender::upgrade) else {
            return;
        };
        for input in group_cards::inputs(&self.uid, group_id, msgs, map::now().millis()) {
            let _ = tx.send(call::CallInput::Group(input));
        }
    }

    /// A realtime message that could not be read: the model keeps it aside as it came and
    /// tells the user.
    pub(in crate::real) fn unreadable(&self, m: &ChatMessage) {
        log::warn!("a realtime message could not be read and is set aside");
        self.emit(ClientEvent::MessageUnreadable {
            conv: map::conv_id(m.thread, &m.thread_id),
            msg: MsgId::new(m.msg_id.as_str()),
            // The content beside the item: decrypting replaces only the former.
            raw: serde_json::json!({"item": m.raw, "content": m.content}).to_string(),
        });
    }

    /// A realtime message: model event, sender name, delivery receipt.
    pub(in crate::real) fn message(
        self: &Arc<Self>,
        thread: ThreadKind,
        thread_id: &str,
        g: GroupMsg,
        shown: &Cell<bool>,
    ) {
        let conv = map::conv_id(thread, thread_id);
        log::debug!(
            "realtime message {} ({}, from self: {}) -> conversation {conv}",
            g.msg_id,
            g.msg_type,
            is_self(g.uid_from.as_str(), &self.uid)
        );
        self.learn_senders([&g]);
        self.know(&conv, [&g]);
        if thread == ThreadKind::Group {
            self.group_call_cards(thread_id, std::slice::from_ref(&g));
        }
        let uid = g.uid_from.to_string();
        if !is_self(&uid, &self.uid) {
            name_queue::want(self, &uid);
        }
        let message = self.to_incoming(&g);
        // A disappearing message that ran out while it waited (the queue is pulled again after
        // a restart, or the app was off) is not news, and would be swept at once.
        let gone = zalor_model::vanish::expired(g.ttl, message.ts, map::now().millis());
        if !gone && !is_self(g.uid_from.as_str(), &self.uid) {
            autodl::consider(self, thread, thread_id, &message.body);
        }
        if !gone {
            self.emit(ClientEvent::MessageReceived {
                conv: conv.clone(),
                message,
            });
        }
        shown.set(true);
        self.resolve_notices(&conv, std::slice::from_ref(&g));
        if thread == ThreadKind::Group || !is_self(g.uid_from.as_str(), &self.uid) {
            self.remember([&g]);
            let _ = self.receipts.send((thread, g));
        }
    }
}
