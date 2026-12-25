//! Realtime events.

use std::cell::Cell;
use std::panic::AssertUnwindSafe;

use zalo_realtime::ChatMessage;
use zalor_model::{LocalId, Timestamp};

use crate::real::session::delivery;
use crate::real::{
    Arc, ClientEvent, Live, MsgId, Platform, RealtimeEvent, Runner, Sync2Control, Transport,
    attach, call, chat_list, cloud_segments, contacts, e2ee, group_admin, group_cache,
    group_create, group_tools, map, pin_event, presence, remote_delete, social, sync2, vanish,
    voice_text,
};

impl<P: Platform> Runner<P> {
    /// Routes the sync controls to the running sync and keeps a login `temp_key`. Returns
    /// whether `event` was one of those.
    pub(in crate::real) fn sync_event(&mut self, event: &RealtimeEvent, imei: &str) -> bool {
        if let Some(control) = sync2::sync_control(event) {
            let what = match &control {
                Sync2Control::Status(s) => format!("transfer_status {:?}", s.status),
                Sync2Control::UploadBatch(b) => {
                    format!("upload_batch idx {:?} err {}", b.idx, b.err)
                }
                Sync2Control::Error(b) => format!("transfer_error idx {:?} err {}", b.idx, b.err),
                _ => "other".to_owned(),
            };
            match &self.sync_controls {
                Some(tx) if tx.send(control).is_ok() => log::debug!("sync control: {what}"),
                _ => log::debug!("sync control with no sync running: {what}"),
            }
            return true;
        }
        if let Some(key) = sync2::temp_key(event, imei, map::now().millis()) {
            log::info!("a one-time sync key arrived (the phone offered to sync messages)");
            self.temp_key = Some(key);
            return true;
        }
        false
    }

    /// A chat message off the socket: decrypted, parsed and shown. A panic on the way would
    /// stop the backend, and again at every start when the queue sends the message again: it is
    /// caught, and a message that was not shown yet is set aside as it came.
    fn chat_message(live: &Arc<Live<P::Transport>>, mut m: Box<ChatMessage>) {
        let shown = Cell::new(false);
        let handled = zalo_redact::catching(AssertUnwindSafe(|| {
            if remote_delete::is_delete(&m) {
                for event in remote_delete::events_for(live, &m) {
                    live.emit(event);
                }
                return;
            }
            let Some(plain) = e2ee::incoming(live, &mut m) else {
                Self::sent_after_all(live, &m);
                return;
            };
            #[cfg(test)]
            assert!(
                m.text() != Some(zalor_model::PANIC_SEAM),
                "the panic a test asked for"
            );
            if plain {
                // Before the message, so that it and its notification show the mark.
                live.emit(ClientEvent::Unencrypted {
                    msgs: vec![MsgId::new(m.msg_id.as_str())],
                });
            }
            group_tools::on_message(live, &m);
            let g = map::group_msg(&m);
            live.message(m.thread, &m.thread_id, g, &shown);
        }));
        if handled.is_err() && !shown.get() {
            live.unreadable(&m);
        }
    }

    /// A message of ours that is not shown (what this computer sends encrypted comes back to
    /// it unreadable) still says that its send arrived, also when the answer to it was lost.
    fn sent_after_all(live: &Live<P::Transport>, m: &ChatMessage) {
        if !m.is_self {
            return;
        }
        let conv = map::conv_id(m.thread, &m.thread_id);
        let id = m.cli_msg_id.parse().ok().map(LocalId);
        let Some(local_id) = id.filter(|&id| live.outbox.holds(&conv, id)) else {
            return;
        };
        // Its own time: it may come long after it was sent, with what was missed.
        let ts = map::group_msg(m).ts_ms();
        let ts = ts.and_then(|t| i64::try_from(t).ok());
        live.emit(ClientEvent::SendAcked {
            conv,
            local_id,
            server_id: MsgId::new(m.msg_id.as_str()),
            ts: ts.map_or_else(map::now, Timestamp),
        });
    }

    /// Handles one event off the socket. A panic costs that event, never the backend, which
    /// would die again at every start when the queue sends it again. A chat message is set
    /// aside instead ([`Self::chat_message`]).
    pub(in crate::real) fn realtime_event(&mut self, event: RealtimeEvent) {
        let name = short_name(&event);
        if zalo_redact::catching(AssertUnwindSafe(|| self.handle_event(event))).is_err() {
            log::warn!("a realtime event could not be handled: {name}");
        }
    }

