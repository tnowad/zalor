//! The group call state machine (`docs/re/calls.md` §10), sans-IO like [`crate::call`].
//!
//! [`GroupCallEngine`] follows the flow of the macOS `ZaloCall` helper's `ZCallGroupInfo`, as
//! zcall-native reproduces it (`engine-core.js`, live tests with phones and Zalo for macOS):
//!
//! ```text
//! outgoing: 12433 requestcall -> answer {callSetting, hostCall} -> group InitZRTP to the SFU
//!           -> media up -> 12434 request (Zalo rings the members) -> 12098 broadcast,
//!              12097 ping every `interval`
//!           nobody answers in 60 s -> 12437 cancel; leaving -> 12438 endcall + 12446 finish
//! incoming: control group_request -> 12439 ringring -> ring
//!           accept  -> group InitZRTP -> media up -> 12436 answer status 0 -> 12098, 12097 ...
//!           decline -> 12436 status 3
//! ```
//!
//! Who is in the call comes from the controls (`group_broadcast`, `group_answer`,
//! `group_end_call`, ...) and from the SFU (`cmd 50` room list, `cmd 3` someone left), which the
//! media session reports through [`GroupCallEngine::on_roster`] and friends. Everyone else gone,
//! the call ends, as the real engine's `_countIncallPartner` does.
//!
//! A group call we did not take (declined, missed, or busy in another call) is remembered as
//! *ongoing* for a while, so the UI can offer to join it later ([`GroupCallEngine::join`]). Joining
//! goes through the same accept path (group `InitZRTP`, 12436 status 0). That the server takes a
//! late 12436 is inferred, not seen.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::json;

use crate::group::{
    GroupCallSetting, GroupCommand, GroupControl, GroupInfo, GroupInvite, GroupRequestCallResponse,
    GroupSignal, MemberStateWire, ping_error, share_screen_id,
};
use crate::signal::{CallKind, RelayServer};

/// Timers of the group flow.
#[derive(Debug, Clone, Copy)]
pub struct GroupCallConfig {
    /// Nobody answered our call in this long: cancel (zcall: 60 s).
    pub ring_timeout: Duration,
    /// A ringing incoming call we neither took nor declined is dropped after this long.
    pub incoming_timeout: Duration,
    /// The 12097 period when the server named none (zcall: 9 s outgoing, 10 s incoming).
    pub ping_interval: Duration,
    /// Our state is broadcast again this long after a member joined.
    pub greet_repeat: Duration,
    /// An unanswered 12097 error ends the call only after this long without media.
    pub media_idle: Duration,
    /// How long a call we did not take stays joinable without news of it.
    pub ongoing_ttl: Duration,
}

impl Default for GroupCallConfig {
    fn default() -> Self {
        Self {
            ring_timeout: Duration::from_mins(1),
            incoming_timeout: Duration::from_mins(1),
            ping_interval: Duration::from_secs(10),
            greet_repeat: Duration::from_secs(2),
            media_idle: Duration::from_secs(10),
            ongoing_ttl: Duration::from_mins(10),
        }
    }
}

/// Where the group call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupPhase {
    /// Outgoing, nobody has answered yet.
    Calling,
    /// Outgoing, the members are being rung.
    Ringing,
    /// Incoming, waiting for accept or decline.
    Incoming,
    /// Accepted or joining: setting up the media.
    Connecting,
    /// In the call.
    Connected,
}

/// A member's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberState {
    /// Invited by us, not rung yet.
    Calling,
    Ringing,
    InCall,
    Left,
}

/// One member of the call (never ourselves).
#[derive(Clone, PartialEq, Eq)]
pub struct Member {
    /// Media UID; `None` for someone we invited whose UID is not known yet.
    pub uid: Option<u32>,
    /// The Zalo id we invited them under, when known.
    pub zalo_id: Option<String>,
    pub name: String,
    pub avatar: String,
    pub state: MemberState,
    pub muted: bool,
    pub camera_on: bool,
}

