//! The screen share peer of a group call (`docs/re/calls.md` §9.8, §10.5 "Screen"), sans-IO like
//! [`crate::group_media::GroupSession`].
//!
//! The helper shares a screen on a **second peer** next to the one that carries our audio and
//! camera: its own UDP socket, an `InitZRTP` of its own (cmd 12, sub 4, extra `[0, 0xff, 1, 0]`),
//! a `ZaviPing` without extra, and the screen's video with SSRC = the `shareScreenId` that 12044's
//! answer names. The packet builders are checked against zcall's vectors
//! ([`crate::zrtp::build_share_init_zrtp_packet`]); everything else here is **inferred (not
//! captured)**:
//!
//! - the control header's UID of the share packets is the share UID;
//! - the peer talks to the SFU our own session joined;
//! - the video uses the group's SRTP key, PT 98 / 97 and the same extensions as our camera, with
//!   SSRC (and SRTP context) = the share UID;
//! - the `ZaviPing` period is the group's (5 s);
//! - stopping sends `EndCall` under the share UID, after 12044's status 0.
//!
//! A refused or unanswered `InitZRTP` is reported as [`ShareEvent::Prepared`]`(false)`: the app
//! then shares on the camera stream instead.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::group_call::GroupMediaParams;
use crate::group_media::{DEFAULT_SFU_BYTE0, GroupMediaConfig, Transmit, derive_keys};
use crate::rtp::{GroupVideoRtpHeader, SfuExt};
use crate::signal::RelayServer;
use crate::srtp::{self, SessionKeys};
use crate::video::{DELTA_PT, KEY_PT, MAX_CHUNK, packetize};
use crate::zrtp::{self, ControlBody, Packet, command, msg_type};

/// What the share peer reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareEvent {
    /// `InitZRTP` done: the SFU took the share peer (`true`), or nobody answered / it refused.
    Prepared(bool),
    /// Someone asked for a key frame of the screen (PLI / FIR naming the share SSRC).
    KeyFrameRequest,
}

/// Counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShareStats {
    pub video_tx: u64,
}

#[derive(Debug)]
struct Init {
    tries: u32,
    next_retry: Instant,
}

/// The screen share peer.
pub struct ShareSession {
    cfg: GroupMediaConfig,
    call_id: u32,
    share_id: u32,
    session: Vec<u8>,
    server: RelayServer,
    addr: SocketAddr,
    keys: Option<SessionKeys>,
    no_seq: bool,
    sfu: Option<SfuExt>,
    init: Option<Init>,
    token: Option<u32>,
    started: bool,
    stopped: bool,
    v_seq: u16,
    v_roc: u32,
    tw_seq: u16,
    layer_seq: u16,
    next_ping: Option<Instant>,
    paced: VecDeque<Transmit>,
    next_pace: Option<Instant>,
    transmits: VecDeque<Transmit>,
    events: VecDeque<ShareEvent>,
    stats: ShareStats,
    wall: (Instant, f64),
}

zalo_redact::redacted_debug!(struct ShareSession { call_id, share_id, no_seq, started, stopped, v_seq, v_roc, tw_seq, layer_seq });

impl ShareSession {
    /// A peer for `share_id` on `server` (reachable at `addr`), of the group call `params`
    /// describe; `seq` is the first video sequence number.
    pub(crate) fn new(
        params: &GroupMediaParams,
        server: &RelayServer,
        addr: SocketAddr,
        share_id: u32,
        cfg: GroupMediaConfig,
        sfu: Option<SfuExt>,
        seq: u16,
    ) -> Result<Self, crate::group_media::GroupMediaError> {
        if share_id == 0 {
            return Err(crate::group_media::GroupMediaError::NoUid);
        }
        Ok(Self {
            cfg,
            call_id: params.call_id,
            share_id,
            session: params.setting.session.as_bytes().to_vec(),
            server: server.clone(),
            addr,
            keys: derive_keys(&params.setting),
            no_seq: params.setting.no_seq().0,
            sfu,
            init: None,
            token: None,
            started: false,
            stopped: false,
            v_seq: seq,
            v_roc: 0,
            tw_seq: 1,
            layer_seq: 0,
            next_ping: None,
            paced: VecDeque::new(),
            next_pace: None,
            transmits: VecDeque::new(),
            events: VecDeque::new(),
            stats: ShareStats::default(),
            wall: (Instant::now(), 0.0),
        })
    }