    #[allow(clippy::too_many_lines)] // one flow, step by step
    fn handle_event(&mut self, event: RealtimeEvent) {
        let Some(live) = self.live.clone() else {
            return;
        };
        if matches!(event, RealtimeEvent::Connected { .. }) {
            e2ee::connected(&live, self.realtime.clone());
        }
        if self.connection_event(&event) || self.sync_event(&event, &live.imei) {
            return;
        }
        #[cfg(test)]
        if let RealtimeEvent::Control(c) | RealtimeEvent::Action(c) = &event {
            let asked = c.data.to_string().contains(zalor_model::PANIC_SEAM);
            assert!(!asked, "the panic a test asked for");
        }
        match event {
            RealtimeEvent::Checkpoint(checkpoint) => delivery::mark(&live, checkpoint),
            RealtimeEvent::Message(m) => Self::chat_message(&live, m),
            e @ (RealtimeEvent::Delivered(_)
            | RealtimeEvent::Seen(_)
            | RealtimeEvent::Typing(_)
            | RealtimeEvent::OnlineStatus(_)) => {
                for event in presence::realtime_events(&e, &live.uid, map::now()) {
                    self.emit(event);
                }
            }
            RealtimeEvent::ClearUnread(c) => {
                if let Some(thread) = &c.thread_id {
                    self.emit(ClientEvent::UnreadCleared {
                        conv: map::conv_id(c.thread, thread),
                    });
                }
            }
            RealtimeEvent::Reaction(r) => {
                for event in social::reaction_events(&live, &r) {
                    self.emit(event);
                }
            }
            RealtimeEvent::Undo(u) => match &u.target_msg_id {
                Some(target) if !target.is_empty() && target != "0" => {
                    live.emit(ClientEvent::MessageRecalled {
                        conv: map::conv_id(u.thread, &u.thread_id),
                        msg: MsgId::new(target),
                    });
                }
                _ => log::debug!("a recall without a target message id"),
            },
            RealtimeEvent::Control(c) | RealtimeEvent::Action(c)
                if let Some(change) = pin_event(&c.act_type, &c.act, &c.data) =>
            {
                // A group pin change is also a system line in the log, when it has one.
                if c.act_type == "group" {
                    live.group_event(&c);
                }
                let (events, reload) = social::pin_change(&live, change);
                for event in events {
                    self.emit(event);
                }
                for conv in reload {
                    tokio::spawn(social::load_pins(live.clone(), conv));
                }
            }
            RealtimeEvent::Control(c) if cloud_segments::handles(&c) => {
                self.emit(ClientEvent::CloudSegmentsReset(
                    cloud_segments::reset_conversations(&c.data),
                ));
            }
            RealtimeEvent::Control(c) if chat_list::handles(&c) => chat_list::control(&live, &c),
            RealtimeEvent::Control(c) if c.act_type == "voice2text" => {
                voice_text::control(&live, &c);
            }
            RealtimeEvent::Control(c) if c.act_type == "conv_settings" => {
                vanish::control(&live, &c);
            }
            RealtimeEvent::Control(c) if attach::is_upload_control(&c) => {
                if !live.attachments.control(&c) {
                    log::debug!("an upload control without a file id or url: {}", c.act_type);
                }
            }
            RealtimeEvent::Control(c) if c.act_type == "group" => group_control(&live, &c),
            RealtimeEvent::Control(c) | RealtimeEvent::Action(c) if c.act_type == "voip" => {
                let c = *c;
                if !self.call_input(call::CallInput::Control {
                    act: c.act,
                    data: c.data,
                    ts: c.ts,
                }) {
                    log::info!("a voip control arrived with no call task running");
                }
            }
            RealtimeEvent::Control(c) if contacts::handles(&c) => {
                if c.act_type == "fr" {
                    live.list_cache().invalidate_friends();
                    live.save_list_cache();
                }
                contacts::control(&live, &c);
            }
            RealtimeEvent::Control(c) if group_tools::handles(&c) => {
                group_tools::control(&live, &c);
            }
            RealtimeEvent::E2eeSession(s) => e2ee::session_event(&live, &s),
            RealtimeEvent::Unknown { cmd: 550, json, .. } => e2ee::unsupported(&live, &json),
            RealtimeEvent::FrameError { cmd, error, .. } => {
                log::warn!("realtime frame error (cmd {cmd:?}): {error}");
            }
            other => log::debug!("realtime event not mapped: {}", short_name(&other)),
        }
    }
}

/// A group changed (members, name, settings): its cached info is stale
/// ([`zalo_client::list_cache::ListCache::invalidate_group`]).
pub(in crate::real) fn stale_group<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    c: &zalo_realtime::ControlEvent,
) {
    if let Some(group) = zalo_client::content::group_event_group(&c.data) {
        live.list_cache().invalidate_group(&group);
        live.save_list_cache();
    }
}

/// A `group` control (cmd 601): a new group is listed before its lines (added to it, or created
/// elsewhere); group administration follows it (which also re-keys an E2EE group's sender key
/// when members leave or are removed); then the log's system line.
pub(in crate::real) fn group_control<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    c: &zalo_realtime::ControlEvent,
) {
    stale_group(live, c);
    // The account's own join lists the group itself (`group_create`); any other event
    // refetches the group at once, as the PC client does.
    let joined = if c.act == "join" {
        group_create::joined(live, &c.data)
    } else {
        None
    };
    group_admin::control(live, c);
    live.group_event(c);
    // The reads come last: the server's answer already holds the members this event changed,
    // so it must reach the model after the event's own member changes (applying a join after
    // the refreshed count counted the new members twice).
    if let Some(group) = joined {
        group_create::refresh_later(live, group);
    } else if let Some(group) = zalo_client::content::group_event_group(&c.data) {
        group_cache::refetch(live, group);
    }
}

pub(in crate::real) fn short_name(event: &RealtimeEvent) -> String {
    let debug = format!("{event:?}");
    debug
        .split(['(', ' ', '{'])
        .next()
        .unwrap_or_default()
        .to_owned()
}