zalo_redact::redacted_debug!(struct Member { uid, muted, camera_on });

/// Someone to invite.
#[derive(Clone, PartialEq, Eq)]
pub struct Invitee {
    pub zalo_id: String,
    pub name: String,
    pub avatar: String,
}

zalo_redact::redacted_debug!(
    struct Invitee {}
);

/// Why a group call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupEndReason {
    /// We left (or cancelled our own call).
    Local,
    /// We declined.
    Declined,
    /// Our call: nobody answered.
    NoAnswer,
    /// Not answered here: the caller gave up, or it was not taken in time.
    Missed,
    /// Our account took or declined it on another device.
    HandledElsewhere,
    /// Everyone else left.
    Alone,
    /// The SFU or Zalo removed us (`kicked`: by the host).
    Removed {
        kicked: bool,
    },
    /// 12433 refused or incomplete.
    RequestFailed {
        status: i64,
        msg: String,
    },
    /// No SFU accepted our `InitZRTP`.
    NoServer,
    /// The 12097 ping failed and no media came for a while.
    PingFailed,
    MediaFailed(String),
}

/// What the app shows.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum GroupEvent {
    /// A group call rings us.
    Incoming(Box<GroupInvite>),
    Phase {
        call_id: u32,
        phase: GroupPhase,
    },
    /// The member list changed.
    Members {
        call_id: u32,
        members: Vec<Member>,
    },
    /// A group call we are not in can be joined (the banner). Sent again when it changes.
    Ongoing(Box<GroupInvite>),
    /// That call can no longer be joined.
    OngoingGone {
        call_id: u32,
    },
    /// 12044 failed or named no `shareScreenId`: the screen has to ride on the camera stream.
    ShareFailed {
        call_id: u32,
    },
    Ended {
        call_id: u32,
        outgoing: bool,
        kind: CallKind,
        reason: GroupEndReason,
        /// Seconds the media ran (0 if it never did).
        duration_s: u32,
    },
}

zalo_redact::redacted_debug!(
    enum GroupEvent {
        Incoming,
        Phase,
        Members,
        Ongoing,
        OngoingGone,
        ShareFailed,
        Ended,
    }
);

/// What the media session needs.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupMediaParams {
    pub call_id: u32,
    pub host_call: u32,
    /// Our media UID (the host's UID when we called).
    pub local_uid: u32,
    /// We started the call (`InitZRTP` cmd 11).
    pub host: bool,
    pub kind: CallKind,
    pub setting: GroupCallSetting,
    pub muted: bool,
    pub camera_on: bool,
}

/// Commands for the media session.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupMediaCommand {
    /// Create the session (a socket of its own).
    Negotiate(Box<GroupMediaParams>),
    /// Group `InitZRTP` to the SFUs; answer with [`GroupCallEngine::on_prepared`].
    Prepare,
    /// Media on: `ZaviPing`, audio, video.
    Start,
    Mute(bool),
    Camera(bool),
    /// 12044's answer named a share peer: open it (`docs/re/calls.md` §10.5 "Screen").
    ShareStart {
        share_screen_id: u32,
    },
    /// Close the share peer.
    ShareStop,
    Stop,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GroupOutput {
    Signal(GroupSignal),
    Media(GroupMediaCommand),
    Event(GroupEvent),
}

/// Errors of the user-facing calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GroupCallError {
    #[error("a group call is already running")]
    Busy,
    #[error("no such group call")]
    NoCall,
}

/// A running group call announced by its chat card (`recommened.groupcall`): enough to ask to
/// join it with 12043 (`docs/re/calls.md` §10.8).
#[derive(Clone, PartialEq, Eq)]
pub struct GroupCard {
    pub call_id: u32,
    /// `hostId` of the card.
    pub host_call: u32,
    pub group_id: String,
    pub group_name: String,
    pub kind: CallKind,
    /// Our own Zalo id.
    pub me: String,
    /// The card's `data` (Android's `extraData`), as JSON text.
    pub data: String,
}

