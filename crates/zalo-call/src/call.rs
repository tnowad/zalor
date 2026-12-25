//! The 1-1 call state machine (`docs/re/calls.md` §3), transport-agnostic.
//!
//! [`CallEngine`] is sans-IO: the app feeds it user actions, `voip` controls
//! from its realtime connection, the answers to the HTTP signals it sent,
//! media events and the clock; the engine queues [`Output`]s: signals to send
//! ([`OutgoingSignal`]), commands for the media session ([`MediaCommand`],
//! normally a [`crate::relay::RelaySession`]) and events for the UI
//! ([`CallEvent`]). [`CallIo`] is the boundary the app implements to wire it
//! to `zalo-client` / `zalo-realtime`; this crate depends on neither.
//!
//! The flow follows the native engine's `EngineCore` (zcall-native), which
//! reproduces the official `ZaloCall` helper; group calls are not handled
//! (their controls surface as [`CallControl::Group`] and are ignored here).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::signal::{
    AnswerStatus, CODEC_NONE, CODEC_OPUS, CallControl, CallKind, EXTEND_DATA_NONE, EndStatus,
    ExtendData, IncomingCall, OutgoingSignal, P2pCandidate, PeerEnd, PeerMedia, RelayServer,
    RequestCallResponse, SignalCommand, Toggle, VoipControl, log_data,
};
use crate::zrtp::Role;

/// Timeouts. Defaults are `ZCallConstParam`'s and the web bundle's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallConfig {
    /// Outgoing: no `ring_ring` (or early audio) within this: unreachable
    /// (`kDefaultToRingingTimeOut`, 15 s).
    pub setup_timeout: Duration,
    /// Outgoing: ringing without an answer (`kDefaultHandshakeTimeOut`, 45 s).
    pub ring_timeout: Duration,
    /// How long an ended call id is remembered, so a re-delivered or late
    /// `request` for it does not ring again (60 s, the control age limit).
    pub ended_ttl: Duration,
    /// At most this many ended call ids are remembered.
    pub max_ended: usize,
}

impl Default for CallConfig {
    fn default() -> Self {
        Self {
            setup_timeout: Duration::from_secs(15),
            ring_timeout: Duration::from_secs(45),
            ended_ttl: Duration::from_mins(1),
            max_ended: 256,
        }
    }
}

/// Map 31 random bits to a call id the server accepts: in
/// `[1_000_000_000, 2^31 - 1)`, as the real engine's are.
pub fn call_id_from_random(r: u32) -> u32 {
    const LO: u32 = 1_000_000_000;
    const SPAN: u32 = 0x7fff_ffff - LO;
    LO + r % SPAN
}

/// Where a call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Outgoing, before the callee rings (401 / `InitZRTP` / 416).
    Calling,
    /// Outgoing, the callee's device rings.
    Ringing,
    /// Incoming, not answered yet.
    Incoming,
    /// Incoming, answered; waiting for our relay before sending 402.
    Answering,
    Connected,
}

/// Why a call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndReason {
    /// We hung up (or cancelled our outgoing call).
    Local,
    /// We declined an incoming call.
    Rejected,
    /// The peer hung up, cancelled, declined with a control or was busy.
    Peer(PeerEnd),
    /// The callee answered with a declining `answer` (status 3).
    Declined,
    /// The callee answered with another non-zero status.
    Unreachable,
    /// Outgoing: nothing rang within the setup timeout.
    NoRing,
    /// Outgoing: rang without an answer.
    NoAnswer,
    /// `requestcall` failed (status, or no servers).
    RequestFailed {
        status: i64,
        msg: String,
    },
    /// No relay answered `InitZRTP`.
    NoServer,
    /// The relay told us the call ended.
    ServerEnded,
    /// No media from the peer for too long.
    MediaTimeout,
    MediaFailed(String),
    /// Incoming call taken, declined or cancelled before we answered (another
    /// device of ours, or the caller gave up).
    HandledElsewhere,
}

