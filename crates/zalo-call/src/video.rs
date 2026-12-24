//! 1-1 video payloads: H.264 access units in and out of RTP (`docs/re/calls.md` §9).
//!
//! What the phone sends when we announce `h264` and no HEVC (zcall's capture of 2026-10-01), and
//! what it accepts from us:
//!
//! - one RTP sequence for the whole video stream, 90 kHz clock, SSRC = the sender's media UID
//!   (the same SSRC as its audio, with a sequence and ROC of its own);
//! - PT 98 on every packet of a key frame (SPS / PPS / IDR), PT 97 on the other frames. PT 100
//!   (its own sequence, perhaps FEC) is ignored;
//! - the payload is a piece of the access unit **in Annex-B form** (start codes included). It is
//!   either the whole access unit (it starts with `00 00`), or a fragment behind a 2-byte header:
//!   `1c 80` first, `1c 00` middle, `1c 40` last. `1c` reads as an RFC 6184 FU-A indicator (type
//!   28, NRI 0) and the second byte as an FU header (S / E bits) with NAL type 0, but what is cut
//!   up is the whole Annex-B access unit, not one NAL unit, so this is not RFC 6184;
//! - the phone's fragments carry 1068 bytes; the marker bit is set on the last packet of a frame,
//!   and every packet of a frame has the same timestamp.
//!
//! [`packetize`] cuts a frame the same way. [`FrameAssembler`] puts received packets back into
//! whole frames, in order, waiting a little for late packets and then decoding through a hole
//! (the phone sends key frames rarely; waiting for the next one would freeze the picture).
//!
//! This is a reimplementation from the behaviour of zcall's `native-engine/video.js`, not a
//! translation of its code. Pure and sans-IO: the caller passes the time.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use serde_json::Value;

/// Payload type of the packets of a key frame.
pub const KEY_PT: u8 = 98;
/// Payload type of the packets of other frames.
pub const DELTA_PT: u8 = 97;
/// A third stream the phone sends with a sequence of its own (FEC?). Ignored.
pub const FEC_PT: u8 = 100;
/// RTP clock of video.
pub const VIDEO_CLOCK_HZ: u32 = 90_000;
/// Bytes of the access unit in one fragment (the phone's size; 1070 with the header).
pub const MAX_CHUNK: usize = 1068;
/// Most packets one received frame is collected from (4 MiB at [`MAX_CHUNK`]; key frames are
/// well under a tenth of that).
const MAX_FRAME_PACKETS: usize = 4096;

/// First byte of a fragment's 2-byte header.
const FRAG_TAG: u8 = 0x1c;
const FRAG_FIRST: u8 = 0x80;
const FRAG_LAST: u8 = 0x40;

/// What one video payload is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece<'a> {
    /// A whole access unit (Annex-B).
    Whole(&'a [u8]),
    /// A fragment: its bytes of the access unit after the 2-byte header.
    Fragment {
        first: bool,
        last: bool,
        data: &'a [u8],
    },
}

impl<'a> Piece<'a> {
    /// Reads a payload. A payload that does not start with the fragment tag is taken as whole.
    pub fn parse(payload: &'a [u8]) -> Self {
        if payload.len() >= 2 && payload[0] == FRAG_TAG && payload[1].trailing_zeros() >= 6 {
            Self::Fragment {
                first: payload[1] & FRAG_FIRST != 0,
                last: payload[1] & FRAG_LAST != 0,
                data: &payload[2..],
            }
        } else {
            Self::Whole(payload)
        }
    }

    /// The access unit bytes it carries.
    pub fn data(&self) -> &'a [u8] {
        match *self {
            Self::Whole(d) | Self::Fragment { data: d, .. } => d,
        }
    }

    fn starts_frame(&self) -> bool {
        match *self {
            Self::Whole(_) => true,
            Self::Fragment { first, .. } => first,
        }
    }
}

