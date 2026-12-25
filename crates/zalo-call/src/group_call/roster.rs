//! The members, invitations and how a call ends.

use super::{
    Current, GroupCallConfig, GroupCallEngine, GroupEndReason, GroupEvent, GroupMediaCommand,
    GroupOutput, GroupPhase, Member, MemberOutcome, MemberState, Ongoing, Share, State,
};
use crate::group::{
    GroupControl, GroupInfo, GroupInvite, GroupRequestCallResponse, GroupSignal, MemberInfo,
    MemberStateWire,
};
use crate::signal::CallKind;
use std::time::{Duration, Instant};

pub(super) fn incoming_current(
    invite: &GroupInvite,
    config: &GroupCallConfig,
    now: Instant,
) -> Current {
    let members = invite
        .members
        .iter()
        .map(|m| Member {
            uid: Some(m.uid),
            zalo_id: None,
            name: m.name.clone(),
            avatar: m.avatar.clone(),
            state: if m.in_call {
                MemberState::InCall
            } else {
                MemberState::Ringing
            },
            muted: m.muted,
            camera_on: m.camera_on,
            rung_at: None,
        })
        .collect();
    Current {
        call_id: invite.call_id,
        caller: false,
        kind: invite.kind,
        state: State::Incoming,
        host_call: invite.host_call,
        local_uid: invite.receiver_uid,
        group_id: invite.group_id_num(),
        info: GroupInfo {
            group_id: invite.group_id.clone(),
            name: invite.group_name.clone(),
            avatar: invite.group_avatar.clone(),
            max_users: crate::group::DEFAULT_MAX_USERS,
        },
        invitees: Vec::new(),
        invitee_info: Vec::new(),
        setting: invite.setting.clone(),
        members,
        answered: false,
        muted: false,
        camera_on: invite.kind == CallKind::Video,
        ping_every: invite
            .ping_interval_ms
            .map_or(config.ping_interval, Duration::from_millis),
        next_ping: None,
        ring_deadline: Some(now + config.incoming_timeout),
        moved_at: None,
        greet: Vec::new(),
        greeted: Vec::new(),
        media_since: None,
        joined_ms: 0,
        share: Share::Off,
        invite: Some(Box::new(invite.clone())),
        card: None,
    }
}

pub(super) fn phase_of(c: &Current) -> GroupPhase {
    match c.state {
        State::Incoming => GroupPhase::Incoming,
        State::Requesting | State::Preparing if c.caller => GroupPhase::Calling,
        State::Joining | State::Requesting | State::Preparing => GroupPhase::Connecting,
        State::Connected if c.caller && !c.answered => {
            if c.members.iter().any(|m| m.state == MemberState::Ringing) {
                GroupPhase::Ringing
            } else {
                GroupPhase::Calling
            }
        }
        State::Connected => GroupPhase::Connected,
    }
}

pub(super) fn wire_state(c: &Current) -> MemberStateWire {
    MemberStateWire {
        call_id: c.call_id,
        host_call: c.host_call,
        user_id: c.local_uid,
        call_state: 3,
        muted: c.muted,
        camera_on: c.camera_on,
    }
}

/// 12044: our screen share on (`sharing`) or off, naming `share_screen_id` (0 when asking).
pub(super) fn share_signal(c: &Current, sharing: bool, share_screen_id: u32) -> GroupSignal {
    GroupSignal::ShareScreen {
        state: wire_state(c),
        sharing,
        share_screen_id,
    }
}

pub(super) fn answer_signal(c: &Current, status: i64) -> GroupSignal {
    GroupSignal::Answer {
        call_id: c.call_id,
        kind: c.kind,
        host_call: c.host_call,
        group_id: c.group_id,
        status,
    }
}

