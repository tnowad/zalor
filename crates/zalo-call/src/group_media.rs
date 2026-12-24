//! The media session of a group call (`docs/re/calls.md` §10.4): one UDP socket to the SFU,
//! sans-IO like [`crate::relay::RelaySession`].
//!
//! What differs from a 1-1 relay session, after zcall-native's `backends/zrtc-media.js` (checked
//! against a capture of Zalo for macOS and live calls with phones):
//!
//! - **Joining.** A group `InitZRTP` (cmd 11 for the host, 12 for the others, sub 4 or 6) to every
//!   SFU of `callSetting.servers` (port 3000). Its payload layout is not settled, so a refusal
//!   moves on to the next candidate ([`GroupInitLayout::ALL`]); the first accepting reply's token
//!   goes on every later packet. The SFU's reply has no public address.
//! - **Keep-alive.** `ZaviPing` (cmd 0x33) every few seconds, with a "sending video" bit; with
//!   it the `VidQual` request (cmd 32 sub 13: which layer of whose camera we want) and our layer
//!   table (sub 12).
//! - **Members.** Every member's audio comes down as type 4 and their video as type 14, each with
//!   SSRC = the member's UID and a sequence (and ROC) of its own. The SFU lists who is in the room
//!   (cmd 50, UIDs) and says who left (cmd 3; our own UID with reason 1 the host ended it, 2 we
//!   were kicked).
//! - **Keys.** `zrtcConfig.srtpKey` and nothing else; empty, the media is plain RTP.
//!   `srtpNoSeq` / `audSrtpNoSeq` switch to AES-CM at index 0 with no tag
//!   ([`srtp::unprotect_rtp_no_seq`]).
//! - **Headers.** Our audio carries the audio level (RFC 6464, id 2) and the capture time (id 13),
//!   no transport-cc ([`GroupAudioRtpHeader`]); our video the abs-send-time, transport-cc, SFU
//!   layer and capture-time extensions ([`GroupVideoRtpHeader`]), PT 98 / 97.
//! - **Speaking.** The members' audio level: on when 4 of the last 10 packets are louder than
//!   -50 dBov, off after 600 ms below it.
//! - **Feedback.** transport-cc about the video we receive, every 50 ms (type 5); a PLI (type 15)
//!   when a member's picture needs a key frame.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::group_call::GroupMediaParams;
use crate::rtcp::{TwccRecorder, build_pli, read_tw_seq};
use crate::rtp::{GroupAudioRtpHeader, GroupVideoRtpHeader, SfuExt};
use crate::signal::RelayServer;
use crate::srtp::{self, SessionKeys};
use crate::video::{DELTA_PT, FEC_PT, KEY_PT, MAX_CHUNK, VideoPacket, packetize};
use crate::zrtp::{
    self, ControlBody, GroupInitLayout, Packet, VidQualEntry, VidQualLayer, command, msg_type,
};

/// Opus PT of group audio (as in 1-1).
pub const AUDIO_PT: u8 = 112;
/// SFU byte 0 of our camera layer (the macOS client's lowest layer).
pub const DEFAULT_SFU_BYTE0: u8 = 0x03;
/// `VidQual` id meaning "no layer table" (what `getVideoQualityIdReceiving` returns without one).
pub const QUALITY_ANY: u8 = 0xff;

/// Timers and thresholds.
#[derive(Debug, Clone, Copy)]
pub struct GroupMediaConfig {
    /// After the first accepting `InitZRTP` reply, wait this long for the others.
    pub init_wait: Duration,
    pub init_retry: Duration,
    pub init_tries: u32,
    /// `ZaviPing` period (the real engine's value is not known; zcall uses 5 s).
    pub ping_every: Duration,
    pub twcc_every: Duration,
    /// Audio level (-dBov) at or under which a packet counts as speech.
    pub speak_dbov: u8,
    pub speak_hold: Duration,
    /// Video packets per millisecond once a frame is longer than this.
    pub video_burst: usize,
    /// PLIs per member at most this often.
    pub pli_every: Duration,
}

impl Default for GroupMediaConfig {
    fn default() -> Self {
        Self {
            init_wait: Duration::from_millis(600),
            init_retry: Duration::from_secs(1),
            init_tries: 3,
            ping_every: Duration::from_secs(5),
            twcc_every: Duration::from_millis(50),
            speak_dbov: 50,
            speak_hold: Duration::from_millis(600),
            video_burst: 8,
            pli_every: Duration::from_secs(1),
        }
    }
}

/// One datagram to send.
#[derive(Clone, PartialEq, Eq)]
pub struct Transmit {
    pub to: SocketAddr,
    pub data: Vec<u8>,
}

zalo_redact::redacted_debug!(
    struct Transmit {}
);

