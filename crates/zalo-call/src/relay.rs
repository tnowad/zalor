//! The 1-1 media session over Zalo's relay (`docs/re/calls.md` §4), sans-IO.
//!
//! A port of the relay part of the native engine's media backend
//! (`backends/zrtc-media.js`): probe every relay with `InitZRTP` and keep the
//! fastest, ping while the peer rings, then carry SRTP audio (type 3 up,
//! type 4 down) with a Ping every 6 s and a `ReqForward` status every second.
//! The SRTP master key and salt are the first 30 bytes of the session id the
//! signalling handed out; there is no in-band key exchange.
//!
//! Video (`docs/re/calls.md` §9) rides the same relay and SRTP keys: H.264
//! frames go up as type 13 and come down as type 14, with the same SSRC as the
//! audio but a sequence and ROC of their own. RTCP feedback is plain (no
//! SRTCP): transport-cc every 50 ms and a sender report every second on the
//! audio channel (type 5), a receiver report, NACKs and PLIs on the video
//! channel (type 15). The peer's PLI / FIR become [`RelayEvent::KeyFrameRequest`],
//! and its NACKs resend the packets still in the history.
//!
//! The app owns the UDP socket and the clock: it passes received datagrams to
//! [`RelaySession::handle_datagram`], sends what [`RelaySession::poll_transmit`]
//! gives, and calls [`RelaySession::handle_timeout`] at
//! [`RelaySession::poll_timeout`].
//!
//! In a video call the session also runs the send-side rate controller
//! ([`crate::bwe::RateController`]): it notes the send time of every packet by
//! transport-wide sequence number, feeds it the peer's transport-cc and report
//! blocks, ticks it every [`RelayConfig::bwe_interval`] and reports a new rung
//! of the ladder as [`RelayEvent::VideoRung`]. Not covered: P2P, group calls,
//! DNS (servers must be IP literals).

use std::collections::{HashSet, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::bwe::{BweStats, RateController};
use crate::call::{MediaEvent, MediaParams, PreparedRelay};
use crate::quality::Sample;
use crate::rtcp::{self, Feedback, MediaKind, NackTracker, RtcpCounters, RtcpFeedback};
use crate::rtp::{AUDIO_PT, AudioRtpHeader, FRAME_SAMPLES};
use crate::signal::{CallKind, RelayServer, parse_host_port};
use crate::srtp::{self, SessionKeys};
use crate::video::{self, DELTA_PT, FEC_PT, KEY_PT, Rung, VideoPacket};
use crate::zrtp::{self, ControlBody, Packet, Role, command, msg_type};

/// The media timeout of a held call.
const HELD_TIMEOUT: Duration = Duration::from_mins(10);

/// Timings of the real engine (captures 2026-09-29).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayConfig {
    /// After the first `InitZRTP` answer, wait this long for the others.
    pub init_wait: Duration,
    /// Resend `InitZRTP` when nothing answered for this long.
    pub init_retry: Duration,
    /// `InitZRTP` sends before giving up.
    pub init_tries: u32,
    /// Ping to the relay(s).
    pub ping_interval: Duration,
    /// `ReqForward` status (sub 10).
    pub status_interval: Duration,
    /// No peer audio for this long ends the call.
    pub media_timeout: Duration,
    /// The one `ReqForward` sub 8 after start.
    pub forward_delay: Duration,
    /// Before the answer, this many peer audio packets mean the `answer`
    /// control was lost (50 = one second of 20 ms frames).
    pub early_audio_stream: u32,
    /// Send RTCP feedback (transport-cc, reports, NACK). Key frame requests
    /// ([`RelaySession::request_key_frame`]) go out either way.
    pub rtcp: bool,
    /// Transport-cc feedback period.
    pub twcc_interval: Duration,
    /// Sender / receiver report period.
    pub report_interval: Duration,
    /// At most one PLI per this.
    pub pli_min_gap: Duration,
    /// A video frame of more packets than this goes out this many packets per
    /// [`Self::video_pace`] (a 720p key frame is 30-70 packets: sent at once,
    /// a relay or a home router dropped the tail).
    pub video_burst: usize,
    pub video_pace: Duration,
    /// Sent video packets kept for the peer's NACKs.
    pub video_history: usize,
    /// Adapt the rung of our video to the path ([`crate::bwe::RateController`]; video calls
    /// only). Off: [`RelayEvent::VideoRung`] never comes and the start rung stays.
    pub bwe: bool,
    /// How often the rate controller closes a window and decides.
    pub bwe_interval: Duration,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            init_wait: Duration::from_millis(600),
            init_retry: Duration::from_secs(1),
            init_tries: 3,
            ping_interval: Duration::from_secs(6),
            status_interval: Duration::from_secs(1),
            media_timeout: Duration::from_secs(20),
            forward_delay: Duration::from_millis(200),
            early_audio_stream: 50,
            rtcp: true,
            twcc_interval: Duration::from_millis(50),
            report_interval: Duration::from_secs(1),
            pli_min_gap: Duration::from_secs(1),
            video_burst: 8,
            video_pace: Duration::from_millis(1),
            video_history: 512,
            bwe: true,
            bwe_interval: Duration::from_secs(1),
        }
    }
}

/// A datagram to send.
#[derive(Clone, PartialEq, Eq)]
pub struct Transmit {
    pub to: SocketAddr,
    pub data: Vec<u8>,
}

zalo_redact::redacted_debug!(
    struct Transmit {}
);

/// A received audio frame.
#[derive(Clone, PartialEq, Eq)]
pub struct AudioPacket {
    /// Extended sequence number, `roc << 16 | seq`: the jitter buffer index.
    pub index: u32,
    pub ssrc: u32,
    /// Opus.
    pub payload: Vec<u8>,
}

zalo_redact::redacted_debug!(struct AudioPacket { index, ssrc });

/// Why the peer needs a key frame of our video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRequest {
    /// Our video has not sent a key frame yet; frames before one are useless
    /// to the peer, so they were dropped.
    Start,
    /// The peer sent a picture loss indication.
    Pli,
    /// The peer sent a full intra request.
    Fir,
}

/// What the session reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayEvent {
    /// `InitZRTP` is over: the chosen relay, or `None` when none accepted.
    /// Give it to [`crate::call::CallEngine::on_relay_prepared`].
    Prepared(Option<PreparedRelay>),
    Audio(AudioPacket),
    /// A decrypted packet of the peer's video, for [`crate::video::FrameAssembler`].
    Video(VideoPacket),
    /// Encode the next frame of our video as a key frame.
    KeyFrameRequest(KeyRequest),
    /// For [`crate::call::CallEngine::on_media_event`].
    Media(MediaEvent),
    /// The rate controller moved our video to this rung of the ladder: encode at its size,
    /// frame rate and bitrate from now on.
    VideoRung(Rung),
}