impl GroupCallEngine {
    /// Updates (or adds) the member `uid`. A UID we do not know yet takes the place of an
    /// invitee still known only by Zalo id: with one such invitee it is that one; with more
    /// there is no telling which, so the first gives way (and its name with it).
    pub(super) fn upsert(&mut self, uid: u32, now: Instant, f: impl FnOnce(&mut Member)) {
        let Some(c) = &mut self.current else { return };
        if uid == c.local_uid {
            return;
        }
        let before_phase = phase_of(c);
        let idx = if let Some(i) = c.members.iter().position(|m| m.uid == Some(uid)) {
            i
        } else {
            let placeholders: Vec<usize> = c
                .members
                .iter()
                .enumerate()
                .filter(|(_, m)| m.uid.is_none())
                .map(|(i, _)| i)
                .collect();
            if let Some(&i) = placeholders.first() {
                let m = &mut c.members[i];
                m.uid = Some(uid);
                if placeholders.len() > 1 {
                    m.name.clear();
                    m.avatar.clear();
                    m.zalo_id = None;
                }
                i
            } else {
                // What comes from the network must not grow without end: a departed member
                // gives up their place, else the newcomer is not listed.
                if c.members.len() >= crate::group_media::MAX_MEMBERS {
                    let Some(gone) = c.members.iter().position(|m| m.state == MemberState::Left)
                    else {
                        return;
                    };
                    c.members.remove(gone);
                }
                c.members.push(Member {
                    uid: Some(uid),
                    zalo_id: None,
                    name: String::new(),
                    avatar: String::new(),
                    state: MemberState::Ringing,
                    muted: false,
                    camera_on: false,
                    rung_at: None,
                });
                c.members.len() - 1
            }
        };
        let was = c.members[idx].clone();
        f(&mut c.members[idx]);
        if !matches!(
            c.members[idx].state,
            MemberState::Calling | MemberState::Ringing
        ) {
            c.members[idx].rung_at = None;
        }
        let now_in = c.members[idx].state == MemberState::InCall;
        if now_in && !c.answered {
            c.answered = true;
            c.ring_deadline = None;
        }
        let joined = now_in && was.state != MemberState::InCall;
        let changed = c.members[idx] != was;
        if joined {
            self.last_join = Some(now);
        }
        if joined && c.state == State::Connected && !c.greeted.contains(&uid) {
            c.greeted.push(uid);
            c.greet.push((uid, now + self.config.greet_repeat));
            self.broadcast();
        }
        let phase_changed = self
            .current
            .as_ref()
            .is_some_and(|c| phase_of(c) != before_phase);
        if changed {
            self.emit_members();
        }
        if phase_changed {
            self.emit_phase();
        }
    }

    pub(super) fn member_left(&mut self, uid: u32, now: Instant) {
        let Some(c) = &mut self.current else { return };
        if uid == c.local_uid {
            return;
        }
        let Some(m) = c.members.iter_mut().find(|m| m.uid == Some(uid)) else {
            return;
        };
        if m.state.is_gone() {
            return;
        }
        m.state = MemberState::Left;
        m.rung_at = None;
        self.emit_members();
        self.check_empty(now);
    }

    /// Everyone else gone from a connected call: leave too.
    pub(super) fn check_empty(&mut self, now: Instant) {
        let Some(c) = &self.current else { return };
        if c.state != State::Connected {
            return;
        }
        let others = c.members.iter().any(|m| !m.state.is_gone());
        if !others {
            let reason = if c.caller && !c.answered {
                GroupEndReason::NoAnswer
            } else {
                GroupEndReason::Alone
            };
            self.leave(reason, now);
        }
    }

    /// The member `uid` is gone for `outcome` (one already in the call only loses the
    /// connection).
    pub(super) fn member_failed(&mut self, uid: u32, outcome: MemberOutcome, now: Instant) {
        let Some(c) = &mut self.current else { return };
        if uid == c.local_uid {
            return;
        }
        let Some(m) = c.members.iter_mut().find(|m| m.uid == Some(uid)) else {
            return;
        };
        let was_in = m.state == MemberState::InCall;
        if m.state.is_gone() || (was_in && outcome != MemberOutcome::LostConnection) {
            return;
        }
        m.state = MemberState::Failed(outcome);
        m.rung_at = None;
        self.emit_members();
        self.check_empty(now);
    }

    /// The people 12433 / 12434 / 12435 could not ring.
    pub(super) fn fail_invitees(&mut self, failed: &[(String, i64)], now: Instant) {
        let Some(c) = &mut self.current else { return };
        let mut changed = false;
        for (zid, code) in failed {
            let member = c
                .members
                .iter_mut()
                .find(|m| m.zalo_id.as_ref() == Some(zid) && !m.state.is_gone());
            if let Some(m) = member.filter(|m| m.state != MemberState::InCall) {
                m.state = MemberState::Failed(MemberOutcome::from_failed_code(*code));
                m.rung_at = None;
                changed = true;
            }
        }
        if changed {
            self.emit_members();
            self.check_empty(now);
        }
    }

