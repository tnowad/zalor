//! Disappearing messages on the real client (`zalor_model::vanish`).
//!
//! | What | Zalo call |
//! |---|---|
//! | `Load` (after the chat list) | `GET conv/autodelete/getConvers` |
//! | `Set` | `POST conv/autodelete/updateConvers` |
//! | a change on another device or by the other side | `conv_settings` control, `act` `update_ttl` |
//!
//! Both calls are unverified (shapes from the PC bundle, `zalo_client::api::vanish`). This
//! module also remembers each conversation's ttl so the send paths can put it in `ttl`
//! ([`Live::ttl_of`]), and drops expired messages from the synced history.
//!
//! The ttl of a message that arrives (`GroupMsg.ttl`) is noted by [`note`] when the message is
//! mapped, and told to the model in front of the message that carries it ([`announce`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;
use zalo_client::Error;
use zalo_client::Transport;
use zalo_client::api::GroupMsg;
use zalo_client::api::vanish::{
    ERR_PEER_VERSION, GetAutoDeleteConvers, UpdateAutoDeleteConvers, parse_ttl_control,
};
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::{
    ClientEvent, ConvId, MsgId, Timestamp, TtlChange, UserId, VanishCommand, VanishEvent,
};
use zalor_ui::i18n::{t, tf};

use super::{Live, map};

/// The ttl of each conversation, in milliseconds (absent: none), and whether it can be
/// trusted. A message goes only when [`ensure`] says its chat's time is known: not before the
/// server's list is read, not after the connection was lost until it is read again, and not
/// while a change of that chat is on its way.
#[derive(Default)]
pub(in crate::real) struct Ttls {
    known: Mutex<Known>,
    /// Said when a change of a time ends.
    changed: watch::Sender<()>,
    /// Held while a time is stored and told to the model, so both happen in one order.
    order: Mutex<()>,
}

#[derive(Default)]
struct Known {
    times: HashMap<ConvId, i64>,
    /// Whether the server's list has been read on this connection.
    listed: bool,
    /// Chats whose time was told on its own, and when.
    told: HashMap<ConvId, u64>,
    /// Changes on their way, by chat.
    changing: HashMap<ConvId, usize>,
    /// Orders what was told against the lists asked for.
    step: u64,
    /// When the connection was last lost, and when the newest list that was taken was asked for.
    lost: u64,
    taken: u64,
}

impl Known {
    fn next(&mut self) -> u64 {
        self.step += 1;
        self.step
    }

    fn put(&mut self, conv: ConvId, ttl_ms: i64) {
        if ttl_ms > 0 {
            self.times.insert(conv, ttl_ms);
        } else {
            self.times.remove(&conv);
        }
    }
}

impl Ttls {
    fn lock(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ordered(&self) -> MutexGuard<'_, ()> {
        self.order.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, conv: &ConvId, ttl_ms: i64) {
        let mut known = self.lock();
        let step = known.next();
        known.told.insert(conv.clone(), step);
        known.put(conv.clone(), ttl_ms);
    }

    /// Whether `conv`'s time is known: the server's list has been read, or this conversation's
    /// was told since, and no change of it is on its way.
    fn is_known(&self, conv: &ConvId) -> bool {
        let known = self.lock();
        !known.changing.contains_key(conv) && (known.listed || known.told.contains_key(conv))
    }

    fn is_changing(&self, conv: &ConvId) -> bool {
        self.lock().changing.contains_key(conv)
    }

    /// The connection was lost: what changes elsewhere from now on is not heard. The times are
    /// kept to be shown, but none counts as known.
    pub(in crate::real) fn forget(&self) {
        let mut known = self.lock();
        known.lost = known.next();
        known.listed = false;
        known.told.clear();
    }

    /// Whether [`Self::forget`] was ever called.
    pub(in crate::real) fn was_forgotten(&self) -> bool {
        self.lock().lost > 0
    }

    /// To be taken before the list is asked for, and handed to [`Self::replace`].
    fn asking(&self) -> u64 {
        self.lock().next()
    }