/// Packet counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RelayStats {
    /// Audio packets sent.
    pub tx: u64,
    /// Audio packets received.
    pub rx: u64,
    /// Audio that failed SRTP authentication.
    pub rx_bad: u64,
    pub video_tx: u64,
    pub video_rx: u64,
    /// Video that failed SRTP authentication.
    pub video_rx_bad: u64,
    /// PT 100 packets of the peer's video (ignored).
    pub video_rx_fec: u64,
    /// The peer's PLI / FIR for our video.
    pub key_requests: u64,
    /// Our video packets sent again for the peer's NACKs.
    pub retransmits: u64,
    /// Of the bad audio / video packets: not RTP, or too short for a tag.
    pub rx_not_rtp: u64,
    /// Of the bad audio / video packets: SSRC other than the peer's media UID.
    pub rx_foreign_ssrc: u64,
    /// Audio / video packets seen before (dropped, not counted as bad).
    pub rx_dup: u64,
    /// Good packets that needed another key candidate or a fallback ROC.
    pub rx_rescued: u64,
    /// Datagrams from our relays of a `MsgType` (or control) we do not use.
    pub rx_other: u64,
    /// Datagrams from addresses that are not our relays (dropped).
    pub rx_foreign_addr: u64,
}

/// Where an SRTP key candidate comes from (the source, never the bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    /// [`MediaParams::sess_id`]: the 401 `sessId` (caller) or the `request`
    /// control's `session` (callee).
    Session,
    /// [`MediaParams::alt_sess_ids`]`[i]` (callee: `request.params.sessId`).
    AltSession(usize),
    /// `zrtc_config.srtpKey`.
    SrtpKey,
}

impl core::fmt::Display for KeySource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Session => f.write_str("the session id"),
            Self::AltSession(i) => write!(f, "alternate session id #{i}"),
            Self::SrtpKey => f.write_str("zrtc_config.srtpKey"),
        }
    }
}

/// Every key the peer may use, the one we send with first.
struct KeyRing {
    candidates: Vec<KeyCandidate>,
    /// The one we send with ([`RelaySession`]'s `keys`).
    active: usize,
    /// A peer packet authenticated with the active key.
    verified: bool,
}

struct KeyCandidate {
    source: KeySource,
    /// Length of the string the key came from.
    len: usize,
    keys: SessionKeys,
}

/// Why a received audio / video packet was dropped as bad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RxFail {
    /// `parse_rtp` refused it (CSRC list / extension past the end).
    NotRtp,
    /// No room for the 10-byte tag.
    TooShort,
    /// No key candidate and ROC authenticated it.
    Auth,
}

/// Bad / duplicate / unknown packets logged in detail (each kind).
const DIAG_MAX: u32 = 12;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum RelayError {
    #[error("session id too short for an SRTP key")]
    NoKey,
    #[error("session id too long for a ZRTP packet")]
    SessIdTooLong,
    #[error("no relay server with an IP address")]
    NoServers,
    #[error("not started")]
    NotStarted,
    #[error("SRTP: {0}")]
    Srtp(String),
}

/// Hex of at most the first `n` bytes.
fn hex_prefix(b: &[u8], n: usize) -> String {
    use core::fmt::Write;
    let mut s = String::new();
    for x in &b[..b.len().min(n)] {
        let _ = write!(s, "{x:02x}");
    }
    s
}

/// The ROCs to try for a packet: the guess, then the engine's fallbacks
/// (`unprotectWithTracker`: 0, guess + 1, guess - 1).
fn roc_candidates(guess: u32) -> Vec<u32> {
    let mut v = vec![guess];
    for r in [Some(0), guess.checked_add(1), guess.checked_sub(1)]
        .into_iter()
        .flatten()
    {
        if !v.contains(&r) {
            v.push(r);
        }
    }
    v
}

struct Server {
    addr: SocketAddr,
    info: RelayServer,
    token: Option<u32>,
    refused: bool,
    rtt: Duration,
    public_addr: Option<String>,
    ended: bool,
}

zalo_redact::redacted_debug!(struct Server { refused, ended });

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Probing,
    /// `InitZRTP` done, waiting for the call to start (ring ping).
    Ready,
    Started,
    Stopped,
}

zalo_redact::redacted_debug!(
    enum State {
        Idle,
        Probing,
        Ready,
        Started,
        Stopped,
    }
);

/// RFC 3711 §3.3.1 rollover-counter guess, with the engine's recovery when
/// the peer restarts its sequence.
#[derive(Debug, Default)]
struct RocTracker {
    last: Option<u16>,
    roc: u32,
}

impl RocTracker {
    fn guess(&self, seq: u16) -> u32 {
        let Some(last) = self.last else { return 0 };
        if i32::from(last) - i32::from(seq) > 0x8000 {
            return self.roc.wrapping_add(1);
        }
        if i32::from(seq) - i32::from(last) > 0x8000 && self.roc > 0 {
            return self.roc - 1;
        }
        self.roc
    }

    fn update(&mut self, seq: u16, roc: u32) {
        let Some(last) = self.last else {
            self.last = Some(seq);
            self.roc = roc;
            return;
        };
        let cur = (u64::from(self.roc) << 16) | u64::from(last);
        let new = (u64::from(roc) << 16) | u64::from(seq);
        if new > cur || cur - new > 100 {
            self.last = Some(seq);
            self.roc = roc;
        }
    }
}

/// The last [`SEEN_MAX`] packet indices, to drop duplicates.
#[derive(Debug, Default)]
struct SeenWindow {
    order: VecDeque<u64>,
    set: HashSet<u64>,
}

impl SeenWindow {
    /// `false` for an index seen recently.
    fn insert(&mut self, index: u64) -> bool {
        if !self.set.insert(index) {
            return false;
        }
        self.order.push_back(index);
        if self.order.len() > SEEN_MAX
            && let Some(old) = self.order.pop_front()
        {
            self.set.remove(&old);
        }
        true
    }
}