/// What the session reports.
#[derive(Clone, PartialEq)]
pub enum GroupMediaEvent {
    /// `InitZRTP` done: the SFU in use, or `None` when none accepted.
    Prepared(Option<RelayServer>),
    /// A member's Opus packet. `index` is `roc << 16 | seq` of that member's stream.
    Audio {
        ssrc: u32,
        index: u32,
        payload: Vec<u8>,
    },
    /// A member's video packet (SSRC = the member).
    Video(VideoPacket),
    /// The first audio of a member.
    MemberAudio(u32),
    /// A member started or stopped talking.
    Speaking { uid: u32, on: bool },
    /// The room (cmd 50), without us.
    Roster(Vec<u32>),
    /// A member left (cmd 3).
    MemberLeft(u32),
    /// We were removed (cmd 3 about us: reason 2 kicked, 1 the host ended the call).
    Removed { kicked: bool },
    /// Someone asked for a key frame of our camera (PLI / FIR naming our SSRC).
    KeyFrameRequest,
}

zalo_redact::redacted_debug!(
    enum GroupMediaEvent {
        Prepared,
        Audio,
        MemberAudio,
        Speaking,
        Roster,
        MemberLeft,
        Removed,
        KeyFrameRequest,
    },
    nested { Video }
);

/// Counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GroupMediaStats {
    pub tx: u64,
    pub rx: u64,
    pub rx_bad: u64,
    pub video_tx: u64,
    pub video_rx: u64,
    pub members_heard: u64,
}

/// One layer row of `zrtcConfig.groupcall.spatialLayers` (temporal layer 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupLayer {
    pub id: u8,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
}

/// How our camera goes out in a group call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupVideoPlan {
    /// Every layer the config describes (`id = spatial * 3 + temporal`), as the receiver asks
    /// for them.
    pub layers: Vec<VidQualLayer>,
    /// Temporal layer 0 of each spatial layer: the sizes we can encode.
    pub rows: Vec<GroupLayer>,
    /// The row we encode (the second one when there are two or more, as the macOS client's
    /// second layer is what the others ask for).
    pub start: usize,
    /// Key frames at least this often.
    pub key_interval: Duration,
    /// The SFU extension of the call's mode (`None`: no extension).
    pub sfu: Option<SfuExt>,
}

impl GroupVideoPlan {
    /// The row we encode.
    pub fn encode(&self) -> GroupLayer {
        self.rows[self.start]
    }

    /// What sub 12 announces: only the encoded row, as layer 0.
    pub fn send(&self) -> Vec<VidQualLayer> {
        let r = self.encode();
        vec![VidQualLayer {
            id: 0,
            a: r.kbps,
            b: r.width as u16,
            c: r.height as u16,
        }]
    }

    /// The layer id to ask the SFU for, for a tile `width` pixels wide (0: unknown, the lowest).
    pub fn quality_for(&self, width: u32) -> u8 {
        let mut spatial: Vec<&VidQualLayer> = Vec::new();
        for l in &self.layers {
            if !spatial.iter().any(|s| s.id / 3 == l.id / 3) {
                spatial.push(l);
            }
        }
        let Some(first) = spatial.first() else {
            return QUALITY_ANY;
        };
        if width == 0 {
            return first.id;
        }
        let mut top = spatial.len();
        if spatial.len() >= 3 {
            let hi = spatial[spatial.len() - 1];
            if width < u32::from(hi.b.max(hi.c)) {
                top -= 1;
            }
        }
        spatial[..top]
            .iter()
            .rev()
            .find(|l| u32::from(l.b.min(l.c)) <= width)
            .map_or(first.id, |l| l.id)
    }
}

/// The plan of `zrtcConfig` (`groupcall.spatialLayers`, `temporalNum`, `codec`, `maxWidth`,
/// `maxHeight`, `keyFrameIntervalMs`). `None` without a usable table (no camera layers then).
#[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)] // JSON numbers, checked positive
pub fn group_video_plan(cfg: &Value) -> Option<GroupVideoPlan> {
    let gc = cfg.get("groupcall")?;
    let spatial_layers = gc.get("spatialLayers")?.as_array()?;
    let num = |v: Option<&Value>| {
        v.and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
    };
    let temporal = num(gc.get("temporalNum")).unwrap_or(0.0) as u32 & 0xff;
    if temporal == 0 {
        return None;
    }
    let pos = |k: &str, d: f64| num(cfg.get(k)).filter(|n| *n > 0.0).unwrap_or(d);
    let max_w = pos("maxWidth", 1280.0) as u32;
    let max_h = pos("maxHeight", 720.0) as u32;
    let key_ms = pos("keyFrameIntervalMs", 1000.0) as u64;
    let mut layers = Vec::new();
    let mut rows = Vec::new();
    let mut spatial = 0u32;
    for raw in spatial_layers {
        let (Some(fnum), Some(fden)) = (num(raw.get("factorNum")), num(raw.get("factorDen")))
        else {
            continue;
        };
        let fnum = fnum as u32 & 0xff;
        let fden = fden as u32 & 0xff;
        let (Some(kbps), Some(fps)) = (num(raw.get("bitrateKbps")), num(raw.get("fps"))) else {
            continue;
        };
        if fden == 0 || fps <= 0.0 {
            continue;
        }
        let width = (max_w * fnum / fden) & !1;
        let height = (max_h * fnum / fden) & !1;
        if width == 0 || height == 0 {
            continue;
        }
        let kbps = kbps.max(0.0) as u32;
        for t in 0..temporal {
            let wire = kbps >> (temporal - 1 - t).min(31);
            let id = (spatial * 3 + t) as u8;
            layers.push(VidQualLayer {
                id,
                a: wire,
                b: width as u16,
                c: height as u16,
            });
            if t == 0 {
                rows.push(GroupLayer {
                    id,
                    width,
                    height,
                    fps: fps as u32,
                    kbps: wire,
                });
            }
        }
        spatial += 1;
    }
    if rows.is_empty() {
        return None;
    }
    let codec = num(gc.get("codec")).unwrap_or(0.0) as i64;
    let sfu = match codec {
        60 | 61 => Some(SfuExt {
            id: 12,
            long: false,
        }),
        4 => None,
        _ => Some(SfuExt { id: 14, long: true }),
    };
    Some(GroupVideoPlan {
        start: 1.min(rows.len() - 1),
        layers,
        rows,
        key_interval: Duration::from_millis(key_ms),
        sfu,
    })
}