/// Cuts one access unit (Annex-B) into RTP payloads: whole if it fits in `max_chunk`, else
/// fragments of at most `max_chunk` bytes, each behind its 2-byte header. The caller sets the
/// marker on the last one. An empty frame gives no payload.
pub fn packetize(annexb: &[u8], max_chunk: usize) -> Vec<Vec<u8>> {
    let max_chunk = max_chunk.max(1);
    if annexb.is_empty() {
        return Vec::new();
    }
    if annexb.len() <= max_chunk {
        return vec![annexb.to_vec()];
    }
    let count = annexb.len().div_ceil(max_chunk);
    annexb
        .chunks(max_chunk)
        .enumerate()
        .map(|(i, chunk)| {
            let flag = if i == 0 {
                FRAG_FIRST
            } else if i + 1 == count {
                FRAG_LAST
            } else {
                0
            };
            let mut p = Vec::with_capacity(2 + chunk.len());
            p.push(FRAG_TAG);
            p.push(flag);
            p.extend_from_slice(chunk);
            p
        })
        .collect()
}

/// The NAL units of an Annex-B buffer, without their start codes (and without the zero bytes of
/// a 4-byte start code or trailing zeros).
pub fn nal_units(annexb: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 2 < annexb.len() {
        if annexb[i] == 0 && annexb[i + 1] == 0 && annexb[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (k, &start) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map_or(annexb.len(), |&next| next - 3);
        while end > start && annexb[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            out.push(&annexb[start..end]);
        }
    }
    out
}

/// H.264 NAL unit types used here.
pub mod nal {
    pub const SLICE: u8 = 1;
    pub const IDR: u8 = 5;
    pub const SPS: u8 = 7;
    pub const PPS: u8 = 8;
}

/// Whether an access unit holds an IDR slice or an SPS (what a decoder can start on).
pub fn is_key_frame(annexb: &[u8]) -> bool {
    nal_units(annexb)
        .iter()
        .any(|u| matches!(u[0] & 0x1f, nal::IDR | nal::SPS))
}

/// The coded picture size in an SPS NAL unit (with its one-byte header), after cropping
/// (H.264 7.3.2.1.1). `None` when it cannot be read.
pub fn sps_size(nal_unit: &[u8]) -> Option<(u32, u32)> {
    // Remove emulation prevention bytes (00 00 03).
    let mut rbsp = Vec::with_capacity(nal_unit.len());
    let mut zeros = 0;
    for &b in nal_unit.get(1..)? {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        rbsp.push(b);
    }
    let mut r = BitReader { buf: &rbsp, pos: 0 };
    let profile = r.bits(8)?;
    r.bits(16)?; // constraint flags, level
    r.ue()?; // seq_parameter_set_id
    let mut chroma = 1;
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma = r.ue()?;
        if chroma == 3 {
            r.bit()?;
        }
        r.ue()?; // bit depth luma
        r.ue()?; // bit depth chroma
        r.bit()?; // transform bypass
        if r.bit()? {
            let lists = if chroma == 3 { 12 } else { 8 };
            for i in 0..lists {
                if !r.bit()? {
                    continue;
                }
                let size = if i < 6 { 16 } else { 64 };
                let (mut last, mut next) = (8i64, 8i64);
                for _ in 0..size {
                    if next != 0 {
                        next = (last + r.se()? + 256) % 256;
                    }
                    if next != 0 {
                        last = next;
                    }
                }
            }
        }
    }
    r.ue()?; // log2_max_frame_num
    let poc = r.ue()?;
    if poc == 0 {
        r.ue()?;
    } else if poc == 1 {
        r.bit()?;
        r.se()?;
        r.se()?;
        for _ in 0..r.ue()?.min(255) {
            r.se()?;
        }
    }
    r.ue()?; // max_num_ref_frames
    r.bit()?; // gaps allowed
    let w_mbs = r.ue()?.checked_add(1)?;
    let h_map = r.ue()?.checked_add(1)?;
    let frame_mbs_only = u32::from(r.bit()?);
    if frame_mbs_only == 0 {
        r.bit()?;
    }
    r.bit()?; // direct_8x8_inference
    let (mut cl, mut cr, mut ct, mut cb) = (0, 0, 0, 0);
    if r.bit()? {
        cl = r.ue()?;
        cr = r.ue()?;
        ct = r.ue()?;
        cb = r.ue()?;
    }
    let cx = if chroma == 0 { 1 } else { 2 };
    let cy = (if chroma == 1 { 2 } else { 1 }) * (2 - frame_mbs_only);
    // Every number here is the sender's.
    let w = w_mbs
        .checked_mul(16)?
        .checked_sub(cl.checked_add(cr)?.checked_mul(cx)?)?;
    let h = h_map
        .checked_mul((2 - frame_mbs_only) * 16)?
        .checked_sub(ct.checked_add(cb)?.checked_mul(cy)?)?;
    Some((w, h))
}