/// The relay media session of one call.
#[allow(clippy::struct_excessive_bools)] // independent flags of one session
pub struct RelaySession {
    cfg: RelayConfig,
    role: Role,
    call_id: u32,
    local_uid: u32,
    peer_uid: u32,
    sess_id: Vec<u8>,
    /// The keys we send with: `key_candidates[key_active]`.
    keys: SessionKeys,
    ring: KeyRing,
    diag_bad: u32,
    diag_dup: u32,
    diag_other: u32,
    servers: Vec<Server>,
    active: Option<usize>,
    state: State,
    // probing
    init_packet: Vec<u8>,
    init_sent_at: Option<Instant>,
    init_tries: u32,
    init_retry_at: Option<Instant>,
    init_finish_at: Option<Instant>,
    // timers
    ping_at: Option<Instant>,
    status_at: Option<Instant>,
    forward_at: Option<Instant>,
    last_rx: Option<Instant>,
    /// Highest audio index received, and what the peer last reported lost of ours.
    rx_highest: u64,
    reported_loss: Option<(u8, Instant)>,
    timeout_sent: bool,
    /// The call is on hold: silence from the peer is expected.
    held: bool,
    server_ended_sent: bool,
    // send
    seq: u16,
    roc: u32,
    ts: u32,
    tw_seq: u16,
    fwd_seq: u32,
    audio_octets: u64,
    // video send
    v_seq: u16,
    v_roc: u32,
    v_ts0: u32,
    v_start: Option<Instant>,
    v_key_sent: bool,
    /// Packets waiting for the pacer, with their transport-wide sequence
    /// number (`None` for a retransmission).
    v_out: VecDeque<(Option<u16>, Transmit)>,
    pace_at: Option<Instant>,
    /// Sent video datagrams by sequence number, for NACKs.
    v_history: VecDeque<(u16, Vec<u8>)>,
    // receive
    rx_roc: RocTracker,
    seen: SeenWindow,
    v_rx_roc: RocTracker,
    v_seen: SeenWindow,
    rx_second: u32,
    // RTCP
    rtcp: RtcpFeedback,
    nack: NackTracker,
    twcc_at: Option<Instant>,
    report_at: Option<Instant>,
    last_pli: Option<Instant>,
    /// `(instant, wall-clock ms)`: the clock of the RTCP times.
    wall: Option<(Instant, f64)>,
    early_rx: u32,
    // send-side rate control (video calls)
    bwe: Option<RateController>,
    bwe_at: Option<Instant>,
    /// Video packets sent since the last rate controller tick.
    v_sent_tick: u64,
    stats: RelayStats,
    out: VecDeque<Transmit>,
    events: VecDeque<RelayEvent>,
}

impl std::fmt::Debug for RelaySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelaySession")
            .field("call_id", &self.call_id)
            .field("state", &self.state)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

const SEEN_MAX: usize = 256;

/// Every key the peer may use, the one we send with first. The official rule
/// (`parseCallConfig`): a non-empty `zrtc_config.srtpKey` is the key, and the
/// session id only when it is empty. Then come the session id and the other
/// session ids as fallbacks. Duplicates and strings under 30 bytes are left
/// out.
fn key_candidates(params: &MediaParams) -> Vec<KeyCandidate> {
    let srtp_key = params
        .zrtc_config
        .get("srtpKey")
        .and_then(serde_json::Value::as_str)
        .filter(|k| !k.is_empty())
        .map(|k| (KeySource::SrtpKey, k));
    let session = std::iter::once((KeySource::Session, params.sess_id.as_str()));
    let alts = params
        .alt_sess_ids
        .iter()
        .enumerate()
        .map(|(i, s)| (KeySource::AltSession(i), s.as_str()));
    let mut out: Vec<KeyCandidate> = Vec::new();
    for (source, s) in srtp_key.into_iter().chain(session).chain(alts) {
        let Ok(master) = srtp::master_from_sess_id(s.as_bytes()) else {
            continue;
        };
        let Ok(keys) = srtp::session_keys(master) else {
            continue;
        };
        if out.iter().any(|c| c.keys == keys) {
            continue;
        }
        out.push(KeyCandidate {
            source,
            len: s.len(),
            keys,
        });
    }
    out
}

/// One line on where the keys come from and which SSRCs to expect (no key
/// bytes), plus the `zrtc_config` switches that would change the SRTP mode.
fn log_key_setup(params: &MediaParams, candidates: &[KeyCandidate]) {
    let alts: Vec<String> = candidates[1..]
        .iter()
        .map(|c| format!("{} ({} chars)", c.source, c.len))
        .collect();
    let cfg = |k: &str| {
        params
            .zrtc_config
            .get(k)
            .map_or_else(|| "-".to_owned(), ToString::to_string)
    };
    let srtp_key = match params.zrtc_config.get("srtpKey") {
        Some(serde_json::Value::String(k)) if !k.is_empty() => format!("{} chars", k.len()),
        Some(serde_json::Value::String(_)) => "empty".to_owned(),
        Some(_) => "not a string".to_owned(),
        None => "absent".to_owned(),
    };
    log::info!(
        "call {}: SRTP keys from {} ({} chars), {} fallback(s) {alts:?}; we send SSRC {} (our media uid), expect SSRC {} (peer); zrtc_config srtpMode {} srtpNoSeq {} audSrtpNoSeq {} srtpKey {srtp_key}",
        params.call_id,
        candidates[0].source,
        candidates[0].len,
        alts.len(),
        params.local_uid,
        params.peer_uid,
        cfg("srtpMode"),
        cfg("srtpNoSeq"),
        cfg("audSrtpNoSeq"),
    );
    if params.local_uid == params.peer_uid {
        log::warn!(
            "call {}: our media uid and the peer's are the same; SSRCs cannot tell the sides apart",
            params.call_id
        );
    }
}