    /// The share UID: our SSRC on this peer.
    pub fn share_id(&self) -> u32 {
        self.share_id
    }

    pub fn server(&self) -> &RelayServer {
        &self.server
    }

    /// Anchors the wall clock: `unix_ms` at `now`.
    pub fn set_wall_clock(&mut self, now: Instant, unix_ms: f64) {
        self.wall = (now, unix_ms);
    }

    fn wall_ms(&self, now: Instant) -> f64 {
        self.wall.1 + now.saturating_duration_since(self.wall.0).as_secs_f64() * 1000.0
    }

    /// Media is flowing (the peer was accepted and [`Self::start`] ran).
    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn stats(&self) -> ShareStats {
        self.stats
    }

    pub fn poll_transmit(&mut self) -> Option<Transmit> {
        self.transmits.pop_front()
    }

    pub fn poll_event(&mut self) -> Option<ShareEvent> {
        self.events.pop_front()
    }

    pub fn poll_timeout(&self) -> Option<Instant> {
        [
            self.init.as_ref().map(|i| i.next_retry),
            self.next_ping,
            self.next_pace,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The share `InitZRTP` to the SFU.
    pub fn prepare(&mut self, now: Instant) {
        if self.stopped || self.token.is_some() {
            return;
        }
        let tries = self.init.as_ref().map_or(0, |i| i.tries);
        let Ok(data) = zrtp::build_share_init_zrtp_packet(self.share_id, &self.session) else {
            self.init = None;
            self.events.push_back(ShareEvent::Prepared(false));
            return;
        };
        self.transmits.push_back(Transmit {
            to: self.addr,
            data,
        });
        self.init = Some(Init {
            tries: tries + 1,
            next_retry: now + self.cfg.init_retry,
        });
    }

    /// Accepted: `ZaviPing` now and every few seconds; the screen's video may go.
    pub fn start(&mut self, now: Instant) {
        if self.token.is_none() || self.started || self.stopped {
            return;
        }
        self.started = true;
        self.ping(now);
    }

    /// `EndCall` for the share UID; nothing is sent after this.
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        if let Some(token) = self.token {
            self.transmits.push_back(Transmit {
                to: self.addr,
                data: zrtp::build_end_call_packet(self.share_id, token, self.call_id),
            });
        }
        self.started = false;
        self.init = None;
        self.next_ping = None;
        self.next_pace = None;
        self.paced.clear();
    }

    fn ping(&mut self, now: Instant) {
        let Some(token) = self.token.filter(|_| self.started) else {
            return;
        };
        if let Ok(data) = zrtp::build_share_zavi_ping_packet(self.share_id, token, &self.session) {
            self.transmits.push_back(Transmit {
                to: self.addr,
                data,
            });
        }
        self.next_ping = Some(now + self.cfg.ping_every);
    }

    /// One encoded screen frame, Annex-B. Returns the packets queued (0 before the peer is up).
    #[allow(clippy::cast_sign_loss)] // a 90 kHz clock of the (positive) wall time
    pub fn send_video_frame(&mut self, annexb: &[u8], key: bool, now: Instant) -> usize {
        let Some(token) = self.token.filter(|_| self.started) else {
            return 0;
        };
        let wall = self.wall_ms(now);
        let ts = (wall * 90.0) as u64 as u32;
        let chunks = packetize(annexb, MAX_CHUNK);
        let n = chunks.len();
        for (i, chunk) in chunks.into_iter().enumerate() {
            self.layer_seq = self.layer_seq.wrapping_add(1);
            let header = GroupVideoRtpHeader {
                seq: self.v_seq,
                ts,
                ssrc: self.share_id,
                tw_seq: self.tw_seq,
                marker: i + 1 == n,
                pt: if key { KEY_PT } else { DELTA_PT },
                sfu: self.sfu.or(Some(SfuExt {
                    id: 12,
                    long: false,
                })),
                layer_seq: self.layer_seq,
                capture_ms: wall,
                send_ms: wall,
                sfu_byte0: DEFAULT_SFU_BYTE0,
            }
            .build();
            let rtp = match &self.keys {
                None => Some([&header[..], &chunk[..]].concat()),
                Some(k) => srtp::protect_rtp(
                    &header,
                    &chunk,
                    k,
                    self.v_seq,
                    self.share_id,
                    self.v_roc,
                    self.no_seq,
                )
                .ok(),
            };
            if let Some(rtp) = rtp {
                let t = Transmit {
                    to: self.addr,
                    data: zrtp::wrap_media_packet(msg_type::VIDEO_RTP, token, &rtp),
                };
                if n > self.cfg.video_burst {
                    self.paced.push_back(t);
                } else {
                    self.transmits.push_back(t);
                }
                self.stats.video_tx += 1;
            }
            self.v_seq = self.v_seq.wrapping_add(1);
            if self.v_seq == 0 {
                self.v_roc = self.v_roc.wrapping_add(1);
            }
            self.tw_seq = self.tw_seq.wrapping_add(1);
        }
        if !self.paced.is_empty() && self.next_pace.is_none() {
            self.pace(now);
        }
        n
    }

    fn pace(&mut self, now: Instant) {
        for _ in 0..self.cfg.video_burst {
            let Some(t) = self.paced.pop_front() else {
                break;
            };
            self.transmits.push_back(t);
        }
        self.next_pace = (!self.paced.is_empty()).then(|| now + Duration::from_millis(1));
    }

    pub fn handle_datagram(&mut self, from: SocketAddr, buf: &[u8], _now: Instant) {
        if self.stopped || from != self.addr {
            return;
        }
        match zrtp::unwrap_packet(buf) {
            Some(Packet::Control(c)) if c.header.msg_type == msg_type::SERVER_REPLY => {
                if let (
                    command::INIT_CALL_CALLER | command::INIT_CALL_CALLEE,
                    ControlBody::InitReply { res, accepted },
                ) = (c.header.cmd, &c.body)
                    && self.init.is_some()
                    && self.token.is_none()
                {
                    self.init = None;
                    match (res, accepted) {
                        (0, Some(a)) => {
                            self.token = Some(a.server_token);
                            self.events.push_back(ShareEvent::Prepared(true));
                        }
                        _ => self.events.push_back(ShareEvent::Prepared(false)),
                    }
                }
            }
            Some(Packet::Media {
                msg_type: msg_type::VIDEO_FEC | msg_type::AUDIO_FEC,
                payload,
                ..
            }) if self.started => self.on_rtcp(payload),
            Some(Packet::Other {
                msg_type: msg_type::VIDEO_FEC | msg_type::AUDIO_FEC,
                raw,
            }) if self.started && raw.len() > 5 => self.on_rtcp(&raw[5..]),
            _ => {}
        }
    }

    fn on_rtcp(&mut self, buf: &[u8]) {
        for fb in crate::rtcp::parse_feedback(buf) {
            if let crate::rtcp::Feedback::Pli { media, .. }
            | crate::rtcp::Feedback::Fir { media, .. } = fb
                && media == self.share_id
            {
                self.events.push_back(ShareEvent::KeyFrameRequest);
            }
        }
    }

    pub fn handle_timeout(&mut self, now: Instant) {
        if let Some(init) = &self.init
            && now >= init.next_retry
        {
            if init.tries >= self.cfg.init_tries {
                self.init = None;
                self.events.push_back(ShareEvent::Prepared(false));
            } else {
                self.prepare(now);
            }
        }
        if self.next_ping.is_some_and(|t| now >= t) {
            self.ping(now);
        }
        if self.next_pace.is_some_and(|t| now >= t) {
            self.pace(now);
        }
    }
}
