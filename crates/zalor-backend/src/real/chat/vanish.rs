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

use std::sync::{Arc, Mutex, PoisonError};

use zalo_client::Error;
use zalo_client::Transport;
use zalo_client::api::GroupMsg;
use zalo_client::api::vanish::{
    ERR_PEER_VERSION, GetAutoDeleteConvers, UpdateAutoDeleteConvers, parse_ttl_control,
};
use zalo_client::http::TransportError;
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::{
    ClientEvent, ConvId, MsgId, Timestamp, TtlChange, UserId, VanishCommand, VanishEvent,
};
use zalor_ui::i18n::{t, tf};

use super::{Live, map};

mod times;

pub use times::Waits;
pub(in crate::real) use times::{Time, Ttls, ensure, poll, start, wait};

tokio::task_local! {
    /// The time the user chose for the message being sent ([`with_time`]).
    static CHOSEN: i64;
}

/// Runs a send with the disappearing time the user chose for it.
pub(in crate::real) async fn with_time<F: std::future::Future>(ttl_ms: i64, send: F) -> F::Output {
    CHOSEN.scope(ttl_ms, send).await
}

impl<T: Transport + 'static> Live<T> {
    /// The `ttl` to send with a message to `thread` (0 when the conversation has none).
    pub(in crate::real) fn ttl_of(&self, kind: ThreadKind, thread: &str) -> i64 {
        CHOSEN
            .try_with(|t| *t)
            .unwrap_or_else(|_| self.vanish.get(&map::conv_id(kind, thread)))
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

/// Notes, for [`times`], whether the newest texts of an arriving event disappear.
pub(in crate::real) fn observe(ttls: &Ttls, event: &ClientEvent) {
    let time_of = |id: &MsgId| {
        let noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
        noted.iter().rev().find(|(i, _)| i == id).map(|n| n.1)
    };
    match event {
        ClientEvent::MessageReceived { conv, message } => {
            let ttl = time_of(&message.server_id).unwrap_or(0);
            ttls.observe(conv, message.ts.millis(), &message.body, ttl);
        }
        // History may come without its times: only one that has one says something.
        ClientEvent::HistoryLoaded { conv, messages, .. } => {
            for message in messages {
                if let Some(ttl) = time_of(&message.server_id) {
                    ttls.observe(conv, message.ts.millis(), &message.body, ttl);
                }
            }
        }
        _ => {}
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    Taken,
    /// Asked before something newer: not taken.
    Stale,
    Failed,
}

/// Reads the conversations that have a ttl. Only [`times::start`]'s task does.
async fn read<T: Transport + 'static>(live: &Live<T>) -> Read {
    let asked = live.vanish.asking();
    let call = live.api.call_api(&GetAutoDeleteConvers, &live.codec);
    let list = match tokio::time::timeout(live.vanish.waits.bound, call).await {
        Ok(Ok(list)) => list,
        Ok(Err(e)) => {
            log::warn!("cannot read the disappearing-message times: {e}");
            return Read::Failed;
        }
        Err(_) => {
            log::warn!("cannot read the disappearing-message times: no answer");
            return Read::Failed;
        }
    };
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
    let Some(list) = live.vanish.replace(asked, list) else {
        return Read::Stale;
    };
    live.emit(ClientEvent::Vanish(VanishEvent::Loaded(list)));
    Read::Taken
}

/// Has the list read, then drops what has disappeared from the synced history.
pub(in crate::real) async fn load<T: Transport + 'static>(live: &Live<T>) {
    times::refresh(live).await;
    prune_stored(live, &[], None).await;
}

/// Runs one [`VanishCommand`] in its own task.
pub(in crate::real) fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: VanishCommand) {
    // Marked here and not in the task, so that a message sent right after the change waits.
    let change = match &command {
        VanishCommand::Set { conv, ttl_ms } => {
            Some(Change::begin(live.clone(), conv.clone(), *ttl_ms))
        }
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
    fn begin(live: Arc<Live<T>>, conv: ConvId, ttl_ms: i64) -> Self {
        live.vanish.begin_change(&conv, ttl_ms);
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
    let request = live.api.call_api_raw(&call, &live.codec);
    let answer = tokio::time::timeout(live.vanish.waits.bound, request)
        .await
        .unwrap_or(Err(Error::Transport(TransportError::Timeout)));
    match answer {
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
            // Without a refusal the server may have taken it.
            if !matches!(e, Error::Api { .. }) {
                live.vanish.doubt(&conv, ttl_ms);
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
        // Ids of its own, and nothing cleared: other tests of this process use the notes too.
        let m = GroupMsg {
            msg_id: NumStr::from("990055"),
            ttl: 3_600_000,
            ..GroupMsg::default()
        };
        // Mapping a message notes its ttl (the one without a ttl notes nothing).
        let plain = GroupMsg {
            msg_id: NumStr::from("990056"),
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
                MsgId::new("990055"),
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