/// Drops the H.264 SVC units (14 prefix, 15 subset SPS, 20 extension) of a group member's frame,
/// so the base layer decodes as plain AVC.
pub fn strip_svc(annexb: &[u8]) -> Vec<u8> {
    let units = crate::video::nal_units(annexb);
    if !units
        .iter()
        .any(|u| matches!(u.first().map(|b| b & 0x1f), Some(14 | 15 | 20)))
    {
        return annexb.to_vec();
    }
    let mut out = Vec::with_capacity(annexb.len());
    for u in units {
        if matches!(u.first().map(|b| b & 0x1f), Some(14 | 15 | 20) | None) {
            continue;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(u);
    }
    out
}

/// The RFC 6464 audio level (0..=127, -dBov) of an RTP packet's one-byte extension id 2.
pub fn rtp_audio_level(rtp: &[u8]) -> Option<u8> {
    if rtp.len() < 16 || rtp[0] & 0x10 == 0 {
        return None;
    }
    let o = 12 + 4 * usize::from(rtp[0] & 0x0f);
    if o + 4 > rtp.len() || rtp[o..o + 2] != [0xbe, 0xde] {
        return None;
    }
    let words = usize::from(u16::from_be_bytes([rtp[o + 2], rtp[o + 3]]));
    let end = (o + 4 + words * 4).min(rtp.len());
    let mut i = o + 4;
    while i < end {
        let b = rtp[i];
        if b == 0 {
            i += 1;
            continue;
        }
        let id = b >> 4;
        let len = usize::from(b & 0x0f) + 1;
        if id == 15 {
            break;
        }
        if id == 2 && i + 1 < end {
            return Some(rtp[i + 1] & 0x7f);
        }
        i += 1 + len;
    }
    None
}

/// The level (-dBov) of a 16-bit PCM frame, for our audio's extension.
#[allow(clippy::cast_precision_loss, clippy::cast_sign_loss)] // a level in 0..=127
pub fn pcm_level(pcm: &[i16]) -> u8 {
    if pcm.is_empty() {
        return 127;
    }
    let sum: f64 = pcm.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    let rms = (sum / pcm.len() as f64).sqrt() / 32768.0;
    if rms <= 0.0 {
        return 127;
    }
    (-20.0 * rms.log10()).clamp(0.0, 127.0) as u8
}

/// Rollover counter of one received stream (RFC 3711 §3.3.1).
#[derive(Debug, Default, Clone, Copy)]
struct Roc {
    last: Option<u16>,
    roc: u32,
}

impl Roc {
    fn guess(self, seq: u16) -> u32 {
        let Some(last) = self.last else {
            return self.roc;
        };
        if i32::from(last) - i32::from(seq) > 0x8000 {
            return self.roc.wrapping_add(1);
        }
        if i32::from(seq) - i32::from(last) > 0x8000 && self.roc > 0 {
            return self.roc - 1;
        }
        self.roc
    }

    fn update(&mut self, seq: u16, roc: u32) {
        let cur = self
            .last
            .map_or(0, |l| (u64::from(self.roc) << 16) | u64::from(l));
        let new = (u64::from(roc) << 16) | u64::from(seq);
        if self.last.is_none() || new > cur {
            self.last = Some(seq);
            self.roc = roc;
        }
    }
}

#[derive(Debug, Default)]
struct MemberRx {
    audio_roc: Roc,
    video_roc: Roc,
    audio_packets: u64,
    video_packets: u64,
    seen: VecDeque<u32>,
    loud: VecDeque<bool>,
    speaking: bool,
    last_loud: Option<Instant>,
    last_pli: Option<Instant>,
}

#[derive(Debug)]
struct Init {
    layout: usize,
    tries: u32,
    sent_at: Instant,
    next_retry: Option<Instant>,
    wait_until: Option<Instant>,
    /// (server index, token, rtt)
    replies: Vec<(usize, u32, Duration)>,
    refused: Vec<usize>,
}

/// The group media session.
pub struct GroupSession {
    cfg: GroupMediaConfig,
    params: GroupMediaParams,
    servers: Vec<(RelayServer, SocketAddr)>,
    keys: Option<SessionKeys>,
    /// (video, audio) noSeq.
    no_seq: (bool, bool),
    init: Option<Init>,
    active: Option<(usize, u32)>,
    started: bool,
    stopped: bool,
    camera_on: bool,
    seq: u16,
    ts: u32,
    v_seq: u16,
    v_roc: u32,
    roc: u32,
    tw_seq: u16,
    layer_seq: u16,
    ctl_seq: u32,
    sfu_byte0: u8,
    plan: Option<GroupVideoPlan>,
    members: HashMap<u32, MemberRx>,
    wanted: BTreeSet<u32>,
    tile_width: HashMap<u32, u32>,
    twcc: TwccRecorder,
    twcc_ssrc: u32,
    next_ping: Option<Instant>,
    next_twcc: Option<Instant>,
    paced: VecDeque<Transmit>,
    next_pace: Option<Instant>,
    transmits: VecDeque<Transmit>,
    events: VecDeque<GroupMediaEvent>,
    stats: GroupMediaStats,
    /// Wall clock: `(at, unix ms)`, for the capture-time and abs-send-time extensions.
    wall: (Instant, f64),
}

zalo_redact::redacted_debug!(struct GroupSession { started, stopped, camera_on, seq, ts, v_seq, v_roc, roc, tw_seq, layer_seq, ctl_seq, sfu_byte0, twcc_ssrc });

/// The SRTP keys of `zrtcConfig.srtpKey` (`None`: plain RTP).
pub(crate) fn derive_keys(setting: &crate::group::GroupCallSetting) -> Option<SessionKeys> {
    let key = setting.srtp_key();
    (key.len() >= 30)
        .then(|| srtp::master_from_sess_id(key.as_bytes()).ok())
        .flatten()
        .and_then(|m| srtp::session_keys(m).ok())
}

/// Errors creating a session.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GroupMediaError {
    #[error("no usable SFU address")]
    NoServer,
    #[error("no media UID")]
    NoUid,
}