    /// Members who rang for the whole ring time without answering.
    pub(super) fn expire_ringing(&mut self, now: Instant) {
        let limit = self.config.ring_timeout;
        let Some(c) = &mut self.current else { return };
        let mut changed = false;
        for m in &mut c.members {
            if m.rung_at.is_none_or(|t| now < t + limit) {
                continue;
            }
            m.rung_at = None;
            let outcome = match m.state {
                MemberState::Ringing => MemberOutcome::NoAnswer,
                MemberState::Calling => MemberOutcome::Unreachable,
                _ => continue,
            };
            m.state = MemberState::Failed(outcome);
            changed = true;
        }
        if changed {
            self.emit_members();
            self.check_empty(now);
        }
    }

    /// Pairs the UIDs of 12433 / 12434's `toId` with our invitees.
    pub(super) fn bind_invitees(&mut self, to_ids: &[u32], r: &GroupRequestCallResponse) {
        let Some(c) = &mut self.current else { return };
        let pairs = r.invitee_map(&c.invitees);
        let mut changed = false;
        for (uid, zid) in &pairs {
            if c.members.iter().any(|m| m.uid == Some(*uid)) {
                continue;
            }
            if let Some(m) = c
                .members
                .iter_mut()
                .find(|m| m.uid.is_none() && m.zalo_id.as_deref() == Some(zid.as_str()))
            {
                m.uid = Some(*uid);
                changed = true;
            }
        }
        let unbound: Vec<u32> = to_ids
            .iter()
            .copied()
            .filter(|u| *u != c.local_uid && !c.members.iter().any(|m| m.uid == Some(*u)))
            .collect();
        let placeholders = c.members.iter().filter(|m| m.uid.is_none()).count();
        if unbound.len() == 1 && placeholders == 1 {
            if let Some(m) = c.members.iter_mut().find(|m| m.uid.is_none()) {
                m.uid = Some(unbound[0]);
                changed = true;
            }
        } else if !unbound.is_empty() && placeholders > 0 {
            // No way to tell who is who: the UIDs replace the placeholders, nameless.
            c.members.retain(|m| m.uid.is_some());
            for uid in unbound {
                c.members.push(Member {
                    uid: Some(uid),
                    zalo_id: None,
                    name: String::new(),
                    avatar: String::new(),
                    state: MemberState::Calling,
                    muted: false,
                    camera_on: false,
                    rung_at: c
                        .ring_deadline
                        .and_then(|d| d.checked_sub(self.config.ring_timeout)),
                });
            }
            changed = true;
        }
        if changed {
            self.emit_members();
        }
    }

    /// A call we are not in: remember it as joinable.
    pub(super) fn offer(&mut self, invite: Box<GroupInvite>, now: Instant) {
        if !invite.is_answerable() {
            return;
        }
        if let Some(o) = self
            .ongoing
            .iter_mut()
            .find(|o| o.invite.call_id == invite.call_id)
        {
            o.last_seen = now;
            o.invite.clone_from(&invite);
            o.card = None;
        } else {
            self.ongoing.push(Ongoing {
                invite: invite.clone(),
                last_seen: now,
                card: None,
            });
        }
        self.out
            .push_back(GroupOutput::Event(GroupEvent::Ongoing(invite)));
    }

    pub(super) fn drop_ongoing(&mut self, call_id: u32) {
        let before = self.ongoing.len();
        self.ongoing.retain(|o| o.invite.call_id != call_id);
        if self.ongoing.len() != before {
            self.out
                .push_back(GroupOutput::Event(GroupEvent::OngoingGone { call_id }));
        }
    }