struct BitReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl BitReader<'_> {
    fn bit(&mut self) -> Option<bool> {
        let byte = *self.buf.get(self.pos / 8)?;
        let v = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(v == 1)
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | u32::from(self.bit()?);
        }
        Some(v)
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.bit()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(self.bits(zeros)? + ((1u32 << zeros) - 1))
    }

    fn se(&mut self) -> Option<i64> {
        let k = i64::from(self.ue()?);
        Some(if k & 1 == 1 { (k + 1) / 2 } else { -k / 2 })
    }
}

/// One received video RTP packet, already decrypted.
#[derive(Clone, PartialEq, Eq)]
pub struct VideoPacket {
    /// Extended sequence number, `roc << 16 | seq`.
    pub index: u64,
    pub ts: u32,
    pub pt: u8,
    pub marker: bool,
    pub ssrc: u32,
    pub payload: Vec<u8>,
}

zalo_redact::redacted_debug!(struct VideoPacket { index, ts, pt, marker, ssrc });

/// One whole access unit, ready for the decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssembledFrame {
    /// A key frame (PT 98, or an IDR / SPS inside).
    pub key: bool,
    /// Annex-B.
    pub data: Vec<u8>,
    /// RTP timestamp (90 kHz).
    pub ts: u32,
    /// Packets before this frame never arrived: the picture is damaged until the next key frame.
    /// The receiver should ask the sender for one (PLI).
    pub after_gap: bool,
}

/// Counters of a [`FrameAssembler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AssemblerStats {
    pub packets: u64,
    pub frames: u64,
    pub keys: u64,
    /// Frames handed on with packets missing before them.
    pub gaps: u64,
    /// Incomplete or unusable frames thrown away.
    pub dropped: u64,
    /// Late or duplicate packets.
    pub late: u64,
}

/// How long the assembler waits for late packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssemblerConfig {
    /// Complete frames held while an earlier one is missing.
    pub reorder_frames: usize,
    /// How long such a frame waits at most.
    pub reorder_wait: Duration,
    /// Incomplete frames kept (by timestamp).
    pub max_pending: usize,
}

impl Default for AssemblerConfig {
    fn default() -> Self {
        // Over P2P the phone's packets came up to ~13 late (zcall).
        Self {
            reorder_frames: 3,
            reorder_wait: Duration::from_millis(200),
            max_pending: 30,
        }
    }
}

#[derive(Debug, Default)]
struct Pending {
    parts: BTreeMap<u64, Vec<u8>>,
    key: bool,
    end: Option<u64>,
    /// Order of arrival, to drop the oldest when there are too many.
    born: u64,
}

#[derive(Debug)]
struct Ready {
    key: bool,
    data: Vec<u8>,
    ts: u32,
    last: u64,
    since: Instant,
}

/// Received video packets → whole frames, in sequence order.
#[derive(Debug)]
pub struct FrameAssembler {
    cfg: AssemblerConfig,
    pending: HashMap<u32, Pending>,
    /// Complete frames by the index of their first packet.
    ready: BTreeMap<u64, Ready>,
    /// The last packet of the last frame handed on.
    last_index: Option<u64>,
    /// A key frame went out (frames before the first key are useless).
    started: bool,
    born: u64,
    out: std::collections::VecDeque<AssembledFrame>,
    stats: AssemblerStats,
}

impl Default for FrameAssembler {
    fn default() -> Self {
        Self::new(AssemblerConfig::default())
    }
}