    /// Takes the server's list, which was asked for at `asked`. What was told since is newer
    /// than the list and stays. Returns the times as they are now, or `None` when the list is
    /// too old to be taken.
    fn replace(&self, asked: u64, list: Vec<(ConvId, i64)>) -> Option<Vec<(ConvId, i64)>> {
        let mut known = self.lock();
        if asked < known.lost || asked < known.taken {
            return None;
        }
        known.taken = asked;
        known.listed = true;
        let newer: Vec<(ConvId, i64)> = known
            .told
            .iter()
            .filter(|(_, at)| **at > asked)
            .map(|(c, _)| (c.clone(), known.times.get(c).copied().unwrap_or(0)))
            .collect();
        known.times = list.into_iter().filter(|(_, t)| *t > 0).collect();
        for (conv, ttl) in newer {
            known.put(conv, ttl);
        }
        Some(known.times.iter().map(|(c, t)| (c.clone(), *t)).collect())
    }

    fn begin_change(&self, conv: &ConvId) {
        *self.lock().changing.entry(conv.clone()).or_default() += 1;
    }

    fn end_change(&self, conv: &ConvId) {
        let mut known = self.lock();
        if let Some(n) = known.changing.get_mut(conv) {
            *n -= 1;
            if *n == 0 {
                known.changing.remove(conv);
            }
        }
        drop(known);
        self.changed.send_replace(());
    }

    fn get(&self, conv: &ConvId) -> i64 {
        self.lock().times.get(conv).copied().unwrap_or(0)
    }
}

/// Waits for what is on its way and reads the list if need be. Returns whether the time of
/// `conv` is now known: a message must not go when it is not.
pub(in crate::real) async fn ensure<T: Transport + 'static>(live: &Live<T>, conv: &ConvId) -> bool {
    let mut changes = live.vanish.changed.subscribe();
    loop {
        if live.vanish.is_changing(conv) {
            if changes.changed().await.is_err() {
                return false;
            }
            continue;
        }
        if live.vanish.is_known(conv) {
            return true;
        }
        read(live).await;
        if !live.vanish.is_changing(conv) {
            return live.vanish.is_known(conv);
        }
    }
}

impl<T: Transport + 'static> Live<T> {
    /// The `ttl` to send with a message to `thread` (0 when the conversation has none).
    pub(in crate::real) fn ttl_of(&self, kind: ThreadKind, thread: &str) -> i64 {
        self.vanish.get(&map::conv_id(kind, thread))
    }

    /// [`Self::ttl_of`] for an upload's destination.
    pub(in crate::real) fn ttl_of_dest(&self, dest: &zalo_client::api::upload::Dest) -> i64 {
        let kind = if dest.group {
            ThreadKind::Group
        } else {
            ThreadKind::User
        };
        self.ttl_of(kind, &dest.id)
    }
}

/// Message ids mapped since the last emit, with their ttl: [`map::incoming`] has no way to
/// hand it to the model, so it is told in front of the message ([`announce`]).
static NOTED: Mutex<Vec<(MsgId, i64)>> = Mutex::new(Vec::new());
/// More than any burst of history; older entries are dropped first.
const NOTED_MAX: usize = 4096;

/// Notes the ttl of a wire message (called by [`map::incoming_named`]).
pub(in crate::real) fn note(m: &GroupMsg) {
    if m.ttl <= 0 {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    if noted.len() >= NOTED_MAX {
        noted.drain(..NOTED_MAX / 2);
    }
    noted.push((MsgId::new(m.msg_id.as_str()), m.ttl));
}

/// The ttl event to send in front of `event`, when it carries messages with one.
pub(in crate::real) fn announce(event: &ClientEvent) -> Option<ClientEvent> {
    let ids: Vec<&MsgId> = match event {
        ClientEvent::MessageReceived { message, .. } => vec![&message.server_id],
        ClientEvent::HistoryLoaded { messages, .. } => {
            messages.iter().map(|m| &m.server_id).collect()
        }
        _ => return None,
    };
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    if noted.is_empty() {
        return None;
    }
    let mut found = Vec::new();
    noted.retain(|(id, ttl)| {
        if ids.contains(&id) {
            found.push((id.clone(), *ttl));
            false
        } else {
            true
        }
    });
    (!found.is_empty()).then_some(ClientEvent::Vanish(VanishEvent::MessageTtls(found)))
}

/// Reads the conversations that have a ttl.
async fn read<T: Transport + 'static>(live: &Live<T>) {
    let asked = live.vanish.asking();
    match live.api.call_api(&GetAutoDeleteConvers, &live.codec).await {
        Ok(list) => {
            let list: Vec<(ConvId, i64)> = list
                .convers
                .iter()
                .filter(|c| c.ttl > 0)
                .map(|c| {
                    let kind = if c.is_group {
                        ThreadKind::Group
                    } else {
                        ThreadKind::User
                    };
                    (map::conv_id(kind, c.dest_id.as_str()), c.ttl)
                })
                .collect();
            let _order = live.vanish.ordered();
            if let Some(list) = live.vanish.replace(asked, list) {
                live.emit(ClientEvent::Vanish(VanishEvent::Loaded(list)));
            }
        }
        Err(e) => log::warn!("cannot read the disappearing-message times: {e}"),
    }
}

