//! What the user does to a group call: dial, join, leave, mute, share, invite.

use super::{
    Current, GroupCallEngine, GroupCallError, GroupCard, GroupEndReason, GroupEvent,
    GroupMediaCommand, GroupOutput, Invitee, JOIN_ENDED, JOIN_TIMEOUT, Member, MemberState,
    Ongoing, SRC_JOIN_BUBBLE, Share, State, answer_signal, incoming_current, share_signal,
    wire_state,
};
use crate::group::{
    GroupCallSetting, GroupInfo, GroupInvite, GroupRequestCallResponse, GroupSignal,
};
use crate::json;
use crate::signal::CallKind;
use serde_json::Value;
use std::time::{Duration, Instant};

impl GroupCallEngine {
    // ---- user actions -------------------------------------------------------------------

    /// Starts a group call to `invitees` (Zalo ids) of the group `info`.
    pub fn dial(
        &mut self,
        info: GroupInfo,
        invitees: Vec<Invitee>,
        kind: CallKind,
        call_id: u32,
        now: Instant,
    ) -> Result<(), GroupCallError> {
        if self.current.is_some() {
            return Err(GroupCallError::Busy);
        }
        let ids: Vec<String> = invitees.iter().map(|i| i.zalo_id.clone()).collect();
        let members = invitees
            .iter()
            .map(|i| Member {
                uid: None,
                zalo_id: Some(i.zalo_id.clone()),
                name: i.name.clone(),
                avatar: i.avatar.clone(),
                state: MemberState::Calling,
                muted: false,
                camera_on: false,
                rung_at: Some(now),
            })
            .collect();
        self.current = Some(Current {
            call_id,
            caller: true,
            kind,
            state: State::Requesting,
            host_call: 0,
            local_uid: 0,
            group_id: 0,
            info: info.clone(),
            invitees: ids.clone(),
            invitee_info: invitees,
            setting: GroupCallSetting::default(),
            members,
            answered: false,
            muted: false,
            camera_on: kind == CallKind::Video,
            ping_every: Duration::from_secs(9),
            next_ping: None,
            ring_deadline: Some(now + self.config.ring_timeout),
            moved_at: None,
            greet: Vec::new(),
            greeted: Vec::new(),
            media_since: None,
            joined_ms: 0,
            share: Share::Off,
            invite: None,
            card: None,
        });
        self.signal(GroupSignal::RequestCall {
            call_id,
            info,
            invitees: ids,
        });
        self.emit_phase();
        self.emit_members();
        Ok(())
    }

    /// Accepts the ringing call.
    pub fn answer(&mut self, camera_on: bool, now: Instant) -> Result<(), GroupCallError> {
        let c = self
            .current
            .as_mut()
            .filter(|c| c.state == State::Incoming)
            .ok_or(GroupCallError::NoCall)?;
        c.camera_on = camera_on && c.kind == CallKind::Video;
        c.state = State::Preparing;
        c.ring_deadline = None;
        let _ = now;
        self.negotiate();
        self.emit_phase();
        Ok(())
    }

    /// Declines the ringing call. It stays joinable for a while.
    pub fn reject(&mut self, now: Instant) -> Result<(), GroupCallError> {
        let c = self
            .current
            .as_ref()
            .filter(|c| c.state == State::Incoming)
            .ok_or(GroupCallError::NoCall)?;
        let sig = answer_signal(c, 3);
        self.signal(sig);
        self.finish_rejoinable(GroupEndReason::Declined, now);
        Ok(())
    }

    /// Joins a call we did not take ([`GroupEvent::Ongoing`]).
    pub fn join(
        &mut self,
        call_id: u32,
        camera_on: bool,
        now: Instant,
    ) -> Result<(), GroupCallError> {
        if self.current.is_some() {
            return Err(GroupCallError::Busy);
        }
        let i = self
            .ongoing
            .iter()
            .position(|o| o.invite.call_id == call_id)
            .ok_or(GroupCallError::NoCall)?;
        let Ongoing { invite, card, .. } = self.ongoing.remove(i);
        self.out
            .push_back(GroupOutput::Event(GroupEvent::OngoingGone { call_id }));
        self.current = Some(incoming_current(&invite, &self.config, now));
        if let Some(c) = &mut self.current {
            c.camera_on = camera_on && c.kind == CallKind::Video;
            c.state = State::Preparing;
            c.ring_deadline = None;
        }
        // A call that rang here is taken with its own setting; one known from its chat card is
        // asked for with 12043, whose answer brings the setting.
        if let Some(card) = card.filter(|_| !invite.is_answerable()) {
            self.ask_to_join(card, now);
            return Ok(());
        }
        self.emit_members();
        self.negotiate();
        self.emit_phase();
        Ok(())
    }

