//! Group calls, joinable calls and screen sharing in the [`State`] (`crate::call`).

use super::State;
use crate::call::{
    CallCommand, CallMember, CallMemberOutcome, CallMemberState, CallProblem, CallUpdate,
    GroupCall, MAX_GROUP_CALL_USERS, MemberOutcomes, OngoingGroupCall, Redial, ScreenSource,
};
use crate::domain::{Call, CallPhase, ConversationKind};
use crate::event::Command;
use crate::ids::{ConvId, UserId};

/// The most times one person is rung into a group call that already runs.
const RINGS_PER_CALL: usize = 3;

impl State {
    /// A group call that can be joined from conversation `conv`.
    pub fn ongoing_group_call(&self, conv: &ConvId) -> Option<&OngoingGroupCall> {
        self.ongoing_calls.iter().find(|o| &o.conv == conv)
    }

    /// Whether the running call may not use the microphone: the others hear nothing.
    pub fn microphone_off(&self) -> bool {
        self.call
            .as_ref()
            .is_some_and(|c| c.call_id.is_some() && c.call_id == self.microphone_off)
    }

    /// The call device problem to show, until [`Self::dismiss_call_problem`].
    pub fn call_problem(&self) -> Option<CallProblem> {
        self.call_problem
    }

    /// The user closed the device problem dialog.
    pub fn dismiss_call_problem(&mut self) {
        self.call_problem = None;
    }

    /// All joinable group calls.
    pub fn ongoing_group_calls(&self) -> &[OngoingGroupCall] {
        &self.ongoing_calls
    }