zalo_redact::redacted_debug!(struct GroupCard { call_id, host_call });

/// How long a chat card stays joinable without news of its end.
const CARD_TTL: Duration = Duration::from_hours(2);
/// How long 12043 may take.
const JOIN_TIMEOUT: Duration = Duration::from_secs(20);
/// `srcJoinCall` of a join from the chat banner.
const SRC_JOIN_BUBBLE: i64 = 101;
/// The join answer of a call that is over.
const JOIN_ENDED: i64 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// 12043 sent, the answer is pending.
    Joining,
    /// Outgoing: waiting for the 12433 answer.
    Requesting,
    /// Waiting for the SFU (`InitZRTP`).
    Preparing,
    Incoming,
    Connected,
}

zalo_redact::redacted_debug!(
    enum State {
        Joining,
        Requesting,
        Preparing,
        Incoming,
        Connected,
    }
);

/// Where our screen share is (12044).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Share {
    Off,
    /// 12044 status 1 sent, the answer is pending.
    Requested,
    /// Stopped while the answer was pending: the answer's id is stopped at once.
    Cancelled,
    /// The answer named the share peer's UID.
    Active(u32),
}

#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // independent flags of one call
struct Current {
    call_id: u32,
    caller: bool,
    kind: CallKind,
    state: State,
    host_call: u32,
    local_uid: u32,
    group_id: u32,
    info: GroupInfo,
    invitees: Vec<String>,
    /// Invitees' names by Zalo id.
    invitee_info: Vec<Invitee>,
    setting: GroupCallSetting,
    members: Vec<Member>,
    answered: bool,
    muted: bool,
    camera_on: bool,
    ping_every: Duration,
    next_ping: Option<Instant>,
    ring_deadline: Option<Instant>,
    greet: Vec<(u32, Instant)>,
    greeted: Vec<u32>,
    media_since: Option<Instant>,
    joined_ms: i64,
    share: Share,
    /// The invite we answered (kept so a failed join can be offered again).
    invite: Option<Box<GroupInvite>>,
    /// The chat card we are joining from (12043).
    card: Option<GroupCard>,
}

#[derive(Debug)]
struct Ongoing {
    invite: Box<GroupInvite>,
    last_seen: Instant,
    /// Set for a call known only from its chat card.
    card: Option<GroupCard>,
}

impl Ongoing {
    fn ttl(&self, rung: Duration) -> Duration {
        if self.card.is_some() { CARD_TTL } else { rung }
    }
}

/// The group call engine. At most one group call runs; the app keeps it and the 1-1
/// [`crate::call::CallEngine`] from running at the same time.
#[derive(Debug)]
pub struct GroupCallEngine {
    config: GroupCallConfig,
    current: Option<Current>,
    ongoing: Vec<Ongoing>,
    out: VecDeque<GroupOutput>,
    stats: (u64, u64),
    last_media_rx: Option<Instant>,
}

impl GroupCallEngine {
    pub fn new(config: GroupCallConfig) -> Self {
        Self {
            config,
            current: None,
            ongoing: Vec::new(),
            out: VecDeque::new(),
            stats: (0, 0),
            last_media_rx: None,
        }
    }

    pub fn call_id(&self) -> Option<u32> {
        self.current.as_ref().map(|c| c.call_id)
    }

    pub fn is_active(&self) -> bool {
        self.current.is_some()
    }

    pub fn phase(&self) -> Option<GroupPhase> {
        self.current.as_ref().map(phase_of)
    }

    pub fn members(&self) -> Vec<Member> {
        self.current
            .as_ref()
            .map(|c| c.members.clone())
            .unwrap_or_default()
    }

    /// The calls that can be joined.
    pub fn ongoing(&self) -> Vec<&GroupInvite> {
        self.ongoing.iter().map(|o| o.invite.as_ref()).collect()
    }

