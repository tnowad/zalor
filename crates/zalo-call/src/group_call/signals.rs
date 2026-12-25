//! The server's controls and answers, and the timers.

use super::{
    GroupCallEngine, GroupEndReason, GroupEvent, GroupMediaCommand, GroupOutput, MemberOutcome,
    MemberState, Share, State, answer_signal, incoming_current, share_signal, wire_state,
};
use crate::group::{
    GroupCommand, GroupControl, GroupInvite, GroupRequestCallResponse, GroupSignal, ping_error,
    share_screen_id,
};
use crate::signal::RelayServer;
use serde_json::Value;
use std::time::{Duration, Instant};

impl GroupCallEngine {
    // ---- server input -------------------------------------------------------------------

    /// A `group_*` control. `busy`: a 1-1 call runs (an incoming group call is then only
    /// offered as joinable).
    pub fn on_control(&mut self, control: GroupControl, busy: bool, now: Instant) {
        if let GroupControl::Request(invite) = control {
            self.on_request(invite, busy, now);
            return;
        }
        let call_id = control.call_id();
        let current = self.current.as_ref().map(|c| c.call_id);
        if call_id.is_some() && call_id != current {
            self.ongoing_news(&control, now);
            return;
        }
        let Some(c) = self.current.as_ref() else {
            return;
        };
        let local = c.local_uid;
        let incoming = c.state == State::Incoming;
        let host = c.host_call;
        match control {
            GroupControl::Broadcast {
                who,
                in_call,
                muted,
                camera_on,
                ..
            } if who != 0 && who != local => {
                let state = if in_call {
                    MemberState::InCall
                } else {
                    MemberState::Ringing
                };
                self.upsert(who, now, |m| {
                    // A late broadcast does not bring back someone who declined.
                    let failed = matches!(m.state, MemberState::Failed(_)) && !in_call;
                    if !failed && (m.state != MemberState::InCall || in_call) {
                        m.state = state;
                    }
                    m.muted = muted;
                    m.camera_on = camera_on;
                });
            }
            GroupControl::Answer { who, status, .. } => {
                if incoming && (who == 0 || who == local) {
                    self.finish(GroupEndReason::HandledElsewhere, false, now);
                } else if who != 0 && who != local {
                    if status == 0 {
                        self.upsert(who, now, |m| m.state = MemberState::InCall);
                    } else if let Some(outcome) = MemberOutcome::from_answer_status(status) {
                        // Someone we had only a Zalo id for gets the UID first.
                        self.upsert(who, now, |_| {});
                        self.member_failed(who, outcome, now);
                    }
                }
            }
            GroupControl::RingRing { who, .. } if who != 0 && who != local => {
                self.upsert(who, now, |m| {
                    if m.state != MemberState::InCall {
                        m.state = MemberState::Ringing;
                    }
                });
            }
            GroupControl::EndCall { who, status: 1, .. }
                if who != 0 && who != local && !(incoming && who == host) =>
            {
                self.member_failed(who, MemberOutcome::LostConnection, now);
            }
            GroupControl::EndCall { who, .. } | GroupControl::Cancel { who, .. } => {
                if incoming && (who == 0 || who == host || who == local) {
                    let reason = if who == local && who != 0 {
                        GroupEndReason::HandledElsewhere
                    } else {
                        GroupEndReason::Missed
                    };
                    self.finish(reason, false, now);
                } else if who == local && who != 0 {
                    self.finish(GroupEndReason::Removed { kicked: false }, false, now);
                } else if who != 0 {
                    self.member_left(who, now);
                }
            }
            _ => {}
        }
    }

    pub(super) fn on_request(&mut self, invite: Box<GroupInvite>, busy: bool, now: Instant) {
        if self.current.as_ref().map(|c| c.call_id) == Some(invite.call_id) {
            return;
        }
        if busy || self.current.is_some() || !invite.is_answerable() {
            self.offer(invite, now);
            return;
        }
        self.drop_ongoing(invite.call_id);
        self.current = Some(incoming_current(&invite, &self.config, now));
        self.signal(GroupSignal::RingRing {
            call_id: invite.call_id,
            host_call: invite.host_call,
        });
        self.out
            .push_back(GroupOutput::Event(GroupEvent::Incoming(invite)));
        self.emit_phase();
        self.emit_members();
    }