/// Something for the UI.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum CallEvent {
    /// An incoming call to ring for; [`CallEngine::answer`] or
    /// [`CallEngine::reject`] it.
    Incoming(Box<IncomingCall>),
    /// Someone called while a call was running: it did not ring. Told once per call.
    Busy(Box<IncomingCall>),
    Phase {
        call_id: u32,
        phase: Phase,
    },
    PeerMedia {
        call_id: u32,
        change: PeerMedia,
    },
    /// The call is over. This replaces the engine's `bubble` update (the chat
    /// line "call, N s").
    Ended {
        call_id: u32,
        peer_id: String,
        caller: bool,
        reason: EndReason,
        /// Seconds connected; 0 if it never connected.
        duration_s: u32,
    },
}

zalo_redact::redacted_debug!(
    enum CallEvent {
        Phase,
        PeerMedia,
        Ended,
    },
    nested { Incoming, Busy }
);

/// What the media session needs (the engine's `onNegotiated` params).
#[derive(Clone, PartialEq)]
pub struct MediaParams {
    pub role: Role,
    pub call_id: u32,
    pub kind: CallKind,
    /// Our media UID (9 digits; SSRC of what we send).
    pub local_uid: u32,
    pub peer_uid: u32,
    /// The session id; its first 30 bytes are the SRTP master key || salt.
    pub sess_id: String,
    /// Other session ids the peer may have keyed its SRTP with (callee: the
    /// `request` control's `params.sessId` when it differs from `session`).
    /// The media session tries them on packets that fail with [`Self::sess_id`].
    pub alt_sess_ids: Vec<String>,
    /// Relays to probe: all of `requestcall`'s for the caller, the caller's one
    /// for the callee.
    pub servers: Vec<RelayServer>,
    pub zrtc_config: Value,
    /// The peer's P2P candidates (callee only; P2P is not implemented).
    pub peer_p2p: Vec<P2pCandidate>,
    pub muted: bool,
}

zalo_redact::redacted_debug!(struct MediaParams { call_id, local_uid, peer_uid, muted });

/// A command for the media session.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum MediaCommand {
    /// Set up for this call (keys, servers). Comes before [`Self::Prepare`].
    Negotiate(Box<MediaParams>),
    /// Send `InitZRTP` to every server; answer with
    /// [`CallEngine::on_relay_prepared`].
    Prepare,
    /// The call is up: keep `rtp_ser_ip` (the relay the callee chose; `None`:
    /// ours) and start audio.
    Start {
        rtp_ser_ip: Option<String>,
    },
    Mute(bool),
    /// Either side holds the call: send silence and no video, play nothing.
    Hold(bool),
    Stop,
}

zalo_redact::redacted_debug!(
    enum MediaCommand {
        Prepare,
        Start,
        Mute,
        Hold,
        Stop,
    },
    nested { Negotiate }
);

/// The relay chosen by `InitZRTP`.
#[derive(Clone, PartialEq, Eq)]
pub struct PreparedRelay {
    pub server: RelayServer,
    /// Our address as the relay saw it, `"ip|port"`.
    pub public_addr: Option<String>,
}

zalo_redact::redacted_debug!(
    struct PreparedRelay {}
);

/// Something the media session reports.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MediaEvent {
    /// Before the answer: the first peer audio packet.
    FirstPeerAudio,
    /// Before the answer: a second of peer audio. The `answer` control was
    /// lost; connect on our relay.
    PeerAudioStream,
    /// No peer audio for the media timeout.
    Timeout,
    /// The relay sent `EndCall` for this call.
    ServerEnded,
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum MediaEvent {
        FirstPeerAudio,
        PeerAudioStream,
        Timeout,
        ServerEnded,
        Failed,
    }
);

/// One queued output.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    Signal(OutgoingSignal),
    Media(MediaCommand),
    Event(CallEvent),
}

/// The app side of the boundary.
pub trait CallIo {
    /// Send a signal: encrypt [`OutgoingSignal::http_params`], `GET` its
    /// [`SignalCommand::path`] on the `voice_call` domain, and hand the
    /// decrypted `data` of the answer to [`CallEngine::on_response`].
    fn send_signal(&mut self, signal: OutgoingSignal);
    fn media(&mut self, command: MediaCommand);
    fn event(&mut self, event: CallEvent);
}