    pub fn poll_output(&mut self) -> Option<GroupOutput> {
        self.out.pop_front()
    }

    /// Packet counters for 12446.
    pub fn set_media_stats(&mut self, rx: u64, tx: u64) {
        self.stats = (rx, tx);
    }

    /// Media arrived (keeps a call whose 12097 fails alive while it flows).
    pub fn note_media(&mut self, now: Instant) {
        self.last_media_rx = Some(now);
    }

    pub fn poll_timeout(&self) -> Option<Instant> {
        let mut t: Option<Instant> = None;
        let mut take = |x: Option<Instant>| {
            if let Some(x) = x {
                t = Some(t.map_or(x, |t| t.min(x)));
            }
        };
        if let Some(c) = &self.current {
            take(c.next_ping);
            take(c.ring_deadline);
            take(c.greet.iter().map(|g| g.1).min());
        }
        take(
            self.ongoing
                .iter()
                .map(|o| o.last_seen + o.ttl(self.config.ongoing_ttl))
                .min(),
        );
        t
    }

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

    fn ask_to_join(&mut self, card: GroupCard, now: Instant) {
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

    fn on_join_answered(&mut self, data: &Value, now: Instant) {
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
    fn join_failed(&mut self, status: i64, msg: String, now: Instant) {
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
    pub fn invite(&mut self, invitees: Vec<Invitee>) -> Result<(), GroupCallError> {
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
                    .any(|m| m.state != MemberState::Left && m.zalo_id.as_ref() == Some(id))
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
                    if m.state != MemberState::InCall || in_call {
                        m.state = state;
                    }
                    m.muted = muted;
                    m.camera_on = camera_on;
                });
            }
            GroupControl::Answer { who, .. } => {
                if incoming && (who == 0 || who == local) {
                    self.finish(GroupEndReason::HandledElsewhere, false, now);
                } else if who != 0 && who != local {
                    self.upsert(who, now, |m| m.state = MemberState::InCall);
                }
            }
            GroupControl::RingRing { who, .. } if who != 0 && who != local => {
                self.upsert(who, now, |m| {
                    if m.state != MemberState::InCall {
                        m.state = MemberState::Ringing;
                    }
                });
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

    fn on_request(&mut self, invite: Box<GroupInvite>, busy: bool, now: Instant) {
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

    fn on_share_answered(&mut self, data: &Value) {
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

    fn on_request_answered(&mut self, data: &Value, now: Instant) {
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

    // ---- internals ----------------------------------------------------------------------

    fn signal(&mut self, s: GroupSignal) {
        self.out.push_back(GroupOutput::Signal(s));
    }

    fn media(&mut self, m: GroupMediaCommand) {
        self.out.push_back(GroupOutput::Media(m));
    }

    fn negotiate(&mut self) {
        let Some(c) = &self.current else { return };
        let params = GroupMediaParams {
            call_id: c.call_id,
            host_call: c.host_call,
            local_uid: c.local_uid,
            host: c.caller,
            kind: c.kind,
            setting: c.setting.clone(),
            muted: c.muted,
            camera_on: c.camera_on,
        };
        self.media(GroupMediaCommand::Negotiate(Box::new(params)));
        self.media(GroupMediaCommand::Prepare);
    }

    fn broadcast(&mut self) {
        let Some(c) = &self.current else { return };
        if c.state == State::Connected {
            let s = wire_state(c);
            self.signal(GroupSignal::Broadcast(s));
        }
    }

    fn emit_phase(&mut self) {
        if let Some(c) = &self.current {
            let ev = GroupEvent::Phase {
                call_id: c.call_id,
                phase: phase_of(c),
            };
            self.out.push_back(GroupOutput::Event(ev));
        }
    }

    fn emit_members(&mut self) {
        if let Some(c) = &self.current {
            let ev = GroupEvent::Members {
                call_id: c.call_id,
                members: c.members.clone(),
            };
            self.out.push_back(GroupOutput::Event(ev));
        }
    }

    /// Updates (or adds) the member `uid`. A UID we do not know yet takes the place of an
    /// invitee still known only by Zalo id: with one such invitee it is that one; with more
    /// there is no telling which, so the first gives way (and its name with it).
    fn upsert(&mut self, uid: u32, now: Instant, f: impl FnOnce(&mut Member)) {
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
                c.members.push(Member {
                    uid: Some(uid),
                    zalo_id: None,
                    name: String::new(),
                    avatar: String::new(),
                    state: MemberState::Ringing,
                    muted: false,
                    camera_on: false,
                });
                c.members.len() - 1
            }
        };
        let was = c.members[idx].clone();
        f(&mut c.members[idx]);
        let now_in = c.members[idx].state == MemberState::InCall;
        if now_in && !c.answered {
            c.answered = true;
            c.ring_deadline = None;
        }
        let joined = now_in && was.state != MemberState::InCall;
        let changed = c.members[idx] != was;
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

    fn member_left(&mut self, uid: u32, now: Instant) {
        let Some(c) = &mut self.current else { return };
        if uid == c.local_uid {
            return;
        }
        let Some(m) = c.members.iter_mut().find(|m| m.uid == Some(uid)) else {
            return;
        };
        if m.state == MemberState::Left {
            return;
        }
        m.state = MemberState::Left;
        self.emit_members();
        self.check_empty(now);
    }

    /// Everyone else gone from a connected call: leave too.
    fn check_empty(&mut self, now: Instant) {
        let Some(c) = &self.current else { return };
        if c.state != State::Connected {
            return;
        }
        let others = c.members.iter().any(|m| m.state != MemberState::Left);
        if !others {
            self.leave(GroupEndReason::Alone, now);
        }
    }

    /// Pairs the UIDs of 12433 / 12434's `toId` with our invitees.
    fn bind_invitees(&mut self, to_ids: &[u32], r: &GroupRequestCallResponse) {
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
                });
            }
            changed = true;
        }
        if changed {
            self.emit_members();
        }
    }

