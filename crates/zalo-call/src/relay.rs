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

mod types;
pub use types::*;
mod receive;
mod send;

use std::collections::{HashSet, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::bwe::{BweStats, RateController};
use crate::call::{MediaEvent, MediaParams};
use crate::quality::Sample;
use crate::rtcp::{NackTracker, RtcpCounters, RtcpFeedback};
use crate::signal::{CallKind, RelayServer, parse_host_port};
use crate::srtp::{self, SessionKeys};
use crate::video::Rung;
use crate::zrtp::{self, Role};

/// The media timeout of a held call.
const HELD_TIMEOUT: Duration = Duration::from_mins(10);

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
    /// On hold the peer may send nothing: the media timeout waits `HELD_TIMEOUT` instead,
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

    /// Our address changed: ping at once, so that the relay learns where to send.
    pub fn network_changed(&mut self, now: Instant) {
        if self.ping_at.is_some() {
            self.ping_at = Some(now);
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
                if let Some(on) = b.poll_pause() {
                    self.events.push_back(RelayEvent::VideoHeld(on));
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