impl GroupSession {
    /// A session for `params`, with our first sequence number `seq` and timestamp `ts`.
    pub fn new(
        params: &GroupMediaParams,
        cfg: GroupMediaConfig,
        seq: u16,
        ts: u32,
    ) -> Result<Self, GroupMediaError> {
        if params.local_uid == 0 {
            return Err(GroupMediaError::NoUid);
        }
        let servers: Vec<(RelayServer, SocketAddr)> = params
            .setting
            .servers
            .iter()
            .filter_map(|s| s.rtp_socket_addr().map(|a| (s.clone(), a)))
            .collect();
        if servers.is_empty() {
            return Err(GroupMediaError::NoServer);
        }
        let keys = derive_keys(&params.setting);
        Ok(Self {
            cfg,
            servers,
            keys,
            no_seq: params.setting.no_seq(),
            init: None,
            active: None,
            started: false,
            stopped: false,
            camera_on: params.camera_on,
            seq,
            ts,
            v_seq: seq.wrapping_add(0x4000),
            v_roc: 0,
            roc: 0,
            tw_seq: 1,
            layer_seq: 0,
            ctl_seq: 0,
            sfu_byte0: DEFAULT_SFU_BYTE0,
            plan: group_video_plan(&params.setting.zrtc_config),
            members: HashMap::new(),
            wanted: BTreeSet::new(),
            tile_width: HashMap::new(),
            twcc: TwccRecorder::new(),
            twcc_ssrc: 0,
            next_ping: None,
            next_twcc: None,
            paced: VecDeque::new(),
            next_pace: None,
            transmits: VecDeque::new(),
            events: VecDeque::new(),
            stats: GroupMediaStats::default(),
            wall: (Instant::now(), 0.0),
            params: params.clone(),
        })
    }

    /// Anchors the wall clock: `unix_ms` at `now`.
    pub fn set_wall_clock(&mut self, now: Instant, unix_ms: f64) {
        self.wall = (now, unix_ms);
    }

    fn wall_ms(&self, now: Instant) -> f64 {
        self.wall.1 + now.saturating_duration_since(self.wall.0).as_secs_f64() * 1000.0
    }