/// The other party, as the app knows them.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Peer {
    /// Zalo user id.
    pub id: String,
    pub name: String,
}

zalo_redact::redacted_debug!(
    struct Peer {}
);

/// Errors of user actions.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    #[error("already in a call")]
    Busy,
    #[error("no call in a state that allows this")]
    NoCall,
}

#[allow(clippy::struct_excessive_bools)]
struct Call {
    role: Role,
    id: u32,
    kind: CallKind,
    peer: Peer,
    phase: Phase,
    connected_at: Option<Instant>,
    deadline: Option<Instant>,
    /// 416 sent (caller) / 402 sent (callee).
    offered: bool,
    /// [`MediaCommand::Negotiate`] sent.
    negotiated: bool,
    sess_id: String,
    alt_sess_ids: Vec<String>,
    local_uid: u32,
    peer_uid: u32,
    /// Callee: the caller's relay.
    server: RelayServer,
    zrtc_config: Value,
    peer_p2p: Vec<P2pCandidate>,
    muted: bool,
    camera_on: bool,
    /// We hold the call.
    held: bool,
    /// The peer holds it.
    peer_held: bool,
    /// Caller of a video call: say the camera state again (12006) at this time.
    cam_repeat_at: Option<Instant>,
}

zalo_redact::redacted_debug!(struct Call { id, offered, negotiated, local_uid, peer_uid, muted, camera_on, held, peer_held });

/// The caller says its camera state again this long after connecting: the phone missed the
/// first 12006 and showed the camera as off (zcall, 2026-10).
const CAM_REPEAT: Duration = Duration::from_secs(2);

/// The call state machine. One call at a time.
#[derive(Debug, Default)]
pub struct CallEngine {
    config: CallConfig,
    call: Option<Call>,
    ended: VecDeque<(u32, Instant)>,
    out: VecDeque<Output>,
    media_rx: u64,
    media_tx: u64,
    /// The connected call has had nothing from the peer for a while.
    media_lost: bool,
    /// Calls already told as [`CallEvent::Busy`].
    missed: Vec<u32>,
}