impl FrameAssembler {
    pub fn new(cfg: AssemblerConfig) -> Self {
        Self {
            cfg,
            pending: HashMap::new(),
            ready: BTreeMap::new(),
            last_index: None,
            started: false,
            born: 0,
            out: std::collections::VecDeque::new(),
            stats: AssemblerStats::default(),
        }
    }

    pub fn stats(&self) -> AssemblerStats {
        self.stats
    }

    /// Whether a key frame went out yet.
    pub fn started(&self) -> bool {
        self.started
    }

    /// Adds one packet. Packets of other payload types than 97 / 98 are ignored.
    pub fn push(&mut self, pkt: VideoPacket, now: Instant) {
        if !matches!(pkt.pt, KEY_PT | DELTA_PT) || pkt.payload.is_empty() {
            return;
        }
        self.stats.packets += 1;
        if self.last_index.is_some_and(|l| pkt.index <= l) {
            self.stats.late += 1;
            return;
        }
        if !self.pending.contains_key(&pkt.ts) {
            if self.pending.len() >= self.cfg.max_pending
                && let Some((&oldest, _)) = self.pending.iter().min_by_key(|(_, p)| p.born)
            {
                self.pending.remove(&oldest);
                self.stats.dropped += 1;
            }
            self.born += 1;
            self.pending.insert(
                pkt.ts,
                Pending {
                    born: self.born,
                    ..Pending::default()
                },
            );
        }
        let ts = pkt.ts;
        let f = self.pending.get_mut(&ts).expect("inserted above");
        if pkt.pt == KEY_PT {
            f.key = true;
        }
        if pkt.marker {
            f.end = Some(pkt.index);
        }
        if f.parts.insert(pkt.index, pkt.payload).is_some() {
            self.stats.late += 1;
        }
        if f.parts.len() > MAX_FRAME_PACKETS {
            self.pending.remove(&ts);
            self.stats.dropped += 1;
            return;
        }
        if f.end.is_some() {
            self.try_complete(ts, now);
        }
        self.flush(now);
    }

    /// Hands on frames that waited long enough for a hole to fill. Call it now and then (the
    /// receive path calls it on every packet; [`Self::poll_timeout`] says when it matters).
    pub fn handle_timeout(&mut self, now: Instant) {
        self.flush(now);
    }

    /// When a held frame stops waiting.
    pub fn poll_timeout(&self) -> Option<Instant> {
        self.ready
            .values()
            .map(|r| r.since + self.cfg.reorder_wait)
            .min()
    }

    /// The next whole frame.
    pub fn poll_frame(&mut self) -> Option<AssembledFrame> {
        self.out.pop_front()
    }

    fn try_complete(&mut self, ts: u32, now: Instant) {
        let Some(f) = self.pending.get(&ts) else {
            return;
        };
        let Some(end) = f.end else { return };
        let Some((&first, first_payload)) = f.parts.iter().next() else {
            return;
        };
        if !Piece::parse(first_payload).starts_frame() {
            return; // the first fragment is still missing
        }
        let contiguous = f
            .parts
            .keys()
            .zip(f.parts.keys().skip(1))
            .all(|(a, b)| *b == a + 1);
        let last = *f.parts.keys().next_back().expect("not empty");
        if !contiguous || last != end {
            return;
        }
        let f = self.pending.remove(&ts).expect("present");
        let mut data = Vec::with_capacity(f.parts.values().map(Vec::len).sum());
        for p in f.parts.values() {
            data.extend_from_slice(Piece::parse(p).data());
        }
        let key = f.key || is_key_frame(&data);
        self.ready.insert(
            first,
            Ready {
                key,
                data,
                ts,
                last: end,
                since: now,
            },
        );
    }

    fn flush(&mut self, now: Instant) {
        loop {
            let Some((&first, oldest)) = self.ready.iter().next() else {
                return;
            };
            let in_order = self.last_index.is_some_and(|l| first == l + 1);
            if !in_order {
                // Nothing in order: wait a little for late packets, then skip the hole.
                let waited = now.saturating_duration_since(oldest.since);
                if self.last_index.is_some()
                    && self.ready.len() <= self.cfg.reorder_frames
                    && waited < self.cfg.reorder_wait
                {
                    return;
                }
                if !self.started && !oldest.key {
                    self.ready.remove(&first);
                    self.stats.dropped += 1;
                    continue;
                }
            }
            let gap = !in_order && self.last_index.is_some();
            let fr = self.ready.remove(&first).expect("present");
            self.emit(fr, gap);
        }
    }