    /// Plain RTP (the call has no `srtpKey`).
    pub fn is_plain(&self) -> bool {
        self.keys.is_none()
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn stats(&self) -> GroupMediaStats {
        self.stats
    }

    pub fn video_plan(&self) -> Option<&GroupVideoPlan> {
        self.plan.as_ref()
    }

    /// A screen share peer for `share_screen_id` on the SFU in use (`docs/re/calls.md` §10.5
    /// "Screen"). `None` before an SFU accepted our `InitZRTP`.
    pub fn open_share(
        &self,
        share_screen_id: u32,
        seq: u16,
    ) -> Option<crate::group_share::ShareSession> {
        let (server, addr) = self.active.map(|(i, _)| self.servers[i].clone())?;
        crate::group_share::ShareSession::new(
            &self.params,
            &server,
            addr,
            share_screen_id,
            self.cfg,
            self.plan.as_ref().and_then(|p| p.sfu),
            seq,
        )
        .ok()
    }

    /// The SFU in use.
    pub fn server(&self) -> Option<&RelayServer> {
        self.active.map(|(i, _)| &self.servers[i].0)
    }

    pub fn poll_transmit(&mut self) -> Option<Transmit> {
        self.transmits.pop_front()
    }

    pub fn poll_event(&mut self) -> Option<GroupMediaEvent> {
        self.events.pop_front()
    }

    pub fn poll_timeout(&self) -> Option<Instant> {
        let init = self
            .init
            .as_ref()
            .and_then(|i| match (i.next_retry, i.wait_until) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            });
        [init, self.next_ping, self.next_twcc, self.next_pace]
            .into_iter()
            .flatten()
            .min()
    }

    // ---- joining --------------------------------------------------------------------------

    /// Group `InitZRTP` to every SFU.
    pub fn prepare(&mut self, now: Instant) {
        if self.stopped {
            return;
        }
        self.send_init(0, now);
    }

    fn send_init(&mut self, layout: usize, now: Instant) {
        let Some(&l) = GroupInitLayout::ALL.get(layout) else {
            self.init = None;
            self.events.push_back(GroupMediaEvent::Prepared(None));
            return;
        };
        let packet = zrtp::build_group_init_zrtp_packet(
            self.params.host,
            self.params.local_uid,
            self.params.setting.session.as_bytes(),
            self.camera_on,
            self.params.call_id,
            self.params.host_call,
            l,
        );
        let Ok(packet) = packet else {
            self.init = None;
            self.events.push_back(GroupMediaEvent::Prepared(None));
            return;
        };
        let replied: Vec<usize> = self
            .init
            .as_ref()
            .filter(|i| i.layout == layout)
            .map(|i| {
                i.replies
                    .iter()
                    .map(|r| r.0)
                    .chain(i.refused.iter().copied())
                    .collect()
            })
            .unwrap_or_default();
        for (i, (_, addr)) in self.servers.iter().enumerate() {
            if !replied.contains(&i) {
                self.transmits.push_back(Transmit {
                    to: *addr,
                    data: packet.clone(),
                });
            }
        }
        match &mut self.init {
            Some(i) if i.layout == layout => {
                i.tries += 1;
                i.sent_at = now;
                i.next_retry = Some(now + self.cfg.init_retry);
            }
            _ => {
                self.init = Some(Init {
                    layout,
                    tries: 1,
                    sent_at: now,
                    next_retry: Some(now + self.cfg.init_retry),
                    wait_until: None,
                    replies: Vec::new(),
                    refused: Vec::new(),
                });
            }
        }
    }

    fn on_init_reply(&mut self, from: usize, res: u32, token: Option<u32>, now: Instant) {
        let n = self.servers.len();
        let wait = self.cfg.init_wait;
        let Some(init) = &mut self.init else { return };
        if init.replies.iter().any(|r| r.0 == from) || init.refused.contains(&from) {
            return;
        }
        match (res, token) {
            (0, Some(t)) => {
                let rtt = now.saturating_duration_since(init.sent_at);
                init.replies.push((from, t, rtt));
                init.next_retry = None;
                if init.wait_until.is_none() {
                    init.wait_until = Some(now + wait);
                }
            }
            _ => init.refused.push(from),
        }
        if init.replies.len() + init.refused.len() >= n {
            self.finish_init(now);
        }
    }

    fn finish_init(&mut self, now: Instant) {
        let Some(init) = self.init.take() else { return };
        if let Some(&(i, token, _)) = init.replies.iter().min_by_key(|r| r.2) {
            self.active = Some((i, token));
            self.events
                .push_back(GroupMediaEvent::Prepared(Some(self.servers[i].0.clone())));
        } else if !init.refused.is_empty() {
            // Every SFU refused this layout: try the next.
            self.send_init(init.layout + 1, now);
        } else {
            self.events.push_back(GroupMediaEvent::Prepared(None));
        }
    }

    /// Media on: `ZaviPing` (with the `VidQual` packets) now and periodically, transport-cc.
    pub fn start(&mut self, now: Instant) {
        if self.active.is_none() || self.started || self.stopped {
            return;
        }
        self.started = true;
        self.ping(now);
        self.next_twcc = Some(now + self.cfg.twcc_every);
    }