    /// Calls group `conv` (voice, or video). `None` when a call runs or `conv` is no group.
    pub fn start_group_call(&mut self, conv: &ConvId, video: bool) -> Option<Command> {
        self.account()?;
        let restricted = self.community_restricted(conv);
        // With the member list hidden, only the owner and the deputies can be rung.
        let admins = self.callable_admins(conv);
        if self.call.is_some() || (restricted && admins.is_empty()) {
            return None;
        }
        let c = self.conversations.get(conv)?;
        if !matches!(c.kind, ConversationKind::Group { .. }) {
            return None;
        }
        let title = c.name.clone();
        let me = self.my_id().cloned();
        let invitees: Vec<UserId> = if restricted {
            admins
        } else {
            self.composer
                .members(conv)
                .map(|m| {
                    m.members
                        .iter()
                        .filter(|u| Some(*u) != me.as_ref())
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };
        let members = invitees
            .iter()
            .map(|u| CallMember {
                uid: 0,
                user: Some(u.clone()),
                name: self.display_name(u).to_owned(),
                avatar_url: self.profiles.get(u).and_then(|p| p.avatar_url.clone()),
                state: CallMemberState::Calling,
                muted: false,
                camera_on: false,
                speaking: false,
            })
            .collect();
        self.desk = super::CallDesk::default();
        self.call = Some(group_call(
            None,
            conv.clone(),
            title.clone(),
            true,
            video,
            CallPhase::Dialing,
            GroupCall {
                title,
                inviter: String::new(),
                members,
                silenced: Vec::new(),
            },
        ));
        Some(Command::Call(CallCommand::StartGroupCall {
            conv: conv.clone(),
            video,
            invitees,
        }))
    }

    /// Joins the group call `call_id` that rang here earlier.
    pub fn join_group_call(&mut self, call_id: u32, video: bool) -> Option<Command> {
        self.account()?;
        if self.call.is_some() {
            return None;
        }
        let o = self.ongoing_calls.iter().find(|o| o.call_id == call_id)?;
        // A call known from its chat card carries no title.
        let title = self
            .conversations
            .get(&o.conv)
            .map_or_else(|| o.title.clone(), |c| c.name.clone());
        self.redial = None;
        self.desk = super::CallDesk::default();
        self.call = Some(group_call(
            Some(call_id),
            o.conv.clone(),
            title.clone(),
            false,
            o.video,
            CallPhase::Connecting,
            GroupCall {
                title,
                inviter: String::new(),
                members: Vec::new(),
                silenced: Vec::new(),
            },
        ));
        if let Some(c) = &mut self.call {
            c.camera_on = o.video && video;
        }
        Some(Command::Call(CallCommand::JoinGroupCall { call_id, video }))
    }

    /// The owner and deputies of `conv` other than the account: whom a member of a community
    /// with a hidden member list may call ("Bạn chỉ có thể gọi cho trưởng/phó nhóm").
    pub fn callable_admins(&self, conv: &ConvId) -> Vec<UserId> {
        let me = self.my_id();
        self.composer.members(conv).map_or_else(Vec::new, |m| {
            m.owner
                .iter()
                .chain(&m.admins)
                .filter(|u| Some(*u) != me)
                .cloned()
                .collect()
        })
    }

    /// Whether `user` may still be rung into the running call: each person at most
    /// [`RINGS_PER_CALL`] times, and in a community with a hidden member list only the owner
    /// and the deputies.
    fn may_ring(&self, user: &UserId) -> bool {
        let Some(c) = &self.call else { return false };
        let rung = self
            .rung
            .iter()
            .filter(|(id, u)| Some(*id) == c.call_id && u == user)
            .count();
        rung < RINGS_PER_CALL
            && (!self.community_restricted(&c.conv) || self.role_of(&c.conv, user).is_admin())
    }

    /// Whether the tile of `user`, who did not make it, offers "Ring again". Not after a block
    /// or an app that cannot: ringing again would change nothing.
    pub fn can_ring_again(&self, user: &UserId) -> bool {
        self.call
            .as_ref()
            .filter(|c| c.phase == CallPhase::Connected)
            .and_then(|c| c.group.as_ref())
            .is_some_and(|g| {
                g.tiles().any(|m| {
                    m.user.as_ref() == Some(user)
                        && matches!(m.state, CallMemberState::Failed(why) if !matches!(
                            why,
                            CallMemberOutcome::Blocked | CallMemberOutcome::Unsupported
                        ))
                })
            })
            && self.may_ring(user)
    }

    /// The members of the running group call's group who can be rung into it: not us and not
    /// already there. Empty until the group's members are loaded
    /// ([`State::request_group_members`]).
    pub fn group_call_candidates(&self) -> Vec<UserId> {
        let Some(c) = &self.call else {
            return Vec::new();
        };
        let Some(g) = &c.group else {
            return Vec::new();
        };
        let me = self.my_id();
        self.composer.members(&c.conv).map_or_else(Vec::new, |m| {
            m.members
                .iter()
                .filter(|u| self.may_ring(u))
                .filter(|u| Some(*u) != me && !g.present().any(|t| t.user.as_ref() == Some(*u)))
                .cloned()
                .collect()
        })
    }

    /// Rings more members of the group into the connected group call. `None` when there is no
    /// such call, nobody new is named, or the call would hold more than
    /// [`MAX_GROUP_CALL_USERS`].
    pub fn invite_to_group_call(&mut self, users: &[UserId]) -> Option<Command> {
        // Someone who did not make it can be rung again before the member list is loaded.
        let mut candidates = self.group_call_candidates();
        if let Some(g) = self.call.as_ref().and_then(|c| c.group.as_ref()) {
            candidates.extend(
                g.members
                    .iter()
                    .filter(|m| matches!(m.state, CallMemberState::Failed(_)))
                    .filter_map(|m| m.user.clone())
                    .filter(|u| self.may_ring(u)),
            );
        }
        let invitees: Vec<UserId> = users
            .iter()
            .filter(|u| candidates.contains(u))
            .cloned()
            .collect();
        let call = self.call.as_ref()?;
        let tiles = call.group.as_ref()?.present().count();
        if call.phase != CallPhase::Connected
            || invitees.is_empty()
            || tiles + 1 + invitees.len() > MAX_GROUP_CALL_USERS
        {
            return None;
        }
        // Shown as calling at once; the client's next member list replaces these.
        let new = self.named(
            invitees
                .iter()
                .map(|u| CallMember {
                    uid: 0,
                    user: Some(u.clone()),
                    name: String::new(),
                    avatar_url: None,
                    state: CallMemberState::Calling,
                    muted: false,
                    camera_on: false,
                    speaking: false,
                })
                .collect(),
        );
        let group = self.call.as_mut()?.group.as_mut()?;
        group
            .members
            .retain(|m| m.user.as_ref().is_none_or(|u| !invitees.contains(u)));
        group.members.extend(new);
        let call_id = self.call.as_ref()?.call_id?;
        self.rung.retain(|(id, _)| *id == call_id);
        self.rung
            .extend(invitees.iter().map(|u| (call_id, u.clone())));
        Some(Command::Call(CallCommand::InviteToGroupCall { invitees }))
    }

    /// Whether the running call asks "turn up the volume?".
    pub fn volume_offer(&self) -> bool {
        self.volume_offer.is_some()
            && self.call.as_ref().and_then(|c| c.call_id) == self.volume_offer
    }

    /// The answer to it.
    pub fn answer_volume_offer(&mut self, turn_up: bool) -> Option<Command> {
        let offered = self.volume_offer();
        self.volume_offer = None;
        (offered && turn_up).then_some(Command::Call(CallCommand::BoostVolume))
    }

    /// Why nobody joined the group call we just made, while no other call runs.
    pub fn member_outcomes(&self) -> Option<&MemberOutcomes> {
        self.member_outcomes
            .as_ref()
            .filter(|_| self.call.is_none())
    }

    pub fn dismiss_member_outcomes(&mut self) {
        self.member_outcomes = None;
    }

    /// The call to offer again in its conversation, while no other call runs.
    pub fn redial(&self) -> Option<&Redial> {
        self.redial.as_ref().filter(|_| self.call.is_none())
    }

    /// The user closed the "call again" bar.
    pub fn dismiss_redial(&mut self) {
        self.redial = None;
    }

    /// Makes the call of [`Self::redial`] again.
    pub fn call_again(&mut self) -> Option<Command> {
        let r = self.redial.take()?;
        if r.video {
            self.start_video_call(&r.conv)
        } else {
            self.start_call(&r.conv)
        }
    }

    /// Mutes (or unmutes) member `uid` of the group call on this computer only.
    pub fn silence_member(&mut self, uid: u32, on: bool) -> Option<Command> {
        let group = self.call.as_mut()?.group.as_mut()?;
        if uid == 0 || group.silenced.contains(&uid) == on {
            return None;
        }
        if on {
            group.silenced.push(uid);
        } else {
            group.silenced.retain(|u| *u != uid);
        }
        Some(Command::Call(CallCommand::SilenceMember { uid, on }))
    }

    /// Holds or resumes the connected 1-1 call.
    pub fn set_call_held(&mut self, on: bool) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase == CallPhase::Connected && c.group.is_none())?;
        call.held = on;
        Some(Command::Call(CallCommand::Hold { on }))
    }