    fn emit(&mut self, fr: Ready, gap: bool) {
        self.last_index = Some(fr.last);
        // Incomplete frames from before this point can no longer be used.
        let before = self.pending.len();
        self.pending
            .retain(|_, p| p.parts.keys().next_back().is_some_and(|&i| i > fr.last));
        self.stats.dropped += (before - self.pending.len()) as u64;
        self.started |= fr.key;
        self.stats.frames += 1;
        if fr.key {
            self.stats.keys += 1;
        }
        if gap {
            self.stats.gaps += 1;
        }
        self.out.push_back(AssembledFrame {
            key: fr.key,
            data: fr.data,
            ts: fr.ts,
            after_gap: gap,
        });
    }
}

/// One rung of the server's video ladder (`zrtc_config.bwProfiles`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rung {
    pub id: i64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
}

/// How to encode our camera, from the call's `zrtc_config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPlan {
    /// Usable rungs, lowest bitrate first.
    pub ladder: Vec<Rung>,
    /// The rung to start on (the highest at or under `startupBitrate`).
    pub start: usize,
    /// A key frame at least this often. `keyFrameIntervalMs` 0 means "only when the peer asks";
    /// a safety key every 10 s is kept anyway, in case a PLI is lost.
    pub key_interval: Duration,
}

impl VideoPlan {
    /// The rung to start on.
    pub fn start_rung(&self) -> Rung {
        self.ladder[self.start]
    }
}

/// The ladder used when the server sends none (seen in a call of 2026-10-08):
/// `(id, shorter side, fps, kbps)`.
const DEFAULT_LADDER: [(i64, u32, u32, u32); 7] = [
    (1, 240, 8, 30),
    (2, 240, 10, 100),
    (3, 360, 15, 300),
    (4, 360, 20, 500),
    (5, 360, 24, 700),
    (6, 480, 24, 900),
    (7, 720, 24, 1100),
];
/// Below this the picture is useless (8 fps, 30 kbps).
const MIN_KBPS: u32 = 100;
const START_KBPS: u32 = 300;
const SAFETY_KEY: Duration = Duration::from_secs(10);

/// Landscape size of a rung by its shorter side (848, not 854: a multiple of 16).
fn rung_size(res: u32) -> Option<(u32, u32)> {
    Some(match res {
        240 => (426, 240),
        360 => (640, 360),
        480 => (848, 480),
        720 => (1280, 720),
        _ => return None,
    })
}

fn positive(v: Option<&Value>, default: u32) -> u32 {
    v.and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    })
    .filter(|n| n.is_finite() && *n > 0.0)
    .map_or(default, |n| {
        #[allow(clippy::cast_sign_loss)] // positive, checked above
        let v = n.min(f64::from(u32::MAX)) as u32;
        v
    })
}