/// [`read`], then drops what has disappeared from the synced history.
pub(in crate::real) async fn load<T: Transport + 'static>(live: &Live<T>) {
    read(live).await;
    prune_stored(live, &[], None).await;
}

/// Runs one [`VanishCommand`] in its own task.
pub(in crate::real) fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: VanishCommand) {
    // Marked here and not in the task, so that a message sent right after the change waits.
    let change = match &command {
        VanishCommand::Set { conv, .. } => Some(Change::begin(live.clone(), conv.clone())),
        _ => None,
    };
    tokio::spawn(async move {
        match command {
            VanishCommand::Load => load(&live).await,
            VanishCommand::LoadSharing => super::conv_notices::load_block_sharing(&live).await,
            VanishCommand::Set { conv, ttl_ms } => set(&live, conv, ttl_ms).await,
            VanishCommand::Purge { conv, ids } => prune_stored(&live, &ids, Some(&conv)).await,
        }
        drop(change);
    });
}

/// A change of a chat's time on its way; dropped when it is settled.
struct Change<T: Transport + 'static>(Arc<Live<T>>, ConvId);

impl<T: Transport + 'static> Change<T> {
    fn begin(live: Arc<Live<T>>, conv: ConvId) -> Self {
        live.vanish.begin_change(&conv);
        Self(live, conv)
    }
}

impl<T: Transport + 'static> Drop for Change<T> {
    fn drop(&mut self) {
        self.0.vanish.end_change(&self.1);
    }
}

async fn set<T: Transport + 'static>(live: &Live<T>, conv: ConvId, ttl_ms: i64) {
    let Some((kind, thread)) = map::parse_conv(&conv) else {
        return;
    };
    let call = UpdateAutoDeleteConvers {
        thread_id: thread.to_owned(),
        group: kind == ThreadKind::Group,
        ttl_ms,
    };
    match live.api.call_api_raw(&call, &live.codec).await {
        Ok(_) => {
            let _order = live.vanish.ordered();
            live.vanish.set(&conv, ttl_ms);
            // The server also pushes the change to this account's devices; the model shows one
            // line for both (`State::ttl_changed`).
            live.emit(ClientEvent::Vanish(VanishEvent::Changed(TtlChange {
                conv: conv.clone(),
                ttl_ms,
                actor: UserId::new(live.uid.as_str()),
                ts: map::now(),
                sub_act: 0,
                show_line: true,
            })));
        }
        Err(e) => {
            log::warn!("cannot set the disappearing time of {conv}: {e}");
            // Without a refusal the server may have taken it: the times are read again.
            if !matches!(e, Error::Api { .. }) {
                live.vanish.forget();
            }
            let reason = failure_text(live, kind, thread, &e);
            live.emit(ClientEvent::Vanish(VanishEvent::SetFailed { conv, reason }));
        }
    }
}

/// The text of a failed change, as the bundle picks it (`H`): the peer's old version for a person
/// (`error_code` 276), else the server's own message, else `STR_UPDATE_TTL_FAIL`.
fn failure_text<T: Transport + 'static>(
    live: &Live<T>,
    kind: ThreadKind,
    thread: &str,
    e: &Error,
) -> String {
    if let Error::Api { code, message, .. } = e {
        if code.code() == ERR_PEER_VERSION && kind == ThreadKind::User {
            let name = live
                .names()
                .user(thread)
                .map_or_else(|| thread.to_owned(), str::to_owned);
            return tf("vanish.version_not_supported", &[("name", &name)]);
        }
        if !message.is_empty() {
            return message.clone();
        }
    }
    t("vanish.update_failed").to_owned()
}