    /// Shares `source` in place of the camera, or stops sharing.
    pub fn share_screen(&mut self, source: Option<ScreenSource>) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase == CallPhase::Connected)?;
        call.sharing = source.is_some();
        Some(Command::Call(CallCommand::ShareScreen { source }))
    }

    #[allow(clippy::too_many_lines)] // one arm per update
    pub(crate) fn apply_call_update(&mut self, update: CallUpdate) {
        match update {
            CallUpdate::GroupStarted {
                call_id,
                conv,
                title,
                video,
            } => match &mut self.call {
                Some(c) if c.group.is_some() && c.conv == conv && c.call_id.is_none() => {
                    c.call_id = Some(call_id);
                }
                Some(_) => {}
                None => {
                    self.desk = super::CallDesk::default();
                    self.call = Some(group_call(
                        Some(call_id),
                        conv,
                        title.clone(),
                        true,
                        video,
                        CallPhase::Dialing,
                        GroupCall {
                            title,
                            ..GroupCall::default()
                        },
                    ));
                }
            },
            CallUpdate::GroupIncoming {
                call_id,
                conv,
                title,
                inviter,
                video,
                members,
            } => {
                if self.call.is_some() || self.account().is_none() {
                    return;
                }
                let title = self
                    .conversations
                    .get(&conv)
                    .map_or(title, |c| c.name.clone());
                let members = self.named(members);
                self.desk = super::CallDesk::default();
                self.call = Some(group_call(
                    Some(call_id),
                    conv,
                    title.clone(),
                    false,
                    video,
                    CallPhase::Incoming,
                    GroupCall {
                        title,
                        inviter,
                        members,
                        silenced: Vec::new(),
                    },
                ));
            }
            CallUpdate::Members { call_id, members } => {
                let members = self.named(members);
                if let Some(c) = self.call.as_mut().filter(|c| c.call_id == Some(call_id))
                    && let Some(g) = &mut c.group
                {
                    // Speaking comes separately; keep it.
                    let speaking: Vec<u32> = g
                        .members
                        .iter()
                        .filter(|m| m.speaking)
                        .map(|m| m.uid)
                        .collect();
                    g.members = members;
                    for m in &mut g.members {
                        m.speaking = m.uid != 0 && speaking.contains(&m.uid);
                    }
                }
            }
            CallUpdate::Speaking {
                call_id,
                uid: 0,
                on,
            } => {
                if self.call.as_ref().and_then(|c| c.call_id) == Some(call_id)
                    && let Some(desk) = self.desk_mut()
                {
                    desk.peer_speaking = on;
                }
            }
            CallUpdate::TalkingMuted { call_id } => {
                if self
                    .call
                    .as_ref()
                    .is_some_and(|c| c.call_id == Some(call_id) && c.muted)
                    && let Some(desk) = self.desk_mut()
                {
                    desk.talking_muted = true;
                }
            }
            CallUpdate::NotesLoaded(notes) => {
                if self.account().is_some() {
                    self.notes = notes;
                    self.notes.sort_by_key(|n| std::cmp::Reverse(n.started));
                    self.notes.truncate(crate::call::MAX_CALL_NOTES);
                }
            }
            CallUpdate::Speaking { call_id, uid, on } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.call_id == Some(call_id))
                    && let Some(g) = &mut c.group
                    && let Some(m) = g.members.iter_mut().find(|m| m.uid == uid)
                {
                    m.speaking = on;
                }
            }
            CallUpdate::Ongoing(o) => {
                if let Some(old) = self
                    .ongoing_calls
                    .iter_mut()
                    .find(|x| x.call_id == o.call_id)
                {
                    *old = o;
                } else {
                    self.ongoing_calls.push(o);
                }
            }
            CallUpdate::OngoingGone { call_id } => {
                self.ongoing_calls.retain(|o| o.call_id != call_id);
            }
            CallUpdate::Noisy { call_id } => self.volume_offer = Some(call_id),
            CallUpdate::PeerHold { call_id, on } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.call_id == Some(call_id)) {
                    c.peer_held = on;
                }
            }
            CallUpdate::VideoHeld { call_id, on } => {
                if let Some(desk) = self.desk_of(call_id) {
                    desk.video_held = on;
                }
            }
            CallUpdate::Figures { call_id, figures } => {
                if let Some(desk) = self.desk_of(call_id) {
                    desk.figures = Some(figures);
                }
            }
            CallUpdate::CameraLost { call_id } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.call_id == Some(call_id)) {
                    c.camera_on = false;
                }
                if let Some(desk) = self.desk_of(call_id) {
                    desk.camera_lost = true;
                }
            }
            CallUpdate::Silent { call_id, on } => {
                if let Some(desk) = self.desk_of(call_id) {
                    desk.silent = on;
                }
            }
            CallUpdate::OutputUnwatched { call_id } => {
                if let Some(desk) = self.desk_of(call_id) {
                    desk.output_unwatched = true;
                }
            }
            CallUpdate::OutputLost { call_id } => {
                if let Some(desk) = self.desk_of(call_id) {
                    desk.output_lost = true;
                }
            }
            CallUpdate::Link { call_id, link } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.call_id == Some(call_id)) {
                    c.link = link;
                }
            }
            CallUpdate::WeakNetwork { conv, video } => {
                if self.account().is_some() && self.call.is_none() {
                    self.redial = Some(Redial {
                        conv,
                        video,
                        weak_network: true,
                    });
                }
            }
            CallUpdate::Sharing { call_id, on } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.call_id == Some(call_id)) {
                    c.sharing = on;
                }
            }
            CallUpdate::Problem { problem, refused } => {
                self.call_problem = Some(problem);
                if refused {
                    self.call = None;
                }
                if problem == CallProblem::MicrophoneDenied {
                    self.microphone_off = self.call.as_ref().and_then(|c| c.call_id);
                }
            }
            CallUpdate::MicrophoneAllowed => {
                self.microphone_off = None;
                if self.call_problem == Some(CallProblem::MicrophoneDenied) {
                    self.call_problem = None;
                }
            }
        }
    }

    /// Fills names and pictures the client did not know from the profiles.
    fn named(&self, mut members: Vec<CallMember>) -> Vec<CallMember> {
        for m in &mut members {
            if let Some(u) = &m.user {
                if m.name.is_empty() {
                    m.name = self.display_name(u).to_owned();
                }
                if m.avatar_url.is_none() {
                    m.avatar_url = self.profiles.get(u).and_then(|p| p.avatar_url.clone());
                }
            }
        }
        members
    }
}