    /// A call we are not in: remember it as joinable.
    fn offer(&mut self, invite: Box<GroupInvite>, now: Instant) {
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

    fn drop_ongoing(&mut self, call_id: u32) {
        let before = self.ongoing.len();
        self.ongoing.retain(|o| o.invite.call_id != call_id);
        if self.ongoing.len() != before {
            self.out
                .push_back(GroupOutput::Event(GroupEvent::OngoingGone { call_id }));
        }
    }

    /// News of a call we are not in.
    fn ongoing_news(&mut self, control: &GroupControl, now: Instant) {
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
    fn finish(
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
    fn finish_rejoinable(&mut self, reason: GroupEndReason, now: Instant) {
        if let Some(invite) = self.finish(reason, false, now) {
            self.offer(invite, now);
        }
    }

    /// Leaves with `reason`: a cancel before anyone answered our call, else 12438 + 12446.
    fn leave(&mut self, reason: GroupEndReason, now: Instant) {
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

fn incoming_current(invite: &GroupInvite, config: &GroupCallConfig, now: Instant) -> Current {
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
        greet: Vec::new(),
        greeted: Vec::new(),
        media_since: None,
        joined_ms: 0,
        share: Share::Off,
        invite: Some(Box::new(invite.clone())),
        card: None,
    }
}

fn phase_of(c: &Current) -> GroupPhase {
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

fn wire_state(c: &Current) -> MemberStateWire {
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
fn share_signal(c: &Current, sharing: bool, share_screen_id: u32) -> GroupSignal {
    GroupSignal::ShareScreen {
        state: wire_state(c),
        sharing,
        share_screen_id,
    }
}

fn answer_signal(c: &Current, status: i64) -> GroupSignal {
    GroupSignal::Answer {
        call_id: c.call_id,
        kind: c.kind,
        host_call: c.host_call,
        group_id: c.group_id,
        status,
    }
}