    /// News of a call we are not in.
    pub(super) fn ongoing_news(&mut self, control: &GroupControl, now: Instant) {
        let Some(call_id) = control.call_id() else {
            return;
        };
        let Some(o) = self
            .ongoing
            .iter_mut()
            .find(|o| o.invite.call_id == call_id)
        else {
            return;
        };
        o.last_seen = now;
        let host = o.invite.host_call;
        if let GroupControl::Cancel { who, .. } = control
            && (*who == 0 || *who == host)
        {
            self.drop_ongoing(call_id);
        }
    }

    /// Ends the call; returns its invite (an incoming call's) for [`Self::offer`].
    pub(super) fn finish(
        &mut self,
        reason: GroupEndReason,
        signals: bool,
        now: Instant,
    ) -> Option<Box<GroupInvite>> {
        let c = self.current.take()?;
        let connected = c.state == State::Connected;
        let duration_s = c
            .media_since
            .filter(|_| connected)
            .map_or(0, |t| now.saturating_duration_since(t).as_secs() as u32);
        if signals && connected {
            if let Share::Active(id) = c.share {
                self.signal(share_signal(&c, false, id));
            }
            self.signal(GroupSignal::EndCall {
                call_id: c.call_id,
                kind: c.kind,
                host_call: c.host_call,
                group_id: c.group_id,
                duration_s,
                status: 0,
            });
            self.signal(GroupSignal::Finish {
                call_id: c.call_id,
                kind: c.kind,
                host_call: c.host_call,
                duration_s,
                status: 50,
                join_time_ms: c.joined_ms,
                rx_packets: self.stats.0,
                tx_packets: self.stats.1,
            });
        }
        if matches!(c.state, State::Preparing | State::Connected) {
            self.media(GroupMediaCommand::Stop);
        }
        self.last_media_rx = None;
        self.last_join = None;
        self.stats = (0, 0);
        self.out.push_back(GroupOutput::Event(GroupEvent::Ended {
            call_id: c.call_id,
            outgoing: c.caller,
            kind: c.kind,
            reason,
            duration_s,
        }));
        c.invite
    }

    /// Ends the call and keeps it joinable (a call we did not take, or could not join).
    pub(super) fn finish_rejoinable(&mut self, reason: GroupEndReason, now: Instant) {
        if let Some(invite) = self.finish(reason, false, now) {
            self.offer(invite, now);
        }
    }

    /// The call is lost to us. With others in it, it goes on without us: it is offered to be
    /// joined again, rather than everybody rung anew.
    pub(super) fn lost(&mut self, now: Instant) {
        let again = self.current.as_ref().and_then(|c| {
            c.members
                .iter()
                .any(|m| m.state == MemberState::InCall)
                .then(|| c.invite.clone().unwrap_or_else(|| Box::new(own_invite(c))))
        });
        self.finish(GroupEndReason::PingFailed, true, now);
        if let Some(invite) = again {
            self.offer(invite, now);
        }
    }

    /// Leaves with `reason`: a cancel before anyone answered our call, else 12438 + 12446.
    pub(super) fn leave(&mut self, reason: GroupEndReason, now: Instant) {
        let Some(c) = &self.current else { return };
        if c.caller && !c.answered {
            if c.host_call != 0 {
                let sig = GroupSignal::Cancel {
                    call_id: c.call_id,
                    kind: c.kind,
                    host_call: c.host_call,
                    group_id: c.group_id,
                };
                self.signal(sig);
            }
            self.finish(reason, false, now);
        } else {
            self.finish(reason, true, now);
        }
    }
}

/// The invite to a call we started ourselves, to join it again after losing it.
fn own_invite(c: &Current) -> GroupInvite {
    GroupInvite {
        call_id: c.call_id,
        host_call: c.host_call,
        group_id: c.group_id.to_string(),
        receiver_uid: c.local_uid,
        kind: c.kind,
        setting: c.setting.clone(),
        members: c
            .members
            .iter()
            .filter_map(|m| {
                Some(MemberInfo {
                    uid: m.uid?,
                    name: m.name.clone(),
                    avatar: m.avatar.clone(),
                    in_call: m.state == MemberState::InCall,
                    muted: m.muted,
                    camera_on: m.camera_on,
                })
            })
            .collect(),
        ping_interval_ms: u64::try_from(c.ping_every.as_millis()).ok(),
        group_name: c.info.name.clone(),
        group_avatar: c.info.avatar.clone(),
        inviter_name: String::new(),
    }
}