fn group_call(
    call_id: Option<u32>,
    conv: ConvId,
    title: String,
    outgoing: bool,
    video: bool,
    phase: CallPhase,
    group: GroupCall,
) -> Call {
    Call {
        call_id,
        conv,
        // A group call has no single peer.
        peer: UserId::new(""),
        peer_name: title,
        outgoing,
        video,
        phase,
        connected_at: None,
        muted: false,
        peer_muted: false,
        camera_on: video,
        peer_camera_on: false,
        held: false,
        peer_held: false,
        link: crate::call::CallLink::default(),
        sharing: false,
        group: Some(group),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Account, Conversation};
    use crate::event::ClientEvent;
    use crate::ids::Timestamp;

    fn signed_in() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("g:7"),
                ConversationKind::Group { member_count: 3 },
                "Team",
            ),
            Conversation::new(
                ConvId::new("u:1"),
                ConversationKind::Direct {
                    peer: UserId::new("1"),
                },
                "Lan",
            ),
        ]));
        s
    }

    fn member(uid: u32, state: CallMemberState) -> CallMember {
        CallMember {
            uid,
            user: Some(UserId::new(format!("{uid}"))),
            name: String::new(),
            avatar_url: None,
            state,
            muted: false,
            camera_on: true,
            speaking: false,
        }
    }

    #[test]
    fn group_call_lifecycle_in_the_model() {
        let mut s = signed_in();
        let Some(Command::Call(CallCommand::StartGroupCall { conv, video, .. })) =
            s.start_video_call(&ConvId::new("g:7"))
        else {
            panic!("a group call")
        };
        assert_eq!((conv.as_str(), video), ("g:7", true));
        let call = s.call().unwrap();
        assert!(call.group.is_some() && call.phase == CallPhase::Dialing);
        // A second call is refused while this one runs.
        assert!(s.start_group_call(&ConvId::new("g:7"), false).is_none());
        s.apply(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
            call_id: 9,
            conv: ConvId::new("g:7"),
            title: "Team".into(),
            video: true,
        }));
        assert_eq!(s.call().unwrap().call_id, Some(9));
        s.apply(ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 9,
            members: vec![
                member(1, CallMemberState::InCall),
                member(2, CallMemberState::Ringing),
            ],
        }));
        s.apply(ClientEvent::CallUpdate(CallUpdate::Speaking {
            call_id: 9,
            uid: 1,
            on: true,
        }));
        // A new member list keeps who speaks; names come from the profiles we know.
        s.apply(ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 9,
            members: vec![
                member(1, CallMemberState::InCall),
                member(2, CallMemberState::Left),
            ],
        }));
        let g = s.call().unwrap().group.clone().unwrap();
        assert!(g.members[0].speaking);
        assert!(!g.members[0].name.is_empty());
        assert_eq!(g.tiles().count(), 1);
        assert_eq!(g.in_call().count(), 1);
        // Another call's updates are ignored.
        s.apply(ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 10,
            members: Vec::new(),
        }));
        assert_eq!(s.call().unwrap().group.as_ref().unwrap().members.len(), 2);
        // Sharing needs a connected call.
        assert!(s.share_screen(None).is_none());
        s.apply(ClientEvent::CallPhase {
            call_id: 9,
            phase: CallPhase::Connected,
            at: Timestamp(1),
        });
        let source = ScreenSource::Monitor {
            id: 1,
            name: "Screen".into(),
        };
        assert!(s.share_screen(Some(source)).is_some());
        assert!(s.call().unwrap().sharing);
        s.apply(ClientEvent::CallUpdate(CallUpdate::Sharing {
            call_id: 9,
            on: false,
        }));
        assert!(!s.call().unwrap().sharing);
        s.apply(ClientEvent::CallEnded {
            call_id: Some(9),
            conv: ConvId::new("g:7"),
            peer: UserId::new(""),
            outgoing: true,
            video: true,
            outcome: crate::domain::CallOutcome::Completed,
            duration_s: 12,
            ts: Timestamp(2),
        });
        assert!(s.call().is_none());
    }

    #[test]
    fn a_refused_call_is_dropped_and_its_problem_shown_until_dismissed() {
        let mut s = signed_in();
        assert!(s.start_call(&ConvId::new("u:1")).is_some());
        s.apply(ClientEvent::CallUpdate(CallUpdate::Problem {
            problem: CallProblem::NoMicrophone,
            refused: true,
        }));
        assert!(s.call().is_none());
        assert_eq!(s.call_problem(), Some(CallProblem::NoMicrophone));
        s.dismiss_call_problem();
        assert_eq!(s.call_problem(), None);
        // A problem during a call leaves the call running.
        assert!(s.start_call(&ConvId::new("u:1")).is_some());
        s.apply(ClientEvent::CallUpdate(CallUpdate::Problem {
            problem: CallProblem::DeviceFailed,
            refused: false,
        }));
        assert!(s.call().is_some());
    }

    #[test]
    fn members_can_be_rung_into_a_connected_group_call() {
        let mut s = signed_in();
        let conv = ConvId::new("g:7");
        let ids = |v: &[&str]| v.iter().map(|u| UserId::new(*u)).collect::<Vec<_>>();
        s.apply(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
            call_id: 9,
            conv: conv.clone(),
            title: "Team".into(),
            video: false,
        }));
        s.apply(ClientEvent::GroupMembersLoaded {
            conv: conv.clone(),
            members: crate::compose::GroupMembers {
                members: ids(&["me", "1", "2", "3"]),
                ..crate::compose::GroupMembers::default()
            },
            profiles: Vec::new(),
        });
        s.apply(ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 9,
            members: vec![
                member(1, CallMemberState::InCall),
                member(2, CallMemberState::Left),
            ],
        }));
        // Not before the call is connected.
        assert!(s.invite_to_group_call(&ids(&["3"])).is_none());
        s.apply(ClientEvent::CallPhase {
            call_id: 9,
            phase: CallPhase::Connected,
            at: Timestamp(1),
        });
        // Not us and not who is in it; whoever left can be rung again.
        assert_eq!(s.group_call_candidates(), ids(&["2", "3"]));
        assert_eq!(
            s.invite_to_group_call(&ids(&["1", "2", "3"])),
            Some(Command::Call(CallCommand::InviteToGroupCall {
                invitees: ids(&["2", "3"])
            }))
        );
        let group = s.call().unwrap().group.clone().unwrap();
        assert_eq!(group.members.len(), 3);
        assert!(s.group_call_candidates().is_empty());
    }

    #[test]
    fn ongoing_calls_can_be_joined() {
        let mut s = signed_in();
        let o = OngoingGroupCall {
            call_id: 5,
            conv: ConvId::new("g:7"),
            title: "Team".into(),
            video: true,
            in_call: 2,
        };
        s.apply(ClientEvent::CallUpdate(CallUpdate::Ongoing(o.clone())));
        s.apply(ClientEvent::CallUpdate(CallUpdate::Ongoing(
            OngoingGroupCall { in_call: 3, ..o },
        )));
        assert_eq!(s.ongoing_group_calls().len(), 1);
        assert_eq!(
            s.ongoing_group_call(&ConvId::new("g:7")).unwrap().in_call,
            3
        );
        assert!(s.ongoing_group_call(&ConvId::new("u:1")).is_none());
        assert_eq!(
            s.join_group_call(5, false),
            Some(Command::Call(CallCommand::JoinGroupCall {
                call_id: 5,
                video: false
            }))
        );
        let call = s.call().unwrap();
        assert!(call.video && !call.camera_on && call.phase == CallPhase::Connecting);
        s.apply(ClientEvent::CallUpdate(CallUpdate::OngoingGone {
            call_id: 5,
        }));
        assert!(s.ongoing_group_calls().is_empty());
        // An incoming group call while one runs is not taken.
        s.apply(ClientEvent::CallUpdate(CallUpdate::GroupIncoming {
            call_id: 6,
            conv: ConvId::new("g:7"),
            title: "Team".into(),
            inviter: String::new(),
            video: false,
            members: Vec::new(),
        }));
        assert_eq!(s.call().unwrap().call_id, Some(5));
    }

    #[test]
    fn a_refused_microphone_shows_for_its_call_until_allowed() {
        let call = |id| {
            let mut call = group_call(
                Some(id),
                ConvId::new("g:7"),
                "Team".into(),
                true,
                false,
                CallPhase::Connected,
                GroupCall::default(),
            );
            call.group = None;
            call
        };
        let mut s = signed_in();
        assert!(!s.microphone_off());
        let refused = || {
            ClientEvent::CallUpdate(CallUpdate::Problem {
                problem: CallProblem::MicrophoneDenied,
                refused: false,
            })
        };
        // Nothing is said without a call.
        s.apply(refused());
        assert!(!s.microphone_off());
        s.call = Some(call(1));
        s.apply(refused());
        assert!(s.microphone_off());
        s.dismiss_call_problem();
        assert!(s.microphone_off(), "closing the dialog changes nothing");
        s.apply(ClientEvent::CallUpdate(CallUpdate::MicrophoneAllowed));
        assert!(!s.microphone_off());
        s.apply(refused());
        s.call = Some(call(2));
        assert!(!s.microphone_off(), "the next call starts clean");
    }
}