/// The video plan of a call from its `zrtc_config` (`Value::Null` when there is none). Keys
/// read: `bwProfiles` (`[{id, res, fps, bitrate}]`), `maxWidth`, `maxHeight`, `codecMaxFps`,
/// `maxBitrate`, `startupBitrate`, `keyFrameIntervalMs`.
pub fn plan_from_zrtc_config(cfg: &Value) -> VideoPlan {
    let max_w = positive(cfg.get("maxWidth"), 1280);
    let max_h = positive(cfg.get("maxHeight"), 720);
    let max_fps = positive(cfg.get("codecMaxFps"), 24);
    let max_kbps = positive(cfg.get("maxBitrate"), 1500);
    let rows: Vec<(i64, u32, u32, u32)> = match cfg.get("bwProfiles").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => list
            .iter()
            .map(|p| {
                (
                    p.get("id").and_then(Value::as_i64).unwrap_or(0),
                    positive(p.get("res"), 0),
                    positive(p.get("fps"), 15),
                    positive(p.get("bitrate"), 0),
                )
            })
            .collect(),
        _ => DEFAULT_LADDER.to_vec(),
    };
    let build = |rows: &[(i64, u32, u32, u32)], bounded: bool| -> Vec<Rung> {
        let mut out: Vec<Rung> = rows
            .iter()
            .filter_map(|&(id, res, fps, kbps)| {
                let (width, height) = rung_size(res)?;
                let ok = kbps >= MIN_KBPS
                    && (!bounded || (kbps <= max_kbps && width <= max_w && height <= max_h));
                ok.then_some(Rung {
                    id,
                    width,
                    height,
                    fps: if bounded { fps.min(max_fps) } else { fps },
                    kbps,
                })
            })
            .collect();
        out.sort_by_key(|r| r.kbps);
        out
    };
    let mut ladder = build(&rows, true);
    if ladder.is_empty() {
        ladder = build(&DEFAULT_LADDER, false);
    }
    let startup = positive(cfg.get("startupBitrate"), START_KBPS);
    let start = ladder.iter().rposition(|r| r.kbps <= startup).unwrap_or(0);
    let key_ms = positive(cfg.get("keyFrameIntervalMs"), 0);
    VideoPlan {
        ladder,
        start,
        key_interval: if key_ms == 0 {
            SAFETY_KEY
        } else {
            Duration::from_millis(u64::from(key_ms))
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_frame_is_one_whole_payload() {
        let au = [0, 0, 0, 1, 0x65, 1, 2, 3];
        assert_eq!(packetize(&au, MAX_CHUNK), vec![au.to_vec()]);
        assert_eq!(Piece::parse(&au), Piece::Whole(&au));
    }

    #[test]
    fn fragment_headers() {
        let au: Vec<u8> = (0..25u8).collect();
        let p = packetize(&au, 10);
        assert_eq!(p.len(), 3);
        assert_eq!(&p[0][..2], &[0x1c, 0x80]);
        assert_eq!(&p[1][..2], &[0x1c, 0x00]);
        assert_eq!(&p[2][..2], &[0x1c, 0x40]);
        assert_eq!(p[2].len(), 2 + 5);
    }

    #[test]
    fn nal_split_and_key_detection() {
        let au = [0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 8, 0, 0, 1, 0x65, 7, 0];
        let units = nal_units(&au);
        assert_eq!(units, vec![&[0x67, 9][..], &[0x68, 8][..], &[0x65, 7][..]]);
        assert!(is_key_frame(&au));
        assert!(!is_key_frame(&[0, 0, 1, 0x41, 5]));
    }

    /// A peer that never sets the marker bit must not grow one frame without end.
    #[test]
    fn an_endless_frame_is_dropped() {
        let mut a = FrameAssembler::default();
        let now = std::time::Instant::now();
        for index in 0..10_000 {
            a.push(
                VideoPacket {
                    index,
                    ts: 1,
                    pt: DELTA_PT,
                    marker: false,
                    ssrc: 1,
                    payload: vec![0x41; 1000],
                },
                now,
            );
        }
        let held: usize = a.pending.values().map(|f| f.parts.len()).sum();
        assert!(held <= MAX_FRAME_PACKETS, "{held}");
        assert!(a.stats().dropped >= 1);
    }

    #[test]
    fn an_sps_with_absurd_sizes_is_refused() {
        // Baseline SPS up to the width, then `pic_width_in_mbs_minus1` near 2^32.
        let head = "01000010".to_owned() + &"0".repeat(16) + "1" + "1" + "011" + "1" + "0";
        let bits = head + &"0".repeat(31) + "1" + &"1".repeat(31) + "11100";
        let mut nal = vec![0x67];
        for c in bits.as_bytes().chunks(8) {
            let byte = (0..8).fold(0u8, |b, i| {
                (b << 1) | u8::from(c.get(i).is_some_and(|&x| x == b'1'))
            });
            // Emulation prevention, as an encoder writes it.
            if byte <= 3 && nal.ends_with(&[0, 0]) {
                nal.push(3);
            }
            nal.push(byte);
        }
        assert_eq!(sps_size(&nal), None);
    }
}