    /// The decrypted answer to a group signal.
    pub fn on_response(&mut self, command: GroupCommand, data: &Value, now: Instant) {
        match command {
            GroupCommand::RequestCall => self.on_request_answered(data, now),
            GroupCommand::Join => self.on_join_answered(data, now),
            // 12435's answer is taken to name the UIDs rung as 12434's does (inferred).
            GroupCommand::Request | GroupCommand::AddUser => {
                let r = GroupRequestCallResponse::parse(data);
                if !r.to_ids.is_empty() {
                    self.bind_invitees(&r.to_ids, &r);
                }
                self.fail_invitees(&r.failed, now);
            }
            GroupCommand::Ping => {
                let Some(c) = &self.current else { return };
                if c.state != State::Connected {
                    return;
                }
                let err = ping_error(data);
                if err == 0 || (err == -3 && c.caller && !c.answered) {
                    return;
                }
                let idle = self
                    .last_media_rx
                    .is_none_or(|t| now.saturating_duration_since(t) >= self.config.media_idle);
                if idle {
                    self.finish(GroupEndReason::PingFailed, true, now);
                }
            }
            GroupCommand::ShareScreen => self.on_share_answered(data),
            _ => {}
        }
    }

    pub(super) fn on_share_answered(&mut self, data: &Value) {
        let Some(c) = &mut self.current else { return };
        let id = share_screen_id(data);
        match c.share {
            Share::Requested if id != 0 => {
                c.share = Share::Active(id);
                self.media(GroupMediaCommand::ShareStart {
                    share_screen_id: id,
                });
            }
            Share::Requested => {
                // Nothing to stop: the server named no peer (or refused).
                c.share = Share::Off;
                let call_id = c.call_id;
                self.out
                    .push_back(GroupOutput::Event(GroupEvent::ShareFailed { call_id }));
            }
            Share::Cancelled => {
                c.share = Share::Off;
                if id != 0 {
                    let sig = share_signal(c, false, id);
                    self.signal(sig);
                }
            }
            Share::Off | Share::Active(_) => {}
        }
    }

    pub(super) fn on_request_answered(&mut self, data: &Value, now: Instant) {
        let Some(c) = self
            .current
            .as_mut()
            .filter(|c| c.caller && c.state == State::Requesting)
        else {
            return;
        };
        let r = GroupRequestCallResponse::parse(data);
        if !r.is_ok() {
            let reason = GroupEndReason::RequestFailed {
                status: r.status,
                msg: r.msg.clone(),
            };
            self.finish(reason, false, now);
            return;
        }
        c.host_call = r.host_call;
        c.local_uid = r.host_call;
        if let Some(id) = r.call_id {
            c.call_id = id;
        }
        if let Some(g) = r.group_id {
            c.group_id = g;
        }
        if let Some(ms) = r.ping_interval_ms {
            c.ping_every = Duration::from_millis(ms);
        }
        c.setting = r.setting.clone();
        c.state = State::Preparing;
        self.bind_invitees(&r.to_ids, &r);
        self.negotiate();
        self.fail_invitees(&r.failed, now);
    }

    /// The SFU answered our `InitZRTP` (`Some`: the server in use) or nobody did.
    pub fn on_prepared(&mut self, server: Option<RelayServer>, now: Instant) {
        let Some(c) = self
            .current
            .as_mut()
            .filter(|c| c.state == State::Preparing)
        else {
            return;
        };
        let Some(server) = server else {
            if c.caller {
                self.finish(GroupEndReason::NoServer, false, now);
            } else if c.card.is_some() {
                // Joined with 12043: there is no ring to decline.
                self.join_failed(0, "no media server answered".to_owned(), now);
            } else {
                let sig = answer_signal(c, 3);
                self.signal(sig);
                self.finish_rejoinable(GroupEndReason::NoServer, now);
            }
            return;
        };
        c.state = State::Connected;
        c.media_since = Some(now);
        c.joined_ms = 0;
        c.next_ping = Some(now + c.ping_every);
        if !c.caller {
            c.answered = true;
        }
        self.media(GroupMediaCommand::Start);
        let c = self.current.as_ref().expect("checked above");
        if c.caller {
            let sig = GroupSignal::Request {
                call_id: c.call_id,
                kind: c.kind,
                info: c.info.clone(),
                host_call: c.host_call,
                session: c.setting.session.clone(),
                server,
                invitees: c.invitees.clone(),
            };
            self.signal(sig);
        } else if c.card.is_none() {
            let sig = answer_signal(c, 0);
            self.signal(sig);
        }
        self.broadcast();
        self.emit_phase();
        self.emit_members();
        // Everyone we asked already refused (12433's `failedId`): do not ring an empty room.
        let empty = self.current.as_ref().is_some_and(|c| {
            c.caller && !c.members.is_empty() && c.members.iter().all(|m| m.state.is_gone())
        });
        if empty {
            self.check_empty(now);
        }
    }