#[cfg(test)]
mod redial_tests {
    use super::*;
    use crate::domain::{Account, CallOutcome, Conversation};
    use crate::event::ClientEvent;
    use crate::ids::Timestamp;

    fn ended(outcome: CallOutcome) -> ClientEvent {
        ClientEvent::CallEnded {
            call_id: Some(1),
            conv: ConvId::new("u:1"),
            peer: UserId::new("1"),
            outgoing: true,
            video: true,
            outcome,
            duration_s: 0,
            ts: Timestamp(1),
        }
    }

    #[test]
    fn an_unanswered_call_can_be_made_again() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("u:1"),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Lan",
        )]));
        let conv = ConvId::new("u:1");
        s.start_video_call(&conv);
        s.apply(ended(CallOutcome::Cancelled));
        assert!(s.redial().is_none());
        s.start_video_call(&conv);
        s.apply(ended(CallOutcome::NoAnswer));
        assert!(!s.redial().unwrap().weak_network);
        assert!(matches!(
            s.call_again(),
            Some(Command::StartCall { video: true, .. })
        ));
        assert!(s.redial().is_none());
        s.apply(ended(CallOutcome::Completed));
        s.apply(ClientEvent::CallUpdate(CallUpdate::WeakNetwork {
            conv: ConvId::new("u:1"),
            video: false,
        }));
        assert!(s.redial().unwrap().weak_network);
        s.dismiss_redial();
        assert!(s.redial().is_none());
    }
}