/// A `conv_settings` control: `update_ttl` (another device, or the other side, changed it).
pub(in crate::real) fn control<T: Transport + 'static>(live: &Arc<Live<T>>, c: &ControlEvent) {
    if c.act == "update_block_sharing" {
        return super::conv_notices::block_sharing(live, c);
    }
    if c.act != "update_ttl" {
        log::debug!("conv_settings control not handled: {}", c.act);
        return;
    }
    let Some(ttl) = parse_ttl_control(&c.data) else {
        log::debug!("an update_ttl control that could not be read");
        return;
    };
    let kind = if ttl.group {
        ThreadKind::Group
    } else {
        ThreadKind::User
    };
    let conv = map::conv_id(kind, &ttl.thread_id);
    let _order = live.vanish.ordered();
    if ttl.sub_act != 1 {
        live.vanish.set(&conv, ttl.ttl_ms);
    }
    let actor = if ttl.from_id.is_empty() {
        ttl.thread_id.as_str()
    } else {
        ttl.from_id.as_str()
    };
    live.emit(ClientEvent::Vanish(VanishEvent::Changed(TtlChange {
        conv,
        ttl_ms: ttl.ttl_ms,
        actor: UserId::new(actor),
        ts: ttl.ts.or(c.ts).map_or_else(map::now, Timestamp),
        sub_act: ttl.sub_act,
        show_line: ttl.show_line,
    })));
}

/// Drops the messages that disappeared from the synced history: `ids` of `conv` (the keys the
/// model removed), and everything whose ttl ran out (the PC filters on every read).
async fn prune_stored<T: Transport + 'static>(
    live: &Live<T>,
    ids: &[MsgId],
    conv: Option<&ConvId>,
) {
    let Some(store) = live.history_store() else {
        return;
    };
    let now = u64::try_from(map::now().millis()).unwrap_or(0);
    let keys: Vec<String> = ids.iter().map(|i| i.as_str().to_owned()).collect();
    let target = conv
        .and_then(|c| map::parse_conv(c))
        .map(|(kind, id)| (kind == ThreadKind::Group, id.to_owned()));
    let fence = live.fence.clone();
    let done = super::blocking(move || {
        fence
            .write(|| match target {
                Some((group, thread)) => store.prune_vanished(group, &thread, &keys, now),
                None => store.prune_all_vanished(now),
            })
            .unwrap_or(Ok(0))
    })
    .await;
    match done {
        Ok(0) => {}
        Ok(n) => log::info!("{n} disappeared messages dropped from the synced history"),
        Err(e) => log::warn!("cannot drop the disappeared messages: {e}"),
    }
}

/// A `Value` as the thread kind flag of a control, for tests.
#[cfg(test)]
fn control_data(thread: &str, group: bool, ttl: i64) -> serde_json::Value {
    serde_json::json!({"threadId": thread, "isGroup": i64::from(group), "ttl": ttl, "fromId": "7"})
}

#[cfg(test)]
mod tests {
    use zalo_client::api::NumStr;

    use super::*;

    #[test]
    fn a_message_with_a_ttl_is_announced_once_in_front_of_its_event() {
        NOTED.lock().unwrap().clear();
        let m = GroupMsg {
            msg_id: NumStr::from("55"),
            ttl: 3_600_000,
            ..GroupMsg::default()
        };
        // Mapping a message notes its ttl (the one without a ttl notes nothing).
        let plain = GroupMsg {
            msg_id: NumStr::from("56"),
            ..GroupMsg::default()
        };
        map::incoming(&plain, "me");
        let incoming = map::incoming(&m, "me");
        let event = ClientEvent::MessageReceived {
            conv: ConvId::new("u:1"),
            message: incoming,
        };
        assert_eq!(
            announce(&event),
            Some(ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(
                MsgId::new("55"),
                3_600_000
            )])))
        );
        assert_eq!(announce(&event), None, "told once");
    }

    #[test]
    fn the_ttl_of_a_control_reads() {
        let data = control_data("5", true, 86_400_000);
        let ttl = parse_ttl_control(&data).unwrap();
        assert_eq!(
            (ttl.thread_id.as_str(), ttl.group, ttl.ttl_ms),
            ("5", true, 86_400_000)
        );
    }

    #[test]
    fn the_conversation_times_are_kept_by_conversation() {
        let ttls = Ttls::default();
        let g = map::conv_id(ThreadKind::Group, "9");
        ttls.set(&g, 5);
        assert_eq!(ttls.get(&g), 5);
        assert_eq!(ttls.get(&map::conv_id(ThreadKind::User, "9")), 0);
        ttls.set(&g, 0);
        assert_eq!(ttls.get(&g), 0);
    }
}