    /// Wall-clock milliseconds when the media started (12446 `joinTime`).
    pub fn set_join_time(&mut self, wall_ms: i64) {
        if let Some(c) = &mut self.current
            && c.joined_ms == 0
        {
            c.joined_ms = wall_ms;
        }
    }

    // ---- media input --------------------------------------------------------------------

    /// The SFU's list of who is in the room (`cmd 50`), without us.
    pub fn on_roster(&mut self, uids: &[u32], now: Instant) {
        let Some(c) = &self.current else { return };
        let local = c.local_uid;
        for &uid in uids.iter().filter(|u| **u != 0 && **u != local) {
            self.upsert(uid, now, |m| m.state = MemberState::InCall);
        }
        let Some(c) = &mut self.current else { return };
        let mut changed = false;
        for m in &mut c.members {
            if m.state == MemberState::InCall && m.uid.is_some_and(|u| !uids.contains(&u)) {
                m.state = MemberState::Left;
                changed = true;
            }
        }
        if changed {
            self.emit_members();
        }
        self.check_empty(now);
    }

    /// The SFU says `uid` left (`cmd 3`).
    pub fn on_member_left(&mut self, uid: u32, now: Instant) {
        self.member_left(uid, now);
    }

    /// The SFU removed us (`cmd 3` about our UID, reason 1 host ended, 2 kicked).
    pub fn on_removed(&mut self, kicked: bool, now: Instant) {
        if self.current.is_some() {
            self.finish(GroupEndReason::Removed { kicked }, false, now);
        }
    }

    /// The first audio of `uid`: it is in the call.
    pub fn on_member_audio(&mut self, uid: u32, now: Instant) {
        let in_call = self.current.as_ref().is_some_and(|c| {
            c.members
                .iter()
                .any(|m| m.uid == Some(uid) && m.state == MemberState::InCall)
                || c.local_uid == uid
        });
        if !in_call {
            self.upsert(uid, now, |m| m.state = MemberState::InCall);
        }
    }

    /// The media session failed.
    pub fn on_media_failed(&mut self, why: String, now: Instant) {
        if self.current.is_some() {
            self.finish(GroupEndReason::MediaFailed(why), true, now);
        }
    }

    // ---- timers -------------------------------------------------------------------------

    pub fn handle_timeout(&mut self, now: Instant) {
        let ttl = self.config.ongoing_ttl;
        let expired: Vec<u32> = self
            .ongoing
            .iter()
            .filter(|o| now >= o.last_seen + o.ttl(ttl))
            .map(|o| o.invite.call_id)
            .collect();
        for id in expired {
            self.drop_ongoing(id);
        }
        // Our own unanswered call: everyone gets an outcome, then check_empty leaves.
        self.expire_ringing(now);
        let Some(c) = &mut self.current else { return };
        if c.ring_deadline.is_some_and(|d| now >= d) {
            c.ring_deadline = None;
            if c.state == State::Joining {
                self.join_failed(-1, "no answer".to_owned(), now);
                return;
            }
            if c.state == State::Incoming {
                self.finish_rejoinable(GroupEndReason::Missed, now);
                return;
            }
            if c.caller && !c.answered {
                self.leave(GroupEndReason::NoAnswer, now);
                return;
            }
        }
        let Some(c) = &mut self.current else { return };
        if let Some(moved) = c.moved_at
            && now >= moved + self.config.media_idle
        {
            c.moved_at = None;
            let followed = self.last_media_rx.is_some_and(|t| t > moved);
            // With nobody else left there is nothing to hear.
            if !followed && c.members.iter().any(|m| m.state == MemberState::InCall) {
                self.finish(GroupEndReason::PingFailed, true, now);
                return;
            }
        }
        if self
            .silent_for(now)
            .is_some_and(|d| d >= self.config.media_lost)
        {
            self.finish(GroupEndReason::PingFailed, true, now);
            return;
        }
        let Some(c) = &mut self.current else { return };
        if c.next_ping.is_some_and(|t| now >= t) {
            c.next_ping = Some(now + c.ping_every);
            let s = wire_state(c);
            self.signal(GroupSignal::Ping(s));
        }
        let Some(c) = &mut self.current else { return };
        let due = c.greet.iter().any(|g| now >= g.1);
        if due {
            c.greet.retain(|g| now < g.1);
            self.broadcast();
        }
    }
}