impl CallEngine {
    pub fn new(config: CallConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn phase(&self) -> Option<Phase> {
        self.call.as_ref().map(|c| c.phase)
    }

    pub fn call_id(&self) -> Option<u32> {
        self.call.as_ref().map(|c| c.id)
    }

    pub fn poll_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// Hand every queued output to `io`.
    pub fn drain(&mut self, io: &mut impl CallIo) {
        while let Some(o) = self.out.pop_front() {
            match o {
                Output::Signal(s) => io.send_signal(s),
                Output::Media(m) => io.media(m),
                Output::Event(e) => io.event(e),
            }
        }
    }

    /// When [`Self::handle_timeout`] wants to run next.
    pub fn poll_timeout(&self) -> Option<Instant> {
        let c = self.call.as_ref()?;
        match (c.deadline, c.cam_repeat_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Packet counters for the `logendcall` record; the app updates them from
    /// the media session before the call ends.
    pub fn set_media_stats(&mut self, rx_packets: u64, tx_packets: u64) {
        self.media_rx = rx_packets;
        self.media_tx = tx_packets;
    }

    // ---- user actions ----

    /// Start an outgoing call: 401 `requestcall`.
    pub fn dial(
        &mut self,
        peer: Peer,
        kind: CallKind,
        call_id: u32,
        now: Instant,
    ) -> Result<(), CallError> {
        if self.call.is_some() {
            return Err(CallError::Busy);
        }
        self.media_rx = 0;
        self.media_tx = 0;
        self.signal(OutgoingSignal::RequestCall {
            callee_id: peer.id.clone(),
            call_id,
            codec: CODEC_NONE.into(),
            kind,
        });
        self.call = Some(Call {
            role: Role::Caller,
            id: call_id,
            kind,
            peer,
            phase: Phase::Calling,
            connected_at: None,
            deadline: Some(now + self.config.setup_timeout),
            offered: false,
            negotiated: false,
            sess_id: String::new(),
            alt_sess_ids: Vec::new(),
            local_uid: 0,
            peer_uid: 0,
            server: RelayServer::default(),
            zrtc_config: Value::Null,
            peer_p2p: Vec::new(),
            muted: false,
            camera_on: kind == CallKind::Video,
            held: false,
            peer_held: false,
            cam_repeat_at: None,
        });
        self.phase_event();
        Ok(())
    }

    /// Pick up the ringing incoming call. 402 goes out once the relay answered
    /// ([`Self::on_relay_prepared`]).
    pub fn answer(&mut self, now: Instant) -> Result<(), CallError> {
        let c = self.call.as_mut().ok_or(CallError::NoCall)?;
        if c.role != Role::Callee || c.phase != Phase::Incoming {
            return Err(CallError::NoCall);
        }
        c.phase = Phase::Answering;
        c.connected_at = Some(now);
        c.negotiated = true;
        let params = media_params(c, vec![c.server.clone()]);
        self.media(MediaCommand::Negotiate(Box::new(params)));
        self.media(MediaCommand::Prepare);
        self.phase_event();
        Ok(())
    }

    /// Decline the ringing incoming call: 402 status 3, then 406 status 160.
    pub fn reject(&mut self, now: Instant) -> Result<(), CallError> {
        let c = self.call.as_ref().ok_or(CallError::NoCall)?;
        if c.role != Role::Callee || c.phase != Phase::Incoming {
            return Err(CallError::NoCall);
        }
        let s = OutgoingSignal::Answer {
            caller_id: c.peer.id.clone(),
            call_id: c.id,
            status: AnswerStatus::Decline,
            codec: CODEC_NONE.into(),
            rtp_address: String::new(),
            rtcp_address: String::new(),
            session: c.sess_id.clone(),
            extend_data: Some(EXTEND_DATA_NONE.into()),
        };
        self.signal(s);
        self.finish(EndStatus::Declined, EndReason::Rejected, true, now);
        Ok(())
    }

    /// Hang up: 409 when connected, 405 before; an incoming call is rejected.
    pub fn hangup(&mut self, now: Instant) -> Result<(), CallError> {
        self.end_local(EndReason::Local, now)
    }

    pub fn set_muted(&mut self, muted: bool) {
        let Some(c) = self.call.as_mut() else { return };
        c.muted = muted;
        let connected = c.phase == Phase::Connected;
        // While on hold the peer goes on seeing us muted.
        let held = c.held;
        self.media(MediaCommand::Mute(muted));
        if connected && !held {
            self.conf(Toggle::Keep, Toggle::Set(muted));
        }
    }

    /// Holds or resumes a connected call: 411 / 413, and 12006 so that the peer also sees us
    /// muted and without a camera meanwhile. Returns whether anything changed.
    pub fn set_held(&mut self, held: bool) -> bool {
        let Some(c) = self
            .call
            .as_mut()
            .filter(|c| c.phase == Phase::Connected && c.held != held)
        else {
            return false;
        };
        c.held = held;
        let s = OutgoingSignal::Hold {
            to_id: c.peer.id.clone(),
            call_id: c.id,
            on: held,
        };
        let cam = if c.kind == CallKind::Video {
            Toggle::Set(c.camera_on && !held)
        } else {
            Toggle::Keep
        };
        let (mic, either) = (held || c.muted, held || c.peer_held);
        self.signal(s);
        self.conf(cam, Toggle::Set(mic));
        self.media(MediaCommand::Hold(either));
        true
    }

    /// Our camera on or off. Connected, the peer is told at once (12006 `isOnCam`); before
    /// that, the state goes out when the call connects (a video call that is answered without
    /// the camera).
    pub fn set_camera(&mut self, on: bool) {
        let Some(c) = self.call.as_mut() else { return };
        c.camera_on = on;
        if c.phase == Phase::Connected && !c.held {
            c.cam_repeat_at = None;
            self.conf(Toggle::Set(on), Toggle::Keep);
        }
    }

    /// Our screen share on or off (12064 `requestsharescreen`, connected calls only). The
    /// screen replaces the camera in the video stream; the app switches the source. Returns
    /// whether the signal went out.
    pub fn set_sharing(&mut self, sharing: bool) -> bool {
        let Some(c) = self.call.as_ref().filter(|c| c.phase == Phase::Connected) else {
            return false;
        };
        let s = OutgoingSignal::ShareScreen {
            uid_to: c.peer.id.clone(),
            call_id: c.id,
            sharing,
        };
        self.signal(s);
        true
    }

    /// Whether our camera is on in the running call.
    pub fn camera_on(&self) -> Option<bool> {
        self.call.as_ref().map(|c| c.camera_on)
    }

    // ---- inputs ----

    /// A `voip` control. `now_ms` is wall-clock milliseconds, for the age check.
    pub fn on_control(&mut self, control: VoipControl, now_ms: i64, now: Instant) {
        if control.is_stale(now_ms) {
            return;
        }
        self.prune_ended(now);
        match control.control {
            CallControl::Request(inc) => self.incoming(*inc, now),
            CallControl::RingRing { call_id } => {
                let Some(c) = self.call.as_mut() else { return };
                if !matches(c, call_id) || c.role != Role::Caller || c.phase != Phase::Calling {
                    return;
                }
                c.phase = Phase::Ringing;
                c.deadline = Some(now + self.config.ring_timeout);
                self.phase_event();
            }
            CallControl::Answer {
                call_id,
                status,
                rtp_ser_ip,
            } => {
                if let Some(id) = call_id {
                    self.remember_ended(id, now);
                }
                let Some(c) = self.call.as_ref() else { return };
                if !matches(c, call_id) {
                    return;
                }
                if c.phase == Phase::Incoming {
                    self.finish(EndStatus::Other(0), EndReason::HandledElsewhere, false, now);
                    return;
                }
                if c.role != Role::Caller || c.phase == Phase::Connected {
                    return;
                }
                match status {
                    AnswerStatus::Accept => self.connect_caller(rtp_ser_ip, now),
                    AnswerStatus::Decline => {
                        self.finish(EndStatus::Declined, EndReason::Declined, true, now);
                    }
                    AnswerStatus::Other(_) => {
                        self.finish(EndStatus::Declined, EndReason::Unreachable, true, now);
                    }
                }
            }
            CallControl::Ended { call_id, reason } => {
                if let Some(id) = call_id {
                    self.remember_ended(id, now);
                }
                let Some(c) = self.call.as_ref() else { return };
                if !matches(c, call_id) {
                    return;
                }
                if c.phase == Phase::Incoming {
                    self.finish(EndStatus::Other(0), EndReason::HandledElsewhere, false, now);
                } else {
                    self.peer_ended(EndReason::Peer(reason), now);
                }
            }
            CallControl::PeerMedia { call_id, change } => {
                let Some(c) = self.call.as_mut() else { return };
                if matches(c, call_id) {
                    let call_id = c.id;
                    if let PeerMedia::Hold { on } = change {
                        c.peer_held = on;
                        let either = on || c.held;
                        self.media(MediaCommand::Hold(either));
                    }
                    self.event(CallEvent::PeerMedia { call_id, change });
                }
            }
            CallControl::AnswerAck { .. }
            | CallControl::Group { .. }
            | CallControl::Other { .. } => {}
        }
    }

    /// The decrypted `data` of a signal's HTTP answer (the engine's
    /// `recvSignal`). Only 401 drives the state; the rest are acks.
    pub fn on_response(&mut self, command: SignalCommand, data: &Value, now: Instant) {
        if command != SignalCommand::RequestCall {
            return;
        }
        let Some(c) = self.call.as_mut() else { return };
        if c.role != Role::Caller || c.phase != Phase::Calling || !c.sess_id.is_empty() {
            return;
        }
        let r = match RequestCallResponse::parse(data) {
            Ok(r) if r.is_ok() => r,
            Ok(r) => {
                let reason = EndReason::RequestFailed {
                    status: r.status,
                    msg: r.msg,
                };
                self.finish(EndStatus::NotConnected, reason, true, now);
                return;
            }
            Err(e) => {
                let reason = EndReason::RequestFailed {
                    status: -1,
                    msg: e.to_string(),
                };
                self.finish(EndStatus::NotConnected, reason, true, now);
                return;
            }
        };
        c.sess_id = r.sess_id;
        c.local_uid = r.from_uid;
        c.peer_uid = r.to_uid;
        c.zrtc_config = r.zrtc_config;
        c.negotiated = true;
        let params = media_params(c, r.servers);
        self.media(MediaCommand::Negotiate(Box::new(params)));
        self.media(MediaCommand::Prepare);
    }

    /// The media session's `InitZRTP` result. `None`: no relay answered.
    pub fn on_relay_prepared(&mut self, relay: Option<PreparedRelay>, now: Instant) {
        let Some(c) = self.call.as_mut() else { return };
        if c.offered {
            return;
        }
        match (c.role, c.phase) {
            (Role::Caller, Phase::Calling | Phase::Ringing | Phase::Connected) => {
                let Some(relay) = relay else {
                    self.end_local(EndReason::NoServer, now).ok();
                    return;
                };
                c.offered = true;
                let p2p = public_candidate(relay.public_addr.as_deref());
                let ext = ExtendData::native(c.kind, &relay.server, p2p);
                let s = OutgoingSignal::Request {
                    callee_id: c.peer.id.clone(),
                    call_id: c.id,
                    rtp_address: relay.server.rtp_addr.clone(),
                    rtcp_address: relay.server.rtcp_addr.clone(),
                    codec: CODEC_OPUS.into(),
                    session: c.sess_id.clone(),
                    extend_data: Some(ext.to_jsoncpp()),
                };
                self.signal(s);
            }
            (Role::Callee, Phase::Answering) => {
                c.offered = true;
                let p2p = public_candidate(relay.as_ref().and_then(|r| r.public_addr.as_deref()));
                let ext = ExtendData::native_callee(c.kind, &c.server, p2p);
                let s = OutgoingSignal::Answer {
                    caller_id: c.peer.id.clone(),
                    call_id: c.id,
                    status: AnswerStatus::Accept,
                    codec: CODEC_OPUS.into(),
                    rtp_address: c.server.rtp_addr.clone(),
                    rtcp_address: c.server.rtcp_addr.clone(),
                    session: c.sess_id.clone(),
                    extend_data: Some(ext.to_jsoncpp()),
                };
                c.phase = Phase::Connected;
                let (camera_on, kind) = (c.camera_on, c.kind);
                self.signal(s);
                if relay.is_none() {
                    self.end_local(EndReason::NoServer, now).ok();
                    return;
                }
                self.media(MediaCommand::Start { rtp_ser_ip: None });
                self.phase_event();
                if kind == CallKind::Video && !camera_on {
                    self.conf(Toggle::Set(false), Toggle::Keep);
                }
            }
            _ => {}
        }
    }

    /// Whether the running call has had nothing from the peer for a while.
    pub fn set_media_lost(&mut self, lost: bool) {
        self.media_lost = lost;
    }

    pub fn on_media_event(&mut self, event: MediaEvent, now: Instant) {
        let Some(c) = self.call.as_mut() else { return };
        match event {
            MediaEvent::FirstPeerAudio => {
                if c.role == Role::Caller && c.phase == Phase::Calling {
                    c.phase = Phase::Ringing;
                    c.deadline = Some(now + self.config.ring_timeout);
                    self.phase_event();
                }
            }
            MediaEvent::PeerAudioStream => {
                if c.role == Role::Caller && matches!(c.phase, Phase::Calling | Phase::Ringing) {
                    self.connect_caller(None, now);
                }
            }
            MediaEvent::Timeout => {
                self.end_local(EndReason::MediaTimeout, now).ok();
            }
            MediaEvent::Failed(why) => {
                self.end_local(EndReason::MediaFailed(why), now).ok();
            }
            MediaEvent::ServerEnded => self.peer_ended(EndReason::ServerEnded, now),
        }
    }

    /// Run timers that are due.
    pub fn handle_timeout(&mut self, now: Instant) {
        let Some(c) = self.call.as_mut() else { return };
        if c.cam_repeat_at.is_some_and(|t| now >= t) {
            c.cam_repeat_at = None;
            let cam = c.camera_on;
            if c.phase == Phase::Connected {
                self.conf(Toggle::Set(cam), Toggle::Keep);
            }
        }
        let Some(c) = self.call.as_mut() else { return };
        let Some(d) = c.deadline else { return };
        if now < d {
            return;
        }
        c.deadline = None;
        let reason = match c.phase {
            Phase::Calling => EndReason::NoRing,
            Phase::Ringing => EndReason::NoAnswer,
            _ => return,
        };
        self.end_local(reason, now).ok();
    }

    // ---- internals ----

    fn incoming(&mut self, inc: IncomingCall, now: Instant) {
        if self.ended.iter().any(|(id, _)| *id == inc.call_id) {
            return;
        }
        if let Some(c) = &self.call {
            // A dead connected call gives way, as when the peer lost it and rings again.
            if !(self.media_lost && c.phase == Phase::Connected && c.id != inc.call_id) {
                if c.id != inc.call_id && !self.missed.contains(&inc.call_id) {
                    if self.missed.len() >= 16 {
                        self.missed.remove(0);
                    }
                    self.missed.push(inc.call_id);
                    self.event(CallEvent::Busy(Box::new(inc)));
                }
                return;
            }
            self.end_local(EndReason::MediaTimeout, now).ok();
        }
        self.media_lost = false;
        self.media_rx = 0;
        self.media_tx = 0;
        let call = Call {
            role: Role::Callee,
            id: inc.call_id,
            kind: inc.kind(),
            peer: Peer {
                id: inc.caller_id.clone(),
                name: inc.caller_name.clone(),
            },
            phase: Phase::Incoming,
            connected_at: None,
            deadline: None,
            offered: false,
            negotiated: false,
            sess_id: inc.session.clone(),
            alt_sess_ids: (!inc.params_sess_id.is_empty() && inc.params_sess_id != inc.session)
                .then(|| inc.params_sess_id.clone())
                .into_iter()
                .collect(),
            local_uid: inc.callee_uid,
            peer_uid: inc.caller_uid,
            server: inc.server.clone(),
            zrtc_config: inc.zrtc_config.clone(),
            peer_p2p: inc.extend_data.p2p.clone(),
            muted: false,
            camera_on: inc.kind() == CallKind::Video,
            held: false,
            peer_held: false,
            cam_repeat_at: None,
        };
        self.signal(OutgoingSignal::RingRing {
            caller_id: call.peer.id.clone(),
            call_id: call.id,
        });
        self.call = Some(call);
        self.event(CallEvent::Incoming(Box::new(inc)));
        self.phase_event();
    }

    fn connect_caller(&mut self, rtp_ser_ip: Option<String>, now: Instant) {
        let Some(c) = self.call.as_mut() else { return };
        c.phase = Phase::Connected;
        c.deadline = None;
        c.connected_at = Some(now);
        let s = OutgoingSignal::AnswerAck {
            callee_id: c.peer.id.clone(),
            call_id: c.id,
        };
        let video = c.kind == CallKind::Video;
        let cam = c.camera_on;
        if video {
            c.cam_repeat_at = Some(now + CAM_REPEAT);
        }
        self.media(MediaCommand::Start { rtp_ser_ip });
        self.signal(s);
        if video {
            self.conf(Toggle::Set(cam), Toggle::Keep);
        }
        self.phase_event();
    }

    fn end_local(&mut self, reason: EndReason, now: Instant) -> Result<(), CallError> {
        let c = self.call.as_ref().ok_or(CallError::NoCall)?;
        match c.phase {
            Phase::Incoming => {
                return self.reject(now);
            }
            Phase::Connected | Phase::Answering => {
                let s = OutgoingSignal::EndCall {
                    to_id: c.peer.id.clone(),
                    call_id: c.id,
                };
                let status = if c.phase == Phase::Connected {
                    EndStatus::Connected
                } else {
                    EndStatus::NotConnected
                };
                self.signal(s);
                self.finish(status, reason, true, now);
            }
            Phase::Calling | Phase::Ringing => {
                let s = OutgoingSignal::Cancel {
                    to_id: c.peer.id.clone(),
                    call_id: c.id,
                    kind: c.kind,
                };
                self.signal(s);
                self.finish(EndStatus::NotConnected, reason, true, now);
            }
        }
        Ok(())
    }

    fn peer_ended(&mut self, reason: EndReason, now: Instant) {
        let Some(c) = self.call.as_ref() else { return };
        let status = if c.phase == Phase::Connected {
            EndStatus::Connected
        } else {
            EndStatus::NotConnected
        };
        self.finish(status, reason, true, now);
    }

    fn finish(&mut self, status: EndStatus, reason: EndReason, signals: bool, now: Instant) {
        let Some(c) = self.call.take() else { return };
        self.remember_ended(c.id, now);
        if c.negotiated {
            self.media(MediaCommand::Stop);
        }
        let duration_s = connected_secs(c.phase, c.connected_at, now);
        let caller = c.role == Role::Caller;
        if signals {
            self.signal(OutgoingSignal::LogEndCall {
                call_id: c.id,
                partner_id: c.peer.id.clone(),
                status,
                log_data: log_data(self.media_rx, self.media_tx),
                duration_s,
                caller,
            });
        }
        self.event(CallEvent::Ended {
            call_id: c.id,
            peer_id: c.peer.id,
            caller,
            reason,
            duration_s,
        });
    }

    fn conf(&mut self, cam_on: Toggle, mic_muted: Toggle) {
        let Some(c) = self.call.as_ref() else { return };
        let s = OutgoingSignal::Conf {
            callee_id: c.peer.id.clone(),
            call_id: c.id,
            cam_on,
            mic_muted,
            data: String::new(),
        };
        self.signal(s);
    }

    fn remember_ended(&mut self, id: u32, now: Instant) {
        if id == 0 {
            return;
        }
        self.prune_ended(now);
        self.ended.retain(|(x, _)| *x != id);
        self.ended.push_back((id, now));
        while self.ended.len() > self.config.max_ended {
            self.ended.pop_front();
        }
    }

    fn prune_ended(&mut self, now: Instant) {
        while let Some(&(_, at)) = self.ended.front() {
            if now.saturating_duration_since(at) < self.config.ended_ttl {
                break;
            }
            self.ended.pop_front();
        }
    }

    fn phase_event(&mut self) {
        if let Some(c) = &self.call {
            let e = CallEvent::Phase {
                call_id: c.id,
                phase: c.phase,
            };
            self.event(e);
        }
    }

    fn signal(&mut self, s: OutgoingSignal) {
        self.out.push_back(Output::Signal(s));
    }

    fn media(&mut self, m: MediaCommand) {
        self.out.push_back(Output::Media(m));
    }

    fn event(&mut self, e: CallEvent) {
        self.out.push_back(Output::Event(e));
    }
}

/// `Math.round(ms / 1000)` of the connected time.
fn connected_secs(phase: Phase, at: Option<Instant>, now: Instant) -> u32 {
    match (phase, at) {
        (Phase::Connected, Some(t)) => {
            let ms = now.saturating_duration_since(t).as_millis();
            u32::try_from((ms + 500) / 1000).unwrap_or(u32::MAX)
        }
        _ => 0,
    }
}

fn matches(c: &Call, call_id: Option<u32>) -> bool {
    call_id.is_none_or(|id| id == c.id)
}

fn media_params(c: &Call, servers: Vec<RelayServer>) -> MediaParams {
    MediaParams {
        role: c.role,
        call_id: c.id,
        kind: c.kind,
        local_uid: c.local_uid,
        peer_uid: c.peer_uid,
        sess_id: c.sess_id.clone(),
        alt_sess_ids: c.alt_sess_ids.clone(),
        servers,
        zrtc_config: c.zrtc_config.clone(),
        peer_p2p: c.peer_p2p.clone(),
        muted: c.muted,
    }
}

/// `extendData.p2p` from the relay's view of us (`"ip|port"`, type 1).
fn public_candidate(public_addr: Option<&str>) -> Vec<P2pCandidate> {
    public_addr
        .and_then(|a| a.split_once('|'))
        .and_then(|(ip, port)| {
            Some(P2pCandidate {
                ip: ip.to_owned(),
                port: port.parse().ok()?,
                kind: 1,
            })
        })
        .into_iter()
        .collect()
}