    /// `EndCall` to the SFU; nothing is sent after this.
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        if let Some((i, token)) = self.active {
            let p = zrtp::build_end_call_packet(self.params.local_uid, token, self.params.call_id);
            self.transmits.push_back(Transmit {
                to: self.servers[i].1,
                data: p,
            });
        }
        self.started = false;
        self.init = None;
        self.next_ping = None;
        self.next_twcc = None;
        self.next_pace = None;
        self.paced.clear();
    }

    pub fn set_camera(&mut self, on: bool) {
        self.camera_on = on;
    }

    /// The UI drew `uid`'s tile `width` pixels wide: ask for a fitting layer.
    pub fn set_tile_width(&mut self, uid: u32, width: u32, now: Instant) {
        if self.tile_width.insert(uid, width) != Some(width) && self.wanted.contains(&uid) {
            self.send_vid_qual(now);
        }
    }

    fn sfu(&self) -> Option<(SocketAddr, u32)> {
        self.active
            .filter(|_| self.started)
            .map(|(i, t)| (self.servers[i].1, t))
    }

    fn ping(&mut self, now: Instant) {
        let Some((to, token)) = self.sfu() else {
            return;
        };
        if let Ok(p) = zrtp::build_zavi_ping_packet(
            self.params.local_uid,
            token,
            self.params.setting.session.as_bytes(),
            self.camera_on,
        ) {
            self.transmits.push_back(Transmit { to, data: p });
        }
        self.send_vid_qual(now);
        self.send_vid_qual_config();
        self.next_ping = Some(now + self.cfg.ping_every);
    }

    fn send_vid_qual(&mut self, _now: Instant) {
        let Some((to, token)) = self.sfu() else {
            return;
        };
        if self.wanted.is_empty() {
            return;
        }
        let entries: Vec<VidQualEntry> = self
            .wanted
            .iter()
            .map(|&uid| VidQualEntry {
                uid,
                quality_id: self.plan.as_ref().map_or(QUALITY_ANY, |p| {
                    p.quality_for(self.tile_width.get(&uid).copied().unwrap_or(0))
                }),
            })
            .collect();
        let seq = self.next_ctl_seq();
        if let Ok(p) = zrtp::build_group_vid_qual_req(self.params.local_uid, token, seq, &entries) {
            self.transmits.push_back(Transmit { to, data: p });
        }
    }

    fn send_vid_qual_config(&mut self) {
        let Some((to, token)) = self.sfu() else {
            return;
        };
        let Some(layers) = self.plan.as_ref().map(GroupVideoPlan::send) else {
            return;
        };
        let seq = self.next_ctl_seq();
        if let Ok(p) = zrtp::build_group_vid_qual_config(self.params.local_uid, token, seq, &layers)
        {
            self.transmits.push_back(Transmit { to, data: p });
        }
    }

    fn next_ctl_seq(&mut self) -> u32 {
        let s = self.ctl_seq;
        self.ctl_seq = self.ctl_seq.wrapping_add(1);
        s
    }

    // ---- sending --------------------------------------------------------------------------

    fn protect(
        &self,
        header: &[u8],
        payload: &[u8],
        seq: u16,
        roc: u32,
        video: bool,
    ) -> Option<Vec<u8>> {
        match &self.keys {
            None => {
                let mut v = header.to_vec();
                v.extend_from_slice(payload);
                Some(v)
            }
            Some(k) => {
                let no_seq = if video { self.no_seq.0 } else { self.no_seq.1 };
                srtp::protect_rtp(header, payload, k, seq, self.params.local_uid, roc, no_seq).ok()
            }
        }
    }

    /// One 20 ms Opus frame. `level` is its loudness in -dBov ([`pcm_level`]).
    pub fn send_audio(&mut self, opus: &[u8], level: u8, now: Instant) {
        let Some((to, token)) = self.sfu() else {
            return;
        };
        let header = GroupAudioRtpHeader {
            seq: self.seq,
            ts: self.ts,
            ssrc: self.params.local_uid,
            marker: false,
            pt: AUDIO_PT,
            capture_ms: self.wall_ms(now),
            level: i32::from(level),
        }
        .build();
        if let Some(rtp) = self.protect(&header, opus, self.seq, self.roc, false) {
            self.transmits.push_back(Transmit {
                to,
                data: zrtp::wrap_media_packet(msg_type::AUDIO_RTP, token, &rtp),
            });
            self.stats.tx += 1;
        }
        self.seq = self.seq.wrapping_add(1);
        if self.seq == 0 {
            self.roc = self.roc.wrapping_add(1);
        }
        self.ts = self.ts.wrapping_add(320);
    }

    /// One encoded camera (or screen) frame, Annex-B. Returns the packets queued.
    #[allow(clippy::cast_sign_loss)] // a 90 kHz clock of the (positive) wall time
    pub fn send_video_frame(&mut self, annexb: &[u8], key: bool, now: Instant) -> usize {
        let Some((to, token)) = self.sfu() else {
            return 0;
        };
        if !self.camera_on {
            return 0;
        }
        let wall = self.wall_ms(now);
        let ts = (wall * 90.0) as u64 as u32;
        let chunks = packetize(annexb, MAX_CHUNK);
        let n = chunks.len();
        let sfu = self.plan.as_ref().and_then(|p| p.sfu);
        for (i, chunk) in chunks.into_iter().enumerate() {
            self.layer_seq = self.layer_seq.wrapping_add(1);
            let header = GroupVideoRtpHeader {
                seq: self.v_seq,
                ts,
                ssrc: self.params.local_uid,
                tw_seq: self.tw_seq,
                marker: i + 1 == n,
                pt: if key { KEY_PT } else { DELTA_PT },
                sfu: sfu.or(Some(SfuExt {
                    id: 12,
                    long: false,
                })),
                layer_seq: self.layer_seq,
                capture_ms: wall,
                send_ms: wall,
                sfu_byte0: self.sfu_byte0,
            }
            .build();
            if let Some(rtp) = self.protect(&header, &chunk, self.v_seq, self.v_roc, true) {
                let t = Transmit {
                    to,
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

    /// Asks `uid` for a key frame (PLI, at most once a second per member).
    pub fn request_key_frame(&mut self, uid: u32, now: Instant) -> bool {
        let Some((to, token)) = self.sfu() else {
            return false;
        };
        let every = self.cfg.pli_every;
        let m = self.members.entry(uid).or_default();
        if m.last_pli
            .is_some_and(|t| now.saturating_duration_since(t) < every)
        {
            return false;
        }
        m.last_pli = Some(now);
        let pli = build_pli(self.params.local_uid, uid);
        self.transmits.push_back(Transmit {
            to,
            data: zrtp::wrap_media_packet(msg_type::VIDEO_FEC, token, &pli),
        });
        true
    }

    // ---- receiving ------------------------------------------------------------------------

    pub fn handle_datagram(&mut self, from: SocketAddr, buf: &[u8], now: Instant) {
        if self.stopped {
            return;
        }
        let Some(server) = self.servers.iter().position(|(_, a)| *a == from) else {
            return;
        };
        let Some(p) = zrtp::unwrap_packet(buf) else {
            return;
        };
        match p {
            Packet::Control(c) if c.header.msg_type == msg_type::SERVER_REPLY => {
                match (c.header.cmd, &c.body) {
                    (
                        command::INIT_CALL_CALLER | command::INIT_CALL_CALLEE,
                        ControlBody::InitReply { res, accepted },
                    ) => {
                        let token = accepted.as_ref().map(|a| a.server_token);
                        self.on_init_reply(server, *res, token, now);
                    }
                    (command::ROOM_UPDATED, _) if self.started => {
                        if c.header.uid != self.params.local_uid {
                            return;
                        }
                        if let Some(uids) = zrtp::parse_room_updated(c.data) {
                            let me = self.params.local_uid;
                            let others = uids.into_iter().filter(|u| *u != 0 && *u != me).collect();
                            self.events.push_back(GroupMediaEvent::Roster(others));
                        }
                    }
                    (command::END_CALL, _)
                        if self.started && Some(server) == self.active.map(|a| a.0) =>
                    {
                        if c.header.uid == self.params.local_uid {
                            // Reasons 1 (host ended) and 2 (kicked) only, as ZaloCall.
                            match c.header.sub_cmd {
                                1 => self
                                    .events
                                    .push_back(GroupMediaEvent::Removed { kicked: false }),
                                2 => self
                                    .events
                                    .push_back(GroupMediaEvent::Removed { kicked: true }),
                                _ => {}
                            }
                        } else if c.header.uid != 0 {
                            self.events
                                .push_back(GroupMediaEvent::MemberLeft(c.header.uid));
                        }
                    }
                    _ => {}
                }
            }
            Packet::Media {
                msg_type: msg_type::AUDIO_RTP_DOWN,
                payload,
                ..
            } if self.started => self.on_audio(payload, now),
            Packet::Media {
                msg_type: msg_type::VIDEO_DOWN,
                payload,
                ..
            } if self.started => self.on_video(payload, now),
            Packet::Media {
                msg_type: msg_type::VIDEO_FEC | msg_type::AUDIO_FEC,
                payload,
                ..
            } if self.started => self.on_rtcp(payload),
            Packet::Other {
                msg_type: msg_type::VIDEO_FEC | msg_type::AUDIO_FEC,
                raw,
            } if self.started && raw.len() > 5 => self.on_rtcp(&raw[5..]),
            _ => {}
        }
    }

    fn on_rtcp(&mut self, buf: &[u8]) {
        for fb in crate::rtcp::parse_feedback(buf) {
            if let crate::rtcp::Feedback::Pli { media, .. }
            | crate::rtcp::Feedback::Fir { media, .. } = fb
                && media == self.params.local_uid
            {
                self.events.push_back(GroupMediaEvent::KeyFrameRequest);
            }
        }
    }

    /// Decrypts a member's packet, tracking its ROC. `(ssrc, seq, roc, payload)`.
    fn open(&mut self, rtp: &[u8], video: bool) -> Option<(u32, u16, u32, Vec<u8>)> {
        let view = srtp::parse_rtp(rtp)?;
        let (ssrc, seq) = (view.ssrc, view.seq);
        if ssrc == self.params.local_uid || ssrc == 0 {
            return None;
        }
        let m = self.members.entry(ssrc).or_default();
        let tracker = if video {
            &mut m.video_roc
        } else {
            &mut m.audio_roc
        };
        let roc = tracker.guess(seq);
        let payload = match &self.keys {
            None => {
                if rtp[0] >> 6 != 2 {
                    return None;
                }
                view.payload.to_vec()
            }
            Some(k) => {
                let no_seq = if video { self.no_seq.0 } else { self.no_seq.1 };
                if no_seq {
                    srtp::unprotect_rtp_no_seq(rtp, k)?
                        .into_unverified()
                        .payload
                } else {
                    srtp::unprotect_rtp(rtp, k, roc)?.payload
                }
            }
        };
        tracker.update(seq, roc);
        Some((ssrc, seq, roc, payload))
    }

    fn on_audio(&mut self, rtp: &[u8], now: Instant) {
        let Some((ssrc, seq, roc, payload)) = self.open(rtp, false) else {
            self.stats.rx_bad += 1;
            return;
        };
        let index = (roc << 16) | u32::from(seq);
        let level = rtp_audio_level(rtp);
        let (dbov, hold) = (self.cfg.speak_dbov, self.cfg.speak_hold);
        let m = self.members.entry(ssrc).or_default();
        if m.seen.contains(&index) {
            return;
        }
        m.seen.push_back(index);
        if m.seen.len() > 64 {
            m.seen.pop_front();
        }
        m.audio_packets += 1;
        let first = m.audio_packets == 1;
        let mut speaking = None;
        if let Some(level) = level {
            let loud = level <= dbov;
            m.loud.push_back(loud);
            if m.loud.len() > 10 {
                m.loud.pop_front();
            }
            if loud {
                m.last_loud = Some(now);
            }
            let on = if m.speaking {
                m.last_loud
                    .is_some_and(|t| now.saturating_duration_since(t) < hold)
            } else {
                m.loud.iter().filter(|l| **l).count() >= 4
            };
            if on != m.speaking {
                m.speaking = on;
                speaking = Some(on);
            }
        }
        self.stats.rx += 1;
        if first {
            self.stats.members_heard += 1;
            self.events.push_back(GroupMediaEvent::MemberAudio(ssrc));
        }
        if let Some(on) = speaking {
            self.events
                .push_back(GroupMediaEvent::Speaking { uid: ssrc, on });
        }
        self.events.push_back(GroupMediaEvent::Audio {
            ssrc,
            index,
            payload,
        });
    }

    fn on_video(&mut self, rtp: &[u8], now: Instant) {
        let (pt, marker, ts) = match rtp.get(1..8) {
            Some(b) => (
                b[0] & 0x7f,
                b[0] & 0x80 != 0,
                u32::from_be_bytes([b[3], b[4], b[5], b[6]]),
            ),
            None => return,
        };
        if pt == FEC_PT {
            return;
        }
        let tw = read_tw_seq(rtp);
        let Some((ssrc, seq, roc, payload)) = self.open(rtp, true) else {
            self.stats.rx_bad += 1;
            return;
        };
        if let Some(tw) = tw {
            if self.twcc_ssrc == 0 {
                self.twcc_ssrc = ssrc;
            }
            self.twcc.add(tw, self.wall_ms(now));
        }
        self.stats.video_rx += 1;
        let m = self.members.entry(ssrc).or_default();
        m.video_packets += 1;
        if self.wanted.insert(ssrc) {
            self.send_vid_qual(now);
        }
        // The group packetization is not captured: any PT other than the key one is a delta;
        // key frames are also told by their NAL units.
        let pt = if pt == KEY_PT { KEY_PT } else { DELTA_PT };
        self.events.push_back(GroupMediaEvent::Video(VideoPacket {
            index: (u64::from(roc) << 16) | u64::from(seq),
            ts,
            pt,
            marker,
            ssrc,
            payload,
        }));
    }

    // ---- timers ---------------------------------------------------------------------------

    pub fn handle_timeout(&mut self, now: Instant) {
        if let Some(init) = &self.init {
            if init.wait_until.is_some_and(|t| now >= t) {
                self.finish_init(now);
            } else if init.next_retry.is_some_and(|t| now >= t) {
                let (layout, tries, refused) = (init.layout, init.tries, !init.refused.is_empty());
                if tries >= self.cfg.init_tries {
                    if let Some(i) = &mut self.init {
                        i.next_retry = None;
                    }
                    if refused {
                        self.finish_init(now);
                    } else {
                        self.init = None;
                        self.events.push_back(GroupMediaEvent::Prepared(None));
                    }
                } else {
                    self.send_init(layout, now);
                }
            }
        }
        if self.next_ping.is_some_and(|t| now >= t) {
            self.ping(now);
        }
        if self.next_twcc.is_some_and(|t| now >= t) {
            self.next_twcc = Some(now + self.cfg.twcc_every);
            if let Some((to, token)) = self.sfu()
                && self.twcc_ssrc != 0
            {
                for pk in self.twcc.build(self.params.local_uid, self.twcc_ssrc) {
                    self.transmits.push_back(Transmit {
                        to,
                        data: zrtp::wrap_media_packet(msg_type::AUDIO_FEC, token, &pk),
                    });
                }
            }
        }
        if self.next_pace.is_some_and(|t| now >= t) {
            self.pace(now);
        }
    }
}