    pub(super) fn ask_to_join(&mut self, card: GroupCard, now: Instant) {
        let Some(c) = &mut self.current else { return };
        c.state = State::Joining;
        c.ring_deadline = Some(now + JOIN_TIMEOUT);
        let sig = GroupSignal::Join {
            state: wire_state(c),
            user: card.me.clone(),
            status: 0,
            src_join_call: SRC_JOIN_BUBBLE,
            data: card.data.clone(),
        };
        c.card = Some(card);
        self.signal(sig);
        self.emit_phase();
    }

    /// A call's chat card: it can be joined. A call that also rang here keeps what that gave.
    pub fn offer_card(&mut self, card: GroupCard, now: Instant) {
        let call_id = card.call_id;
        if self.current.as_ref().is_some_and(|c| c.call_id == call_id) {
            return;
        }
        if let Some(o) = self
            .ongoing
            .iter_mut()
            .find(|o| o.invite.call_id == call_id)
        {
            o.last_seen = now;
            if !o.invite.is_answerable() {
                o.card = Some(card);
            }
            return;
        }
        let invite = Box::new(GroupInvite {
            call_id,
            host_call: card.host_call,
            group_id: card.group_id.clone(),
            receiver_uid: 0,
            kind: card.kind,
            setting: GroupCallSetting::default(),
            members: Vec::new(),
            ping_interval_ms: None,
            group_name: card.group_name.clone(),
            group_avatar: String::new(),
            inviter_name: String::new(),
        });
        self.ongoing.push(Ongoing {
            invite: invite.clone(),
            last_seen: now,
            card: Some(card),
        });
        self.out
            .push_back(GroupOutput::Event(GroupEvent::Ongoing(invite)));
    }

    /// The chat says the call is over.
    pub fn end_card(&mut self, call_id: u32) {
        self.drop_ongoing(call_id);
    }

    pub(super) fn on_join_answered(&mut self, data: &Value, now: Instant) {
        let Some(c) = self.current.as_mut().filter(|c| c.state == State::Joining) else {
            return;
        };
        let r = GroupRequestCallResponse::parse(data);
        // Android reads `userId` here; `receiverId` is what `group_request` names it.
        let uid = ["userId", "receiverId"]
            .iter()
            .filter_map(|k| json::uint32(data.get(*k)))
            .find(|u| *u != 0);
        let usable =
            r.status == 0 && !r.setting.session.is_empty() && !r.setting.servers.is_empty();
        let Some(uid) = uid.filter(|_| usable) else {
            let msg = if r.msg.is_empty() && usable {
                "the server named no media id".to_owned()
            } else {
                r.msg
            };
            self.join_failed(r.status, msg, now);
            return;
        };
        c.local_uid = uid;
        if r.host_call != 0 {
            c.host_call = r.host_call;
        }
        if let Some(ms) = r.ping_interval_ms {
            c.ping_every = Duration::from_millis(ms);
        }
        c.setting = r.setting;
        c.state = State::Preparing;
        c.ring_deadline = None;
        self.emit_members();
        self.negotiate();
    }

    /// The call stays offered unless the server says it is over.
    pub(super) fn join_failed(&mut self, status: i64, msg: String, now: Instant) {
        let card = self.current.as_ref().and_then(|c| c.card.clone());
        self.finish(GroupEndReason::RequestFailed { status, msg }, false, now);
        if let Some(card) = card.filter(|_| status != JOIN_ENDED) {
            self.offer_card(card, now);
        }
    }

