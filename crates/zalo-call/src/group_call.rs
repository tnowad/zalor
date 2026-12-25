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

mod actions;
mod roster;
mod signals;
use roster::{answer_signal, incoming_current, phase_of, share_signal, wire_state};

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::group::{GroupCallSetting, GroupInfo, GroupInvite, GroupSignal};
use crate::signal::CallKind;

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
    /// Asked to join and did not, or lost.
    Failed(MemberOutcome),
}

impl MemberState {
    /// Not in the call and no longer being rung.
    pub fn is_gone(self) -> bool {
        matches!(self, Self::Left | Self::Failed(_))
    }
}

/// Why a member did not join, or dropped out. The server's codes are Android's
/// (`docs/re/calls.md` §10.12), unverified on the PC session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberOutcome {
    Busy,
    Declined,
    /// Rung, did not answer.
    NoAnswer,
    /// Never rung.
    Unreachable,
    /// Their app has no group calls.
    Unsupported,
    /// They blocked us.
    Blocked,
    /// Their connection failed.
    LostConnection,
    /// Refused with a code that is not known: no reason is given.
    NotJoined,
}

impl MemberOutcome {
    /// A `failedId` value of 12433 / 12434 / 12435.
    pub fn from_failed_code(code: i64) -> Self {
        match code {
            -101 => Self::Blocked,
            -102 => Self::Unsupported,
            -1000 => Self::Unreachable,
            _ => Self::NotJoined,
        }
    }

    /// The `status` of a `group_answer` that is not 0; `None` for codes that are not known.
    pub fn from_answer_status(status: i64) -> Option<Self> {
        match status {
            1 => Some(Self::Busy),
            3 => Some(Self::Declined),
            5 => Some(Self::LostConnection),
            _ => None,
        }
    }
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
    /// Since when we are waiting for them to answer (only people we invited).
    pub(crate) rung_at: Option<Instant>,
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
    /// When we changed networks, while waiting for the media to follow.
    moved_at: Option<Instant>,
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
    /// When somebody last came into the call.
    last_join: Option<Instant>,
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
            last_join: None,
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

    /// We send from another network now. A call whose media was arriving ends when none of it
    /// follows within `media_idle` (whether the SFU follows a new address is unverified, and
    /// 12097 keeps succeeding when it does not).
    pub fn network_moved(&mut self, now: Instant) {
        let flowing = self
            .last_media_rx
            .is_some_and(|t| now.saturating_duration_since(t) < self.config.media_idle);
        if flowing && let Some(c) = &mut self.current {
            c.moved_at = Some(now);
        }
    }

    /// Media arrived (keeps a call whose 12097 fails alive while it flows).
    pub fn note_media(&mut self, now: Instant) {
        self.last_media_rx = Some(now);
    }

    /// How long nothing has come from anyone, while others are in the call. Somebody who comes
    /// in gets the full time. Silence alone never ends a call: whether packets come from a
    /// member who is muted is not known.
    pub fn silent_for(&self, now: Instant) -> Option<Duration> {
        let c = self.current.as_ref()?;
        if !c.members.iter().any(|m| m.state == MemberState::InCall) {
            return None;
        }
        let since = self.last_media_rx.max(self.last_join).max(c.media_since)?;
        Some(now.saturating_duration_since(since))
    }

    /// Everybody else in the call is muted.
    pub fn all_muted(&self) -> bool {
        self.current.as_ref().is_some_and(|c| {
            let mut others = c
                .members
                .iter()
                .filter(|m| m.state == MemberState::InCall)
                .peekable();
            others.peek().is_some() && others.all(|m| m.muted)
        })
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
            take(c.moved_at.map(|t| t + self.config.media_idle));
            take(
                c.members
                    .iter()
                    .filter_map(|m| m.rung_at)
                    .min()
                    .map(|t| t + self.config.ring_timeout),
            );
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
}
