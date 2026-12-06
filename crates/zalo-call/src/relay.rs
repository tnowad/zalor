//! The 1-1 media session over Zalo's relay (`docs/re/calls.md` §4), sans-IO.
//!
//! A port of the relay part of the native engine's media backend
//! (`backends/zrtc-media.js`): probe every relay with `InitZRTP` and keep the
//! fastest, ping while the peer rings, then carry SRTP audio (type 3 up,
//! type 4 down) with a Ping every 6 s and a `ReqForward` status every second.
//! The SRTP master key and salt are the first 30 bytes of the session id the
//! signalling handed out; there is no in-band key exchange.
//!
//! The app owns the UDP socket and the clock: it passes received datagrams to
//! [`RelaySession::handle_datagram`], sends what [`RelaySession::poll_transmit`]
//! gives, and calls [`RelaySession::handle_timeout`] at
//! [`RelaySession::poll_timeout`]. Not covered: P2P, video, RTCP feedback,
//! group calls, DNS (servers must be IP literals).

use std::collections::{HashSet, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::call::{MediaEvent, MediaParams, PreparedRelay};
use crate::rtp::{AUDIO_PT, AudioRtpHeader, FRAME_SAMPLES};
use crate::signal::{RelayServer, parse_host_port};
use crate::srtp::{self, SessionKeys};
use crate::zrtp::{self, ControlBody, Packet, Role, command, msg_type};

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
        }
    }
}

/// A datagram to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transmit {
    pub to: SocketAddr,
    pub data: Vec<u8>,
}

/// A received audio frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioPacket {
    /// Extended sequence number, `roc << 16 | seq`: the jitter buffer index.
    pub index: u32,
    pub ssrc: u32,
    /// Opus.
    pub payload: Vec<u8>,
}

/// What the session reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayEvent {
    /// `InitZRTP` is over: the chosen relay, or `None` when none accepted.
    /// Give it to [`crate::call::CallEngine::on_relay_prepared`].
    Prepared(Option<PreparedRelay>),
    Audio(AudioPacket),
    /// For [`crate::call::CallEngine::on_media_event`].
    Media(MediaEvent),
}

/// Packet counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RelayStats {
    pub tx: u64,
    pub rx: u64,
    /// Audio that failed SRTP authentication.
    pub rx_bad: u64,
}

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

#[derive(Debug)]
struct Server {
    addr: SocketAddr,
    info: RelayServer,
    token: Option<u32>,
    refused: bool,
    rtt: Duration,
    public_addr: Option<String>,
    ended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Probing,
    /// `InitZRTP` done, waiting for the call to start (ring ping).
    Ready,
    Started,
    Stopped,
}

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

/// The relay media session of one call.
pub struct RelaySession {
    cfg: RelayConfig,
    role: Role,
    call_id: u32,
    local_uid: u32,
    peer_uid: u32,
    sess_id: Vec<u8>,
    keys: SessionKeys,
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
    timeout_sent: bool,
    server_ended_sent: bool,
    // send
    seq: u16,
    roc: u32,
    ts: u32,
    tw_seq: u16,
    fwd_seq: u32,
    // receive
    rx_roc: RocTracker,
    seen: VecDeque<u32>,
    seen_set: HashSet<u32>,
    rx_second: u32,
    early_rx: u32,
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
        let master = srtp::master_from_sess_id(&sess_id).map_err(|_| RelayError::NoKey)?;
        let keys = srtp::session_keys(master).map_err(|e| RelayError::Srtp(e.to_string()))?;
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
            timeout_sent: false,
            server_ended_sent: false,
            seq: seq0,
            roc: 0,
            ts: ts0,
            tw_seq: 1,
            fwd_seq: 0,
            rx_roc: RocTracker::default(),
            seen: VecDeque::new(),
            seen_set: HashSet::new(),
            rx_second: 0,
            early_rx: 0,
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
    pub fn active_server(&self) -> Option<&RelayServer> {
        self.active.map(|i| &self.servers[i].info)
    }

    pub fn is_started(&self) -> bool {
        self.state == State::Started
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
    }

    /// Send one 20 ms Opus frame (SRTP, `MsgType` 3 with the token).
    pub fn send_audio(&mut self, opus: &[u8]) -> Result<(), RelayError> {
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
        self.out.push_back(Transmit {
            to: self.servers[active].addr,
            data,
        });
        self.stats.tx += 1;
        self.seq = self.seq.wrapping_add(1);
        if self.seq == 0 {
            self.roc = self.roc.wrapping_add(1);
        }
        self.ts = self.ts.wrapping_add(FRAME_SAMPLES);
        self.tw_seq = self.tw_seq.wrapping_add(1);
        Ok(())
    }

    /// A datagram from the socket. Only relays of this call are listened to.
    pub fn handle_datagram(&mut self, from: SocketAddr, data: &[u8], now: Instant) {
        let Some(idx) = self.servers.iter().position(|s| s.addr == from) else {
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
            Some(Packet::Media {
                msg_type: msg_type::AUDIO_RTP_DOWN,
                payload,
                ..
            }) => self.on_audio(payload, now),
            _ => {}
        }
    }

    /// When [`Self::handle_timeout`] wants to run.
    pub fn poll_timeout(&self) -> Option<Instant> {
        let media = match (self.state, self.last_rx, self.timeout_sent) {
            (State::Started, Some(t), false) => Some(t + self.cfg.media_timeout),
            _ => None,
        };
        [
            self.init_retry_at,
            self.init_finish_at,
            self.ping_at,
            self.status_at,
            self.forward_at,
            media,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub fn handle_timeout(&mut self, now: Instant) {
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
                .is_some_and(|t| now.saturating_duration_since(t) >= self.cfg.media_timeout)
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

    fn on_audio(&mut self, rtp: &[u8], now: Instant) {
        if rtp.len() < 12 || matches!(self.state, State::Idle | State::Stopped) {
            return;
        }
        let seq = u16::from_be_bytes([rtp[2], rtp[3]]);
        let roc = self.rx_roc.guess(seq);
        let Some(p) = srtp::unprotect_rtp(rtp, &self.keys, roc) else {
            self.stats.rx_bad += 1;
            return;
        };
        self.rx_roc.update(seq, roc);
        self.last_rx = Some(now);
        let index = (roc << 16) | u32::from(seq);
        if !self.seen_set.insert(index) {
            return;
        }
        self.seen.push_back(index);
        if self.seen.len() > SEEN_MAX
            && let Some(old) = self.seen.pop_front()
        {
            self.seen_set.remove(&old);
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