#[allow(clippy::too_many_lines)] // one field per line
impl RelaySession {
    /// Set up from the call's [`MediaParams`]. `seq0` / `ts0` are the random
    /// initial RTP sequence number and timestamp.
    pub fn new(
        params: &MediaParams,
        cfg: RelayConfig,
        seq0: u16,
        ts0: u32,
    ) -> Result<Self, RelayError> {
        let sess_id = params.sess_id.as_bytes().to_vec();
        let key_candidates = key_candidates(params);
        let keys = key_candidates
            .first()
            .ok_or(RelayError::NoKey)?
            .keys
            .clone();
        log_key_setup(params, &key_candidates);
        let servers: Vec<Server> = params
            .servers
            .iter()
            .filter_map(|s| {
                Some(Server {
                    addr: s.rtp_socket_addr()?,
                    info: s.clone(),
                    token: None,
                    refused: false,
                    rtt: Duration::ZERO,
                    public_addr: None,
                    ended: false,
                })
            })
            .collect();
        if servers.is_empty() {
            return Err(RelayError::NoServers);
        }
        let init_packet = zrtp::build_init_zrtp_packet(
            params.role,
            params.local_uid,
            params.peer_uid,
            params.call_id,
            &sess_id,
            b"",
            0x02,
        )
        .map_err(|_| RelayError::SessIdTooLong)?;
        Ok(Self {
            cfg,
            role: params.role,
            call_id: params.call_id,
            local_uid: params.local_uid,
            peer_uid: params.peer_uid,
            sess_id,
            keys,
            ring: KeyRing {
                candidates: key_candidates,
                active: 0,
                verified: false,
            },
            diag_bad: 0,
            diag_dup: 0,
            diag_other: 0,
            servers,
            active: None,
            state: State::Idle,
            init_packet,
            init_sent_at: None,
            init_tries: 0,
            init_retry_at: None,
            init_finish_at: None,
            ping_at: None,
            status_at: None,
            forward_at: None,
            last_rx: None,
            rx_highest: 0,
            reported_loss: None,
            timeout_sent: false,
            held: false,
            server_ended_sent: false,
            seq: seq0,
            roc: 0,
            ts: ts0,
            tw_seq: 1,
            fwd_seq: 0,
            audio_octets: 0,
            // Video gets its own random start, derived from the audio's.
            v_seq: seq0.rotate_left(7) ^ 0x2b5d,
            v_roc: 0,
            v_ts0: ts0.rotate_left(16) ^ 0x6c1e_93a7,
            v_start: None,
            v_key_sent: false,
            v_out: VecDeque::new(),
            pace_at: None,
            v_history: VecDeque::new(),
            rx_roc: RocTracker::default(),
            seen: SeenWindow::default(),
            v_rx_roc: RocTracker::default(),
            v_seen: SeenWindow::default(),
            rx_second: 0,
            rtcp: RtcpFeedback::new(params.local_uid),
            nack: NackTracker::new(),
            twcc_at: None,
            report_at: None,
            last_pli: None,
            wall: None,
            early_rx: 0,
            bwe: (cfg.bwe && params.kind == CallKind::Video)
                .then(|| RateController::from_zrtc_config(&params.zrtc_config)),
            bwe_at: None,
            v_sent_tick: 0,
            stats: RelayStats::default(),
            out: VecDeque::new(),
            events: VecDeque::new(),
        })
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn peer_uid(&self) -> u32 {
        self.peer_uid
    }

    pub fn stats(&self) -> RelayStats {
        self.stats
    }

    /// The relay in use (after [`RelayEvent::Prepared`]).
    /// A sample for [`crate::quality::Monitor`].
    pub fn link_sample(&self, now: Instant) -> Sample {
        Sample {
            rx: self.stats.rx,
            highest: self.rx_highest,
            silence: self.last_rx.map(|t| now.saturating_duration_since(t)),
            // A report older than a few intervals says nothing.
            reported_loss: self
                .reported_loss
                .filter(|(_, t)| now.saturating_duration_since(*t) < Duration::from_secs(5))
                .map(|(l, _)| l),
        }
    }

    pub fn active_server(&self) -> Option<&RelayServer> {
        self.active.map(|i| &self.servers[i].info)
    }

    pub fn is_started(&self) -> bool {
        self.state == State::Started
    }

    /// The rung our video should be encoded at: `None` when the session does not adapt (a voice
    /// call, or [`RelayConfig::bwe`] off).
    pub fn video_rung(&self) -> Option<Rung> {
        self.bwe.as_ref().map(RateController::current)
    }

    /// What the rate controller saw (loss, queueing delay, steps), for logging.
    pub fn bwe_stats(&self) -> Option<BweStats> {
        self.bwe.as_ref().map(RateController::stats)
    }

    /// What the RTCP side sent (transport-cc, reports, PLI, NACK).
    pub fn rtcp_counters(&self) -> RtcpCounters {
        self.rtcp.counters
    }

    /// Anchors the clock of the RTCP sender reports to the wall clock: `now`
    /// is `wall_ms` milliseconds since 1970. Without it the reports count
    /// from the first packet (the peer only echoes the value back).
    pub fn set_wall_clock(&mut self, now: Instant, wall_ms: f64) {
        self.wall = Some((now, wall_ms));
    }

    fn ms(&mut self, now: Instant) -> f64 {
        let (at, wall) = *self.wall.get_or_insert((now, 0.0));
        if now >= at {
            wall + now.duration_since(at).as_secs_f64() * 1000.0
        } else {
            wall - at.duration_since(now).as_secs_f64() * 1000.0
        }
    }

    pub fn poll_transmit(&mut self) -> Option<Transmit> {
        self.out.pop_front()
    }

    pub fn poll_event(&mut self) -> Option<RelayEvent> {
        self.events.pop_front()
    }

    /// [`crate::call::MediaCommand::Prepare`]: `InitZRTP` to every server.
    pub fn prepare(&mut self, now: Instant) {
        if self.state != State::Idle {
            return;
        }
        self.state = State::Probing;
        self.send_init(now);
    }

    /// [`crate::call::MediaCommand::Start`]: keep the relay the peer chose
    /// (when we have a token for it), end the others and start the timers.
    pub fn start(&mut self, rtp_ser_ip: Option<&str>, now: Instant) {
        if matches!(self.state, State::Started | State::Stopped) {
            return;
        }
        if let Some(want) = rtp_ser_ip.and_then(parse_host_port)
            && let Some(i) = self
                .servers
                .iter()
                .position(|s| s.addr == want && s.token.is_some())
        {
            self.active = Some(i);
        }
        let Some(active) = self.active else {
            self.events
                .push_back(RelayEvent::Media(MediaEvent::Failed("no-server".into())));
            return;
        };
        for i in 0..self.servers.len() {
            if i != active {
                self.end_server(i);
            }
        }
        self.state = State::Started;
        self.send_ping(active);
        self.ping_at = Some(now + self.cfg.ping_interval);
        self.status_at = Some(now + self.cfg.status_interval);
        self.forward_at = Some(now + self.cfg.forward_delay);
        if self.cfg.rtcp {
            self.twcc_at = Some(now + self.cfg.twcc_interval);
            self.report_at = Some(now + self.cfg.report_interval);
        }
        if self.bwe.is_some() {
            self.bwe_at = Some(now + self.cfg.bwe_interval);
        }
        self.last_rx = Some(now);
    }

    /// [`crate::call::MediaCommand::Stop`]: `EndCall` to every relay that gave
    /// us a token.
    pub fn stop(&mut self) {
        if self.state == State::Stopped {
            return;
        }
        for i in 0..self.servers.len() {
            self.end_server(i);
        }
        self.state = State::Stopped;
        self.ping_at = None;
        self.status_at = None;
        self.forward_at = None;
        self.init_retry_at = None;
        self.init_finish_at = None;
        self.twcc_at = None;
        self.report_at = None;
        self.pace_at = None;
        self.bwe_at = None;
        self.v_out.clear();
        self.v_history.clear();
    }

    /// Send one 20 ms Opus frame (SRTP, `MsgType` 3 with the token). Its send
    /// time is not known, so the rate controller counts it for loss only; see
    /// [`Self::send_audio_at`].
    /// On hold the peer may send nothing: the media timeout waits [`HELD_TIMEOUT`] instead,
    /// and starts over when the call is resumed.
    pub fn set_held(&mut self, held: bool, now: Instant) {
        if self.held && !held && self.last_rx.is_some() {
            self.last_rx = Some(now);
        }
        self.held = held;
    }

    fn media_timeout(&self) -> Duration {
        if self.held {
            self.cfg.media_timeout.max(HELD_TIMEOUT)
        } else {
            self.cfg.media_timeout
        }
    }

    pub fn send_audio(&mut self, opus: &[u8]) -> Result<(), RelayError> {
        self.send_audio_inner(opus, None)
    }

    /// [`Self::send_audio`] at `now`: the rate controller also measures the
    /// queueing delay on it.
    pub fn send_audio_at(&mut self, opus: &[u8], now: Instant) -> Result<(), RelayError> {
        self.send_audio_inner(opus, Some(now))
    }

    fn send_audio_inner(&mut self, opus: &[u8], now: Option<Instant>) -> Result<(), RelayError> {
        if self.state != State::Started {
            return Err(RelayError::NotStarted);
        }
        let active = self.active.ok_or(RelayError::NotStarted)?;
        let token = self.servers[active].token.unwrap_or(0);
        let ssrc = self.local_uid;
        let hdr = AudioRtpHeader {
            marker: false,
            pt: AUDIO_PT,
            seq: self.seq,
            ts: self.ts,
            ssrc,
            tw_seq: Some(self.tw_seq),
        }
        .build();
        let rtp = srtp::protect_rtp(&hdr, opus, &self.keys, self.seq, ssrc, self.roc, false)
            .map_err(|e| RelayError::Srtp(e.to_string()))?;
        let data = zrtp::wrap_media_packet(msg_type::AUDIO_RTP, token, &rtp);
        if let (Some(b), Some(now)) = (self.bwe.as_mut(), now) {
            b.on_packet_sent(self.tw_seq, data.len(), now);
        }
        self.out.push_back(Transmit {
            to: self.servers[active].addr,
            data,
        });
        self.stats.tx += 1;
        self.audio_octets += opus.len() as u64;
        self.seq = self.seq.wrapping_add(1);
        if self.seq == 0 {
            self.roc = self.roc.wrapping_add(1);
        }
        self.ts = self.ts.wrapping_add(FRAME_SAMPLES);
        self.tw_seq = self.tw_seq.wrapping_add(1);
        Ok(())
    }

    /// Send one encoded frame of our video (H.264 Annex-B; `key` for an IDR
    /// with its SPS / PPS): PT 98 / 97, 90 kHz timestamps from `now`, marker
    /// on the last packet, SRTP with the call's keys, `MsgType` 13 with the
    /// token. Big frames are paced. Until a key frame went out, other frames
    /// are dropped and [`KeyRequest::Start`] is reported instead. Returns the
    /// number of packets.
    pub fn send_video_frame(
        &mut self,
        annexb: &[u8],
        key: bool,
        now: Instant,
    ) -> Result<usize, RelayError> {
        if self.state != State::Started {
            return Err(RelayError::NotStarted);
        }
        let active = self.active.ok_or(RelayError::NotStarted)?;
        if !key && !self.v_key_sent {
            self.events
                .push_back(RelayEvent::KeyFrameRequest(KeyRequest::Start));
            return Ok(0);
        }
        self.v_key_sent |= key;
        let token = self.servers[active].token.unwrap_or(0);
        let to = self.servers[active].addr;
        let ssrc = self.local_uid;
        let start = *self.v_start.get_or_insert(now);
        let ticks = now.saturating_duration_since(start).as_millis() as u64
            * u64::from(video::VIDEO_CLOCK_HZ / 1000);
        let ts = self.v_ts0.wrapping_add(ticks as u32);
        let chunks = video::packetize(annexb, video::MAX_CHUNK);
        let count = chunks.len();
        let paced = count > self.cfg.video_burst || !self.v_out.is_empty();
        for (i, chunk) in chunks.iter().enumerate() {
            let hdr = AudioRtpHeader {
                marker: i + 1 == count,
                pt: if key { KEY_PT } else { DELTA_PT },
                seq: self.v_seq,
                ts,
                ssrc,
                tw_seq: Some(self.tw_seq),
            }
            .build();
            let rtp =
                srtp::protect_rtp(&hdr, chunk, &self.keys, self.v_seq, ssrc, self.v_roc, false)
                    .map_err(|e| RelayError::Srtp(e.to_string()))?;
            let data = zrtp::wrap_media_packet(msg_type::VIDEO_RTP, token, &rtp);
            self.v_history.push_back((self.v_seq, data.clone()));
            while self.v_history.len() > self.cfg.video_history {
                self.v_history.pop_front();
            }
            let t = Transmit { to, data };
            if paced {
                self.v_out.push_back((Some(self.tw_seq), t));
            } else {
                if let Some(b) = self.bwe.as_mut() {
                    b.on_packet_sent(self.tw_seq, t.data.len(), now);
                }
                self.out.push_back(t);
            }
            self.stats.video_tx += 1;
            self.v_seq = self.v_seq.wrapping_add(1);
            if self.v_seq == 0 {
                self.v_roc = self.v_roc.wrapping_add(1);
            }
            self.tw_seq = self.tw_seq.wrapping_add(1);
        }
        self.v_sent_tick += count as u64;
        if paced && self.pace_at.is_none() {
            self.release_video(now);
        }
        Ok(count)
    }

    /// Ask the peer for a key frame of its video (PLI on the video RTCP
    /// channel), at most once per [`RelayConfig::pli_min_gap`]. Returns
    /// whether one went out.
    pub fn request_key_frame(&mut self, now: Instant) -> bool {
        if self.state != State::Started {
            return false;
        }
        if self
            .last_pli
            .is_some_and(|t| now.saturating_duration_since(t) < self.cfg.pli_min_gap)
        {
            return false;
        }
        self.last_pli = Some(now);
        let media = if self.rtcp.video.started {
            self.rtcp.video.ssrc
        } else {
            self.peer_uid
        };
        self.rtcp.counters.pli += 1;
        let pli = rtcp::build_pli(self.local_uid, media);
        self.send_rtcp(true, &pli);
        true
    }

    /// A datagram from the socket. Only relays of this call are listened to.
    pub fn handle_datagram(&mut self, from: SocketAddr, data: &[u8], now: Instant) {
        let Some(idx) = self.servers.iter().position(|s| s.addr == from) else {
            self.stats.rx_foreign_addr += 1;
            if self.stats.rx_foreign_addr <= u64::from(DIAG_MAX) {
                log::debug!(
                    "call rx: datagram from an address that is not one of our relays (MsgType {:?}, {} bytes), dropped",
                    data.first(),
                    data.len()
                );
            }
            return;
        };
        match zrtp::unwrap_packet(data) {
            Some(Packet::Control(cp)) if cp.header.msg_type == msg_type::SERVER_REPLY => {
                match cp.body {
                    ControlBody::InitReply { res, accepted } => {
                        self.on_init_reply(idx, res, accepted.as_ref(), now);
                    }
                    ControlBody::EndCall { call_id } if cp.header.cmd == command::END_CALL => {
                        let ours = call_id == 0 || self.call_id == 0 || call_id == self.call_id;
                        if self.state == State::Started
                            && Some(idx) == self.active
                            && ours
                            && !self.server_ended_sent
                        {
                            self.server_ended_sent = true;
                            self.events
                                .push_back(RelayEvent::Media(MediaEvent::ServerEnded));
                        }
                    }
                    _ => {}
                }
            }
            Some(Packet::Control(cp)) => {
                let what = format!(
                    "control MsgType {} cmd {} sub {}",
                    cp.header.msg_type, cp.header.cmd, cp.header.sub_cmd
                );
                self.note_other(&what, data.len());
            }
            Some(Packet::Media {
                msg_type: msg_type::AUDIO_RTP_DOWN,
                payload,
                ..
            }) => self.on_audio(payload, now),
            Some(Packet::Media {
                msg_type: msg_type::VIDEO_DOWN,
                payload,
                ..
            }) => self.on_video(payload, now),
            Some(Packet::Media {
                msg_type: kind @ (msg_type::VIDEO_FEC | msg_type::AUDIO_FEC),
                payload,
                ..
            }) => self.on_rtcp(kind == msg_type::VIDEO_FEC, payload, now),
            _ => {
                let what = format!("MsgType {:?}", data.first());
                self.note_other(&what, data.len());
            }
        }
    }

    /// When [`Self::handle_timeout`] wants to run.
    pub fn poll_timeout(&self) -> Option<Instant> {
        let media = match (self.state, self.last_rx, self.timeout_sent) {
            (State::Started, Some(t), false) => Some(t + self.media_timeout()),
            _ => None,
        };
        [
            self.init_retry_at,
            self.init_finish_at,
            self.ping_at,
            self.status_at,
            self.forward_at,
            self.pace_at,
            self.twcc_at,
            self.report_at,
            self.bwe_at,
            media,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub fn handle_timeout(&mut self, now: Instant) {
        if self.pace_at.is_some_and(|t| now >= t) {
            self.release_video(now);
        }
        if self.twcc_at.is_some_and(|t| now >= t) {
            self.twcc_at = Some(now + self.cfg.twcc_interval);
            for pk in self.rtcp.twcc_packets() {
                self.send_rtcp(false, &pk);
            }
        }
        if self.report_at.is_some_and(|t| now >= t) {
            self.report_at = Some(now + self.cfg.report_interval);
            let ms = self.ms(now);
            let audio =
                self.rtcp
                    .audio_report(ms, self.ts, self.stats.tx as u32, self.audio_octets as u32);
            self.send_rtcp(false, &audio);
            if let Some(v) = self.rtcp.video_report(ms) {
                self.send_rtcp(true, &v);
            }
        }
        if self.bwe_at.is_some_and(|t| now >= t) {
            self.bwe_at = Some(now + self.cfg.bwe_interval);
            let sending = std::mem::take(&mut self.v_sent_tick) > 0;
            if let Some(b) = self.bwe.as_mut() {
                b.tick(now, sending);
                while let Some(r) = b.poll_change() {
                    self.events.push_back(RelayEvent::VideoRung(r));
                }
            }
        }
        if self.init_finish_at.is_some_and(|t| now >= t) {
            self.finish_init(now);
        }
        if self.init_retry_at.is_some_and(|t| now >= t) {
            if self.servers.iter().any(|s| s.token.is_some() || s.refused) {
                self.init_retry_at = None;
            } else if self.init_tries >= self.cfg.init_tries {
                self.finish_init(now);
            } else {
                self.send_init(now);
            }
        }
        if self.ping_at.is_some_and(|t| now >= t) {
            self.ping_at = Some(now + self.cfg.ping_interval);
            match (self.state, self.active) {
                (State::Started, Some(a)) => self.send_ping(a),
                (State::Ready, _) => {
                    for i in 0..self.servers.len() {
                        if self.servers[i].token.is_some() && !self.servers[i].ended {
                            self.send_ping(i);
                        }
                    }
                }
                _ => {}
            }
        }
        if let (Some(t), Some(a)) = (self.status_at, self.active)
            && now >= t
        {
            self.status_at = Some(now + self.cfg.status_interval);
            let rx = std::mem::take(&mut self.rx_second);
            let payload = zrtp::req_forward_status(rx, 0, 0);
            let seq = self.fwd_seq;
            self.fwd_seq = self.fwd_seq.wrapping_add(1);
            self.send_forward(a, 10, &payload, seq);
        }
        if let (Some(t), Some(a)) = (self.forward_at, self.active)
            && now >= t
        {
            self.forward_at = None;
            self.send_forward(a, 8, &[4, 0, 0, 0, 0, 0, 0, 0], 0);
        }
        if self.state == State::Started
            && !self.timeout_sent
            && self
                .last_rx
                .is_some_and(|t| now.saturating_duration_since(t) >= self.media_timeout())
        {
            self.timeout_sent = true;
            self.events
                .push_back(RelayEvent::Media(MediaEvent::Timeout));
        }
    }

    // ---- internals ----

    fn send_init(&mut self, now: Instant) {
        self.init_tries += 1;
        self.init_sent_at = Some(now);
        for s in &self.servers {
            if s.token.is_none() && !s.refused {
                self.out.push_back(Transmit {
                    to: s.addr,
                    data: self.init_packet.clone(),
                });
            }
        }
        self.init_retry_at = Some(now + self.cfg.init_retry);
    }

    fn on_init_reply(
        &mut self,
        idx: usize,
        res: u32,
        accepted: Option<&zrtp::InitAccept<'_>>,
        now: Instant,
    ) {
        if self.state != State::Probing {
            return;
        }
        let s = &mut self.servers[idx];
        if s.token.is_some() || s.refused {
            return;
        }
        match (res, accepted) {
            (0, Some(a)) => {
                s.token = Some(a.server_token);
                s.rtt = self
                    .init_sent_at
                    .map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
                s.public_addr = a.public_addr.map(zrtp::latin1);
            }
            _ => s.refused = true,
        }
        let answered = self
            .servers
            .iter()
            .filter(|s| s.token.is_some() || s.refused)
            .count();
        if answered >= self.servers.len() {
            self.finish_init(now);
        } else if self.init_finish_at.is_none() {
            self.init_finish_at = Some(now + self.cfg.init_wait);
        }
    }

    fn finish_init(&mut self, now: Instant) {
        if self.state != State::Probing {
            return;
        }
        self.init_retry_at = None;
        self.init_finish_at = None;
        let best = self
            .servers
            .iter()
            .enumerate()
            .filter(|(_, s)| s.token.is_some())
            .min_by_key(|(_, s)| s.rtt)
            .map(|(i, _)| i);
        self.active = best;
        let prepared = best.map(|i| PreparedRelay {
            server: self.servers[i].info.clone(),
            public_addr: self.servers[i].public_addr.clone(),
        });
        if prepared.is_some() {
            self.state = State::Ready;
            self.ping_at = Some(now + self.cfg.ping_interval);
        } else {
            self.state = State::Stopped;
        }
        self.events.push_back(RelayEvent::Prepared(prepared));
    }

    fn send_ping(&mut self, i: usize) {
        let Some(token) = self.servers[i].token else {
            return;
        };
        if let Ok(data) = zrtp::build_ping_packet(self.local_uid, token, &self.sess_id) {
            self.out.push_back(Transmit {
                to: self.servers[i].addr,
                data,
            });
        }
    }

    fn send_forward(&mut self, i: usize, sub_cmd: u8, payload: &[u8], seq: u32) {
        let token = self.servers[i].token.unwrap_or(0);
        let data = zrtp::build_req_forward_packet(self.local_uid, token, seq, sub_cmd, payload);
        self.out.push_back(Transmit {
            to: self.servers[i].addr,
            data,
        });
    }

    fn end_server(&mut self, i: usize) {
        let s = &mut self.servers[i];
        let Some(token) = s.token else { return };
        if s.ended {
            return;
        }
        s.ended = true;
        let data = zrtp::build_end_call_packet(self.local_uid, token, self.call_id);
        self.out.push_back(Transmit { to: s.addr, data });
    }

    /// Pacer: the next burst of queued video.
    fn release_video(&mut self, now: Instant) {
        for _ in 0..self.cfg.video_burst.max(1) {
            let Some((tw, t)) = self.v_out.pop_front() else {
                break;
            };
            if let (Some(b), Some(tw)) = (self.bwe.as_mut(), tw) {
                b.on_packet_sent(tw, t.data.len(), now);
            }
            self.out.push_back(t);
        }
        self.pace_at = (!self.v_out.is_empty()).then(|| now + self.cfg.video_pace);
    }

    /// One RTCP compound to the relay in use: type 15 (video) or 5 (audio),
    /// with the token, plain.
    fn send_rtcp(&mut self, video: bool, payload: &[u8]) {
        let Some(a) = self.active else { return };
        let Some(token) = self.servers[a].token else {
            return;
        };
        let t = if video {
            msg_type::VIDEO_FEC
        } else {
            msg_type::AUDIO_FEC
        };
        self.out.push_back(Transmit {
            to: self.servers[a].addr,
            data: zrtp::wrap_media_packet(t, token, payload),
        });
    }

    /// RTCP from the peer (through the relay, 5-byte header removed).
    fn on_rtcp(&mut self, video: bool, buf: &[u8], now: Instant) {
        if self.state != State::Started {
            return;
        }
        let ms = self.ms(now);
        let kind = if video {
            MediaKind::Video
        } else {
            MediaKind::Audio
        };
        self.rtcp.on_rtcp(kind, buf, ms);
        self.bwe_rtcp(buf, now);
        if let Some(lost) = rtcp::reported_loss(buf, self.local_uid) {
            self.reported_loss = Some((lost, now));
        }
        if !video {
            return;
        }
        for fb in rtcp::parse_feedback(buf) {
            match fb {
                Feedback::Pli { media, .. } | Feedback::Fir { media, .. }
                    if media == self.local_uid =>
                {
                    self.stats.key_requests += 1;
                    let why = if matches!(fb, Feedback::Pli { .. }) {
                        KeyRequest::Pli
                    } else {
                        KeyRequest::Fir
                    };
                    self.events.push_back(RelayEvent::KeyFrameRequest(why));
                }
                Feedback::Nack { media, seqs, .. } if media == self.local_uid => {
                    for seq in seqs.into_iter().take(64) {
                        let Some((_, data)) = self.v_history.iter().find(|(s, _)| *s == seq) else {
                            continue;
                        };
                        let t = Transmit {
                            to: self.servers[self.active.unwrap_or(0)].addr,
                            data: data.clone(),
                        };
                        if self.v_out.is_empty() {
                            self.out.push_back(t);
                        } else {
                            self.v_out.push_back((None, t));
                        }
                        self.stats.retransmits += 1;
                    }
                }
                _ => {}
            }
        }
    }

    /// The rate controller's part of a compound RTCP packet from the peer:
    /// transport-cc (RTPFB fmt 15) about our packets, and the report blocks of
    /// SR / RR whose SSRC is ours. Stops at the first malformed header.
    fn bwe_rtcp(&mut self, buf: &[u8], now: Instant) {
        let local = self.local_uid;
        let Some(b) = self.bwe.as_mut() else { return };
        let be32 = |p: &[u8], o: usize| u32::from_be_bytes([p[o], p[o + 1], p[o + 2], p[o + 3]]);
        let mut o = 0;
        while o + 8 <= buf.len() {
            if buf[o] >> 6 != 2 {
                break;
            }
            let len = (usize::from(u16::from_be_bytes([buf[o + 2], buf[o + 3]])) + 1) * 4;
            let Some(pkt) = buf.get(o..o + len) else {
                break;
            };
            let count = usize::from(pkt[0] & 0x1f);
            match pkt[1] {
                rtcp::PT_RTPFB if count == 15 => {
                    if let Ok(fb) = rtcp::parse_twcc(pkt)
                        && fb.sender_ssrc != local
                    {
                        b.on_twcc(&fb, now);
                    }
                }
                pt @ (rtcp::PT_SR | rtcp::PT_RR) => {
                    let first = if pt == rtcp::PT_SR { 28 } else { 8 };
                    for i in 0..count {
                        let Some(blk) = pkt.get(first + 24 * i..first + 24 * (i + 1)) else {
                            break;
                        };
                        if be32(blk, 0) == local {
                            b.on_report_block(blk[4], now);
                        }
                    }
                }
                _ => {}
            }
            o += len;
        }
    }

    /// Authenticate and decrypt a peer packet: the active key at the guessed
    /// ROC, then the engine's fallback ROCs, then the other key candidates.
    /// The first packet to authenticate with another candidate, while the
    /// active key never did, makes that candidate the active key, for what we
    /// send too: the peer keyed both directions with it.
    fn unprotect_rx(&mut self, rtp: &[u8], guess: u32) -> Result<(srtp::Unprotected, u32), RxFail> {
        let p = srtp::parse_rtp(rtp).ok_or(RxFail::NotRtp)?;
        if p.payload.len() < srtp::AUTH_TAG_LEN {
            return Err(RxFail::TooShort);
        }
        let rocs = roc_candidates(guess);
        let order = std::iter::once(self.ring.active)
            .chain((0..self.ring.candidates.len()).filter(|&i| i != self.ring.active));
        for (n, ki) in order.enumerate() {
            let tries = if n == 0 {
                &rocs[..]
            } else {
                &rocs[..rocs.len().min(2)]
            };
            let found = tries.iter().find_map(|&roc| {
                srtp::unprotect_rtp(rtp, &self.ring.candidates[ki].keys, roc).map(|u| (u, roc))
            });
            let Some((u, roc)) = found else { continue };
            if n > 0 || roc != guess {
                self.stats.rx_rescued += 1;
                if self.stats.rx_rescued <= u64::from(DIAG_MAX) {
                    log::debug!(
                        "call {} rx: seq {} authenticated with {} at ROC {roc} (guessed {guess})",
                        self.call_id,
                        u.seq,
                        self.ring.candidates[ki].source
                    );
                }
            }
            if n == 0 {
                self.ring.verified = true;
            } else if !self.ring.verified {
                log::info!(
                    "call {}: the peer's packets authenticate with {} and not with {}: using it both ways",
                    self.call_id,
                    self.ring.candidates[ki].source,
                    self.ring.candidates[self.ring.active].source
                );
                self.ring.active = ki;
                self.keys = self.ring.candidates[ki].keys.clone();
                self.ring.verified = true;
            }
            return Ok((u, roc));
        }
        Err(RxFail::Auth)
    }

    /// Where the keys we send with come from.
    pub fn key_source(&self) -> KeySource {
        self.ring.candidates[self.ring.active].source
    }

    fn ssrc_note(&self, rtp: &[u8]) -> &'static str {
        match rtp
            .get(8..12)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        {
            None => "no SSRC",
            Some(x) if x == self.peer_uid => "the peer's media uid",
            Some(x) if x == self.local_uid => "OUR media uid",
            Some(_) => "neither media uid",
        }
    }

    /// Counts and, for the first [`DIAG_MAX`], logs a dropped audio / video
    /// packet: type, length, the RTP fixed header (never the payload), why.
    fn note_bad(&mut self, kind: u8, rtp: &[u8], why: RxFail) {
        if matches!(why, RxFail::NotRtp | RxFail::TooShort) {
            self.stats.rx_not_rtp += 1;
        }
        let ssrc = self.ssrc_note(rtp);
        if ssrc != "the peer's media uid" {
            self.stats.rx_foreign_ssrc += 1;
        }
        if self.diag_bad >= DIAG_MAX {
            return;
        }
        self.diag_bad += 1;
        let reason = match why {
            RxFail::NotRtp => "not RTP (header runs past the end)",
            RxFail::TooShort => "too short for the SRTP tag",
            RxFail::Auth => "SRTP authentication failed with every key and ROC",
        };
        log::debug!(
            "call {} rx bad #{}: MsgType {kind}, {} bytes, RTP header {} (PT {}, SSRC is {ssrc}), {reason}; active key {} ({} candidate(s), verified {})",
            self.call_id,
            self.diag_bad,
            rtp.len() + 1,
            hex_prefix(rtp, 12),
            rtp.get(1).map_or(0, |b| b & 0x7f),
            self.ring.candidates[self.ring.active].source,
            self.ring.candidates.len(),
            self.ring.verified,
        );
    }

    fn note_dup(&mut self, kind: u8, rtp: &[u8]) {
        self.stats.rx_dup += 1;
        if self.diag_dup < DIAG_MAX {
            self.diag_dup += 1;
            log::debug!(
                "call {} rx: replayed packet dropped: MsgType {kind}, {} bytes, RTP header {}",
                self.call_id,
                rtp.len() + 1,
                hex_prefix(rtp, 12)
            );
        }
    }

    fn note_other(&mut self, what: &str, len: usize) {
        self.stats.rx_other += 1;
        if self.diag_other < DIAG_MAX {
            self.diag_other += 1;
            log::debug!(
                "call {} rx: {what} ({len} bytes) from the relay, not used",
                self.call_id
            );
        }
    }

    fn on_video(&mut self, rtp: &[u8], now: Instant) {
        if rtp.len() < 12 || self.state != State::Started {
            return;
        }
        let pt = rtp[1] & 0x7f;
        if pt == FEC_PT {
            // Its own sequence on the same SSRC: keep it out of the ROC, NACK
            // and reception statistics of the picture stream.
            self.stats.video_rx_fec += 1;
            return;
        }
        let seq = u16::from_be_bytes([rtp[2], rtp[3]]);
        let guess = self.v_rx_roc.guess(seq);
        let (p, roc) = match self.unprotect_rx(rtp, guess) {
            Ok(ok) => ok,
            Err(why) => {
                self.stats.video_rx_bad += 1;
                self.note_bad(msg_type::VIDEO_DOWN, rtp, why);
                return;
            }
        };
        self.v_rx_roc.update(seq, roc);
        let index = (u64::from(roc) << 16) | u64::from(seq);
        if !self.v_seen.insert(index) {
            self.note_dup(msg_type::VIDEO_DOWN, rtp);
            return;
        }
        self.stats.video_rx += 1;
        let ms = self.ms(now);
        self.rtcp.on_rtp(MediaKind::Video, rtp, ms);
        if self.cfg.rtcp
            && let Some(req) = self.nack.note(p.ssrc, seq, ms)
        {
            self.rtcp.counters.nack += 1;
            let nack = rtcp::build_nack(self.local_uid, req.ssrc, &req.seqs);
            self.send_rtcp(true, &nack);
        }
        self.events.push_back(RelayEvent::Video(VideoPacket {
            index,
            ts: u32::from_be_bytes([rtp[4], rtp[5], rtp[6], rtp[7]]),
            pt,
            marker: rtp[1] & 0x80 != 0,
            ssrc: p.ssrc,
            payload: p.payload,
        }));
    }

    fn on_audio(&mut self, rtp: &[u8], now: Instant) {
        if rtp.len() < 12 || matches!(self.state, State::Idle | State::Stopped) {
            return;
        }
        let seq = u16::from_be_bytes([rtp[2], rtp[3]]);
        let guess = self.rx_roc.guess(seq);
        let (p, roc) = match self.unprotect_rx(rtp, guess) {
            Ok(ok) => ok,
            Err(why) => {
                self.stats.rx_bad += 1;
                self.note_bad(msg_type::AUDIO_RTP_DOWN, rtp, why);
                return;
            }
        };
        self.rx_roc.update(seq, roc);
        self.last_rx = Some(now);
        let index = (roc << 16) | u32::from(seq);
        self.rx_highest = self.rx_highest.max(u64::from(index));
        if !self.seen.insert(u64::from(index)) {
            self.note_dup(msg_type::AUDIO_RTP_DOWN, rtp);
            return;
        }
        if self.state == State::Started {
            let ms = self.ms(now);
            self.rtcp.on_rtp(MediaKind::Audio, rtp, ms);
        }
        self.stats.rx += 1;
        self.rx_second += 1;
        if self.state != State::Started {
            self.early_rx += 1;
            if self.early_rx == 1 {
                self.events
                    .push_back(RelayEvent::Media(MediaEvent::FirstPeerAudio));
            } else if self.early_rx == self.cfg.early_audio_stream {
                self.events
                    .push_back(RelayEvent::Media(MediaEvent::PeerAudioStream));
            }
        }
        self.events.push_back(RelayEvent::Audio(AudioPacket {
            index,
            ssrc: p.ssrc,
            payload: p.payload,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::RocTracker;

    #[test]
    fn roc_wraps_forward_and_back() {
        let mut t = RocTracker::default();
        assert_eq!(t.guess(65_530), 0);
        t.update(65_530, 0);
        assert_eq!(t.guess(3), 1);
        t.update(3, 1);
        // a late packet from before the wrap
        assert_eq!(t.guess(65_534), 0);
        // the tracker does not move back for it
        t.update(65_534, 0);
        assert_eq!(t.guess(10), 1);
    }
}