    /// Leaves (cancels, declines) the call.
    pub fn hangup(&mut self, now: Instant) -> Result<(), GroupCallError> {
        let c = self.current.as_ref().ok_or(GroupCallError::NoCall)?;
        if c.state == State::Incoming {
            return self.reject(now);
        }
        if c.state == State::Joining {
            let card = c.card.clone();
            self.finish(GroupEndReason::Local, false, now);
            if let Some(card) = card {
                self.offer_card(card, now);
            }
            return Ok(());
        }
        self.leave(GroupEndReason::Local, now);
        Ok(())
    }

    pub fn set_muted(&mut self, muted: bool) {
        let Some(c) = &mut self.current else { return };
        if c.muted == muted {
            return;
        }
        c.muted = muted;
        self.media(GroupMediaCommand::Mute(muted));
        self.broadcast();
    }

    pub fn set_camera(&mut self, on: bool) {
        let Some(c) = &mut self.current else { return };
        if c.camera_on == on {
            return;
        }
        c.camera_on = on;
        self.media(GroupMediaCommand::Camera(on));
        self.broadcast();
    }

    /// Our screen share on or off (12044, connected calls only). Starting sends status 1; the
    /// answer's `shareScreenId` then comes back as [`GroupMediaCommand::ShareStart`], or as
    /// [`GroupEvent::ShareFailed`] when 12044 failed or named none (the app shares on the camera
    /// stream then). Returns whether anything changed.
    pub fn set_sharing(&mut self, on: bool) -> bool {
        let Some(c) = self
            .current
            .as_mut()
            .filter(|c| c.state == State::Connected)
        else {
            return false;
        };
        match (on, c.share) {
            (true, Share::Off) => {
                c.share = Share::Requested;
                let sig = share_signal(c, true, 0);
                self.signal(sig);
                true
            }
            (true, Share::Cancelled) => {
                c.share = Share::Requested;
                true
            }
            (false, Share::Requested) => {
                c.share = Share::Cancelled;
                true
            }
            (false, Share::Active(id)) => {
                c.share = Share::Off;
                let sig = share_signal(c, false, id);
                self.signal(sig);
                self.media(GroupMediaCommand::ShareStop);
                true
            }
            _ => false,
        }
    }

    /// The UID of our share peer, once 12044's answer named one.
    pub fn share_peer(&self) -> Option<u32> {
        match self.current.as_ref().map(|c| c.share) {
            Some(Share::Active(id)) => Some(id),
            _ => None,
        }
    }

    /// Invites more members into the running call (12435; its `data` is inferred).
    pub fn invite(&mut self, invitees: Vec<Invitee>, now: Instant) -> Result<(), GroupCallError> {
        let c = self
            .current
            .as_mut()
            .filter(|c| c.state == State::Connected)
            .ok_or(GroupCallError::NoCall)?;
        // Someone who declined or left can be rung again; the others are there already.
        let ids: Vec<String> = invitees
            .iter()
            .map(|i| i.zalo_id.clone())
            .filter(|id| {
                !c.members
                    .iter()
                    .any(|m| !m.state.is_gone() && m.zalo_id.as_ref() == Some(id))
            })
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        for i in invitees.into_iter().filter(|i| ids.contains(&i.zalo_id)) {
            if let Some(m) = c
                .members
                .iter_mut()
                .find(|m| m.zalo_id.as_ref() == Some(&i.zalo_id))
            {
                m.state = MemberState::Calling;
                m.rung_at = Some(now);
                continue;
            }
            c.members.push(Member {
                uid: None,
                zalo_id: Some(i.zalo_id.clone()),
                name: i.name.clone(),
                avatar: i.avatar.clone(),
                state: MemberState::Calling,
                muted: false,
                camera_on: false,
                rung_at: Some(now),
            });
            c.invitee_info.push(i);
        }
        for id in &ids {
            if !c.invitees.contains(id) {
                c.invitees.push(id.clone());
            }
        }
        let sig = GroupSignal::AddUser {
            call_id: c.call_id,
            kind: c.kind,
            info: c.info.clone(),
            host_call: c.host_call,
            session: c.setting.session.clone(),
            invitees: ids,
        };
        self.signal(sig);
        self.emit_members();
        Ok(())
    }
}
