//! RTCP the receiver owes the peer; port of `native-engine/rtcp.js`.
//!
//! What `ZaloCall` sends (captures 2026-09-29/30): on the audio RTCP channel
//! (relay `MsgType` 0x05, P2P kind 7), plain RTCP without SRTCP, RTPFB 205 fmt 15
//! transport-cc about every 50 ms covering audio and video together, and
//! SR 200 with one report block + SDES 202 about once a second; on the video
//! channel (relay 0x0F, P2P kind 9) SR / RR + SDES, generic NACK and PLI.
//! Sender SSRC = our UID, media SSRC = the peer's UID. Formats are RFC 3550,
//! RFC 4585 and draft-holmer-rmcat-transport-wide-cc-01.
//!
//! Times are milliseconds on any monotonic or wall clock, as `f64` (the JS
//! passed `Date.now()`); NTP timestamps need Unix milliseconds.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::js::{round, to_uint32};
use crate::rtp::{be16, be32};

pub use crate::rtp::TWCC_EXT_ID;

/// Seconds from 1900 (NTP) to 1970 (Unix).
pub const NTP_EPOCH_OFFSET: u32 = 2_208_988_800;
/// Most packets reported in one transport-cc feedback.
pub const MAX_TWCC_PACKETS: i64 = 400;

pub const PT_SR: u8 = 200;
pub const PT_RR: u8 = 201;
pub const PT_SDES: u8 = 202;
pub const PT_RTPFB: u8 = 205;
pub const PT_PSFB: u8 = 206;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RtcpError {
    /// `encodeTwcc` needs at least one arrival in `base..=end` (the JS loops
    /// forever otherwise).
    #[error("no arrival recorded in the reported range")]
    NoArrival,
    /// More than 65535 sequence numbers in one feedback.
    #[error("transport-cc range of {0} packets does not fit 16 bits")]
    RangeTooLarge(i64),
    /// The packet is too short or not a transport-cc feedback.
    #[error("not a transport-cc feedback packet")]
    NotTwcc,
    /// The receive deltas run past the end of the packet.
    #[error("transport-cc feedback truncated in the receive deltas")]
    Truncated,
    /// More than [`MAX_REPORT_BLOCKS`] reception blocks in one SR/RR: the
    /// 5-bit count would spill into the padding and version bits.
    #[error("{0} report blocks do not fit the 5-bit count (max 31)")]
    TooManyBlocks(usize),
}

/// `readTwSeq`: the transport-wide sequence number of an RTP packet (one-byte
/// header extension id 5, length 2), or `None`.
pub fn read_tw_seq(rtp: &[u8]) -> Option<u16> {
    if rtp.len() < 16 || rtp[0] & 0x10 == 0 {
        return None;
    }
    let mut o = 12 + 4 * usize::from(rtp[0] & 0x0f);
    if o + 4 > rtp.len() || be16(rtp, o) != 0xbede {
        return None;
    }
    let end = rtp.len().min(o + 4 + 4 * usize::from(be16(rtp, o + 2)));
    o += 4;
    while o < end {
        let b = rtp[o];
        if b == 0 {
            o += 1;
            continue;
        }
        let id = b >> 4;
        let len = usize::from(b & 0x0f) + 1;
        if id == 15 {
            return None;
        }
        if id == TWCC_EXT_ID && len == 2 && o + 3 <= end {
            return Some(be16(rtp, o + 1));
        }
        o += 1 + len;
    }
    None
}

// --- transport-cc ------------------------------------------------------------

/// `TwccRecorder`: arrival times by unwrapped transport-wide sequence number.
#[derive(Debug, Clone, Default)]
pub struct TwccRecorder {
    /// unwrapped seq -> arrival time in 250 µs units
    arrivals: BTreeMap<i64, i64>,
    top: Option<i64>,
    next: Option<i64>,
    fb_count: u32,
    /// Feedback packets built so far.
    pub sent: u64,
}

impl TwccRecorder {
    pub fn new() -> Self {
        Self::default()
    }

    fn unwrap_seq(&self, seq: u16) -> i64 {
        let seq = i64::from(seq);
        let Some(top) = self.top else { return seq };
        let mut u = seq + (top - (top & 0xffff));
        if u - top > 0x8000 {
            u -= 0x1_0000;
        } else if top - u > 0x8000 {
            u += 0x1_0000;
        }
        u
    }

    /// Record one arrival. Sequence numbers already reported, or seen twice
    /// (relay + P2P twin), are ignored.
    pub fn add(&mut self, seq: u16, now_ms: f64) {
        let u = self.unwrap_seq(seq);
        let next = *self.next.get_or_insert(u);
        if u < next || self.arrivals.contains_key(&u) {
            return;
        }
        self.arrivals.insert(u, round(now_ms * 4.0) as i64);
        if self.top.is_none_or(|t| u > t) {
            self.top = Some(u);
        }
    }

    pub fn pending(&self) -> bool {
        matches!((self.next, self.top), (Some(n), Some(t)) if t >= n)
    }

    /// Feedback packets for what arrived since the last call (usually one).
    pub fn build(&mut self, sender_ssrc: u32, media_ssrc: u32) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let (Some(base), Some(top)) = (self.next, self.top) {
            if top < base {
                break;
            }
            let end = top.min(base + MAX_TWCC_PACKETS - 1);
            if self.arrivals.range(base..=end).next().is_none() {
                self.next = Some(end + 1);
                continue;
            }
            let fb_count = (self.fb_count & 0xff) as u8;
            self.fb_count += 1;
            // The range is at most 400 long and holds an arrival.
            if let Ok(pkt) =
                encode_twcc(sender_ssrc, media_ssrc, base, end, &self.arrivals, fb_count)
            {
                out.push(pkt);
            }
            let gone: Vec<i64> = self.arrivals.range(base..=end).map(|(&k, _)| k).collect();
            for k in gone {
                self.arrivals.remove(&k);
            }
            self.next = Some(end + 1);
            self.sent += 1;
        }
        out
    }
}

/// `encodeTwcc`: one transport-cc feedback for unwrapped sequence numbers
/// `base..=end`, arrival times in 250 µs units.
pub fn encode_twcc(
    sender_ssrc: u32,
    media_ssrc: u32,
    base: i64,
    end: i64,
    arrivals: &BTreeMap<i64, i64>,
    fb_count: u8,
) -> Result<Vec<u8>, RtcpError> {
    let count = u16::try_from(end - base + 1)
        .ok()
        .filter(|&c| c > 0)
        .ok_or(RtcpError::RangeTooLarge(end - base + 1))?;
    let first_q = *arrivals
        .range(base..=end)
        .next()
        .ok_or(RtcpError::NoArrival)?
        .1;
    let ref_units = first_q.div_euclid(256); // reference time: 64 ms units
    let ref_q = ref_units * 256;
    let mut symbols: Vec<u8> = Vec::with_capacity(usize::from(count));
    let mut deltas: Vec<i64> = Vec::new();
    let mut prev_q = ref_q;
    for s in base..=end {
        let Some(&q) = arrivals.get(&s) else {
            symbols.push(0);
            continue;
        };
        let d = q - prev_q;
        prev_q = q;
        if (0..=255).contains(&d) {
            symbols.push(1);
            deltas.push(d);
        } else {
            symbols.push(2);
            deltas.push(d.clamp(-32768, 32767));
        }
    }
    let mut chunks: Vec<u16> = Vec::new();
    let mut i = 0;
    while i < symbols.len() {
        let mut run = 1;
        while i + run < symbols.len() && symbols[i + run] == symbols[i] && run < 0x1fff {
            run += 1;
        }
        if run >= 8 {
            chunks.push((u16::from(symbols[i]) << 13) | run as u16);
            i += run;
            continue;
        }
        let mut v: u16 = 0xc000; // status vector, 2-bit symbols (7 per chunk)
        for k in 0..7 {
            let sym = symbols.get(i + k).copied().unwrap_or(0);
            v |= u16::from(sym) << (12 - 2 * k);
        }
        chunks.push(v);
        i += 7;
    }
    let delta_bytes: usize = symbols.iter().map(|&s| usize::from(s)).sum();
    let len = 4 + 8 + 8 + 2 * chunks.len() + delta_bytes;
    let padded = (len + 3) & !3;
    let mut b = vec![0u8; padded];
    b[0] = 0x8f;
    b[1] = PT_RTPFB;
    b[2..4].copy_from_slice(&((padded / 4 - 1) as u16).to_be_bytes());
    b[4..8].copy_from_slice(&sender_ssrc.to_be_bytes());
    b[8..12].copy_from_slice(&media_ssrc.to_be_bytes());
    b[12..14].copy_from_slice(&(base.cast_unsigned() as u16).to_be_bytes());
    b[14..16].copy_from_slice(&count.to_be_bytes());
    b[16..19].copy_from_slice(&(ref_units.cast_unsigned() as u32).to_be_bytes()[1..]);
    b[19] = fb_count;
    let mut o = 20;
    for c in chunks {
        b[o..o + 2].copy_from_slice(&c.to_be_bytes());
        o += 2;
    }
    let mut di = deltas.into_iter();
    for s in symbols {
        match s {
            1 => {
                b[o] = u8::try_from(di.next().unwrap_or(0)).unwrap_or(0);
                o += 1;
            }
            2 => {
                b[o..o + 2].copy_from_slice(&(di.next().unwrap_or(0) as i16).to_be_bytes());
                o += 2;
            }
            _ => {}
        }
    }
    Ok(b)
}

/// A parsed transport-cc feedback (`parseTwcc`).
#[derive(Clone, PartialEq, Eq)]
pub struct TwccFeedback {
    pub sender_ssrc: u32,
    pub media_ssrc: u32,
    pub base: u16,
    pub count: u16,
    /// Reference time, 64 ms units (24 bits).
    pub ref_units: u32,
    pub fb_count: u8,
    /// One symbol per packet: 0 not received, 1 small delta, 2 large delta,
    /// 3 reserved. Shorter than `count` if the chunks ran out.
    pub status: Vec<u8>,
    /// Receive deltas in 250 µs units, one per status 1 or 2.
    pub delta_q: Vec<i16>,
}

zalo_redact::redacted_debug!(struct TwccFeedback { sender_ssrc, media_ssrc, base, count, ref_units, fb_count });

/// `parseTwcc`. The JS pushed `undefined` for a missing 1-byte delta and
/// threw on a missing 2-byte one; both are [`RtcpError::Truncated`] here.
pub fn parse_twcc(b: &[u8]) -> Result<TwccFeedback, RtcpError> {
    if b.len() < 20 || b[0] & 0x1f != 15 || b[1] != PT_RTPFB {
        return Err(RtcpError::NotTwcc);
    }
    let count = be16(b, 14);
    let mut fb = TwccFeedback {
        sender_ssrc: be32(b, 4),
        media_ssrc: be32(b, 8),
        base: be16(b, 12),
        count,
        ref_units: u32::from_be_bytes([0, b[16], b[17], b[18]]),
        fb_count: b[19],
        status: Vec::new(),
        delta_q: Vec::new(),
    };
    let count = usize::from(count);
    let mut o = 20;
    while fb.status.len() < count && o + 2 <= b.len() {
        let c = be16(b, o);
        o += 2;
        if c & 0x8000 == 0 {
            let sym = ((c >> 13) & 3) as u8;
            let run = usize::from(c & 0x1fff);
            let n = run.min(count - fb.status.len());
            fb.status.extend(std::iter::repeat_n(sym, n));
        } else if c & 0x4000 != 0 {
            for k in 0..7 {
                if fb.status.len() >= count {
                    break;
                }
                fb.status.push(((c >> (12 - 2 * k)) & 3) as u8);
            }
        } else {
            for k in 0..14 {
                if fb.status.len() >= count {
                    break;
                }
                fb.status.push(((c >> (13 - k)) & 1) as u8);
            }
        }
    }
    for &s in &fb.status {
        match s {
            1 => {
                let v = *b.get(o).ok_or(RtcpError::Truncated)?;
                fb.delta_q.push(i16::from(v));
                o += 1;
            }
            2 => {
                let v = b.get(o..o + 2).ok_or(RtcpError::Truncated)?;
                fb.delta_q.push(i16::from_be_bytes([v[0], v[1]]));
                o += 2;
            }
            _ => {}
        }
    }
    Ok(fb)
}

// --- reports, key frame and NACK requests --------------------------------------

/// NTP timestamp `(msw, lsw)` of a Unix millisecond time (`ntpNow`).
pub fn ntp_now(now_ms: f64) -> (u32, u32) {
    let sec = (now_ms / 1000.0).floor();
    let frac = (((now_ms % 1000.0) / 1000.0) * 4_294_967_296.0).floor();
    (
        to_uint32(sec + f64::from(NTP_EPOCH_OFFSET)),
        to_uint32(frac),
    )
}

/// One RFC 3550 reception report block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReportBlock {
    pub ssrc: u32,
    pub fraction_lost: u8,
    /// Cumulative lost, written as 24-bit two's complement.
    pub cum_lost: i32,
    pub ext_high_seq: u32,
    pub jitter: u32,
    pub lsr: u32,
    pub dlsr: u32,
}

impl ReportBlock {
    fn write(&self, buf: &mut [u8]) {
        buf[0..4].copy_from_slice(&self.ssrc.to_be_bytes());
        buf[4] = self.fraction_lost;
        buf[5..8].copy_from_slice(&(self.cum_lost.cast_unsigned() & 0xff_ffff).to_be_bytes()[1..]);
        buf[8..12].copy_from_slice(&self.ext_high_seq.to_be_bytes());
        buf[12..16].copy_from_slice(&self.jitter.to_be_bytes());
        buf[16..20].copy_from_slice(&self.lsr.to_be_bytes());
        buf[20..24].copy_from_slice(&self.dlsr.to_be_bytes());
    }
}

/// Most reception report blocks one SR/RR can carry (5-bit count).
pub const MAX_REPORT_BLOCKS: usize = 31;

/// JS: `0x80 | blocks.length` stored into a byte. From 32 blocks on that set
/// the padding bit (and from 64 the version bits), so a receiver would strip
/// "padding" from the end of the report; such counts are refused instead.
/// `ZaloCall` sends 0 or 1 block, which is unaffected.
fn rc_byte(blocks: usize) -> Result<u8, RtcpError> {
    if blocks > MAX_REPORT_BLOCKS {
        return Err(RtcpError::TooManyBlocks(blocks));
    }
    Ok(0x80 | blocks as u8)
}

/// Sender report (PT 200) with reception blocks, as `ZaloCall`'s 52-byte SR.
#[derive(Debug, Clone, PartialEq)]
pub struct SenderReport {
    pub ssrc: u32,
    /// Unix milliseconds, for the NTP timestamp.
    pub now_ms: f64,
    pub rtp_ts: u32,
    pub packets: u32,
    pub octets: u32,
    pub blocks: Vec<ReportBlock>,
}

impl SenderReport {
    /// Fails with more than [`MAX_REPORT_BLOCKS`] blocks.
    pub fn build(&self) -> Result<Vec<u8>, RtcpError> {
        let rc = rc_byte(self.blocks.len())?;
        let mut b = vec![0u8; 28 + 24 * self.blocks.len()];
        b[0] = rc;
        b[1] = PT_SR;
        let words = (b.len() / 4 - 1) as u16;
        b[2..4].copy_from_slice(&words.to_be_bytes());
        b[4..8].copy_from_slice(&self.ssrc.to_be_bytes());
        let (msw, lsw) = ntp_now(self.now_ms);
        b[8..12].copy_from_slice(&msw.to_be_bytes());
        b[12..16].copy_from_slice(&lsw.to_be_bytes());
        b[16..20].copy_from_slice(&self.rtp_ts.to_be_bytes());
        b[20..24].copy_from_slice(&self.packets.to_be_bytes());
        b[24..28].copy_from_slice(&self.octets.to_be_bytes());
        for (i, blk) in self.blocks.iter().enumerate() {
            blk.write(&mut b[28 + 24 * i..]);
        }
        Ok(b)
    }
}

/// Receiver report (PT 201), for a stream we only receive (video). Fails with
/// more than [`MAX_REPORT_BLOCKS`] blocks.
pub fn build_rr(ssrc: u32, blocks: &[ReportBlock]) -> Result<Vec<u8>, RtcpError> {
    let rc = rc_byte(blocks.len())?;
    let mut b = vec![0u8; 8 + 24 * blocks.len()];
    b[0] = rc;
    b[1] = PT_RR;
    let words = (b.len() / 4 - 1) as u16;
    b[2..4].copy_from_slice(&words.to_be_bytes());
    b[4..8].copy_from_slice(&ssrc.to_be_bytes());
    for (i, blk) in blocks.iter().enumerate() {
        blk.write(&mut b[8 + 24 * i..]);
    }
    Ok(b)
}

/// SDES with an empty CNAME: the 12 bytes `ZaloCall` appends.
pub fn build_sdes(ssrc: u32) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0] = 0x81;
    b[1] = PT_SDES;
    b[2..4].copy_from_slice(&2_u16.to_be_bytes());
    b[4..8].copy_from_slice(&ssrc.to_be_bytes());
    b[8] = 1; // CNAME, length 0, end of list
    b
}

/// Picture loss indication (PSFB fmt 1).
pub fn build_pli(sender_ssrc: u32, media_ssrc: u32) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0] = 0x81;
    b[1] = PT_PSFB;
    b[2..4].copy_from_slice(&2_u16.to_be_bytes());
    b[4..8].copy_from_slice(&sender_ssrc.to_be_bytes());
    b[8..12].copy_from_slice(&media_ssrc.to_be_bytes());
    b
}

/// Generic NACK (RTPFB fmt 1): `seqs` oldest first; one PID + BLP per run of
/// up to 17 packets.
pub fn build_nack(sender_ssrc: u32, media_ssrc: u32, seqs: &[u16]) -> Vec<u8> {
    let mut items: Vec<(u16, u16)> = Vec::new();
    let mut i = 0;
    while i < seqs.len() {
        let pid = seqs[i];
        let mut blp: u16 = 0;
        let mut j = i + 1;
        while j < seqs.len() {
            let d = seqs[j].wrapping_sub(pid);
            if !(1..=16).contains(&d) {
                break;
            }
            blp |= 1 << (d - 1);
            j += 1;
        }
        items.push((pid, blp));
        i = j;
    }
    let mut b = vec![0u8; 12 + 4 * items.len()];
    b[0] = 0x81;
    b[1] = PT_RTPFB;
    let words = (b.len() / 4 - 1) as u16;
    b[2..4].copy_from_slice(&words.to_be_bytes());
    b[4..8].copy_from_slice(&sender_ssrc.to_be_bytes());
    b[8..12].copy_from_slice(&media_ssrc.to_be_bytes());
    for (i, (pid, blp)) in items.into_iter().enumerate() {
        b[12 + 4 * i..14 + 4 * i].copy_from_slice(&pid.to_be_bytes());
        b[14 + 4 * i..16 + 4 * i].copy_from_slice(&blp.to_be_bytes());
    }
    b
}

/// Full intra request (PSFB fmt 4) for `media_ssrc`, with command sequence number `seq`.
pub fn build_fir(sender_ssrc: u32, media_ssrc: u32, seq: u8) -> [u8; 20] {
    let mut b = [0u8; 20];
    b[0] = 0x84;
    b[1] = PT_PSFB;
    b[2..4].copy_from_slice(&4_u16.to_be_bytes());
    b[4..8].copy_from_slice(&sender_ssrc.to_be_bytes());
    // Media source of the header is 0; the FCI names the stream.
    b[12..16].copy_from_slice(&media_ssrc.to_be_bytes());
    b[16] = seq;
    b
}

/// Feedback in a received RTCP compound that asks something of a sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feedback {
    /// Picture loss indication (PSFB fmt 1): send a key frame.
    Pli { sender: u32, media: u32 },
    /// Full intra request (PSFB fmt 4): send a key frame. `media` is the FCI's SSRC.
    Fir { sender: u32, media: u32 },
    /// Generic NACK (RTPFB fmt 1): resend these packets.
    Nack {
        sender: u32,
        media: u32,
        seqs: Vec<u16>,
    },
}

/// The loss share (of 256) a sender or receiver report of the compound gives about `ssrc`.
pub fn reported_loss(buf: &[u8], ssrc: u32) -> Option<u8> {
    let mut o = 0;
    while o + 8 <= buf.len() && buf[o] >> 6 == 2 {
        let len = (usize::from(be16(buf, o + 2)) + 1) * 4;
        let pkt = buf.get(o..o + len)?;
        // Sender reports carry 20 bytes of sender info before the blocks.
        let start = match pkt[1] {
            200 => Some(28),
            201 => Some(8),
            _ => None,
        };
        if let Some(start) = start {
            let count = usize::from(pkt[0] & 0x1f);
            for block in pkt
                .get(start..)
                .unwrap_or(&[])
                .as_chunks::<24>()
                .0
                .iter()
                .take(count)
            {
                if be32(block, 0) == ssrc {
                    return Some(block[4]);
                }
            }
        }
        o += len;
    }
    None
}

/// The PLI, FIR and NACK messages of a compound RTCP packet (other types are skipped). Stops at
/// the first malformed header.
pub fn parse_feedback(buf: &[u8]) -> Vec<Feedback> {
    let mut out = Vec::new();
    let mut o = 0;
    while o + 12 <= buf.len() {
        if buf[o] >> 6 != 2 {
            break;
        }
        let len = (usize::from(be16(buf, o + 2)) + 1) * 4;
        let Some(pkt) = buf.get(o..o + len) else {
            break;
        };
        let fmt = pkt[0] & 0x1f;
        let sender = be32(pkt, 4);
        let media = be32(pkt, 8);
        match (pkt[1], fmt) {
            (PT_PSFB, 1) => out.push(Feedback::Pli { sender, media }),
            (PT_PSFB, 4) => {
                // One FCI entry of 8 bytes per requested stream.
                for fci in pkt[12..].as_chunks::<8>().0 {
                    out.push(Feedback::Fir {
                        sender,
                        media: be32(fci, 0),
                    });
                }
            }
            (PT_RTPFB, 1) => {
                let mut seqs = Vec::new();
                for fci in pkt[12..].as_chunks::<4>().0 {
                    let pid = be16(fci, 0);
                    let blp = be16(fci, 2);
                    seqs.push(pid);
                    for bit in 0..16u16 {
                        if blp & (1 << bit) != 0 {
                            seqs.push(pid.wrapping_add(bit + 1));
                        }
                    }
                }
                out.push(Feedback::Nack {
                    sender,
                    media,
                    seqs,
                });
            }
            _ => {}
        }
        o += len;
    }
    out
}

/// A hole of at most this many sequence numbers is `NACKed`; a larger jump is a
/// seek (ask for a key frame instead).
pub const NACK_MAX_HOLE: u16 = 64;
pub const NACK_RETRY_MS: f64 = 40.0;
pub const NACK_MAX_TRIES: u32 = 5;
pub const NACK_DROP_MS: f64 = 400.0;
pub const NACK_KEEP: usize = 128;

#[derive(Debug, Clone, Copy)]
struct Miss {
    at: f64,
    tries: u32,
}

#[derive(Debug, Clone)]
struct NackStream {
    highest: u16,
    /// Insertion-ordered, as the JS `Map`.
    miss: Vec<(u16, Miss)>,
}

impl NackStream {
    fn remove(&mut self, seq: u16) {
        if let Some(i) = self.miss.iter().position(|(s, _)| *s == seq) {
            self.miss.remove(i);
        }
    }

    fn due(&mut self, ssrc: u32, now: f64) -> Option<NackRequest> {
        let mut seqs = Vec::new();
        self.miss.retain_mut(|(seq, info)| {
            if now - info.at > NACK_DROP_MS {
                return false;
            }
            if info.tries >= NACK_MAX_TRIES || now < info.at + f64::from(info.tries) * NACK_RETRY_MS
            {
                return true;
            }
            info.tries += 1;
            seqs.push(*seq);
            true
        });
        if seqs.is_empty() {
            return None;
        }
        let high = self.highest;
        // Oldest first, so 65535 then 0 stays one NACK item across the wrap.
        seqs.sort_by_key(|&s| std::cmp::Reverse(high.wrapping_sub(s)));
        Some(NackRequest { ssrc, seqs })
    }
}

/// Sequence numbers to NACK now for one sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NackRequest {
    pub ssrc: u32,
    pub seqs: Vec<u16>,
}

/// `NackTracker`: lost video packets per sender. A hole is asked for at once,
/// then every 40 ms, five times, and forgotten after 400 ms.
#[derive(Debug, Clone, Default)]
pub struct NackTracker {
    streams: HashMap<u32, NackStream>,
}

impl NackTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// One received RTP sequence number. Returns what to NACK now (the JS
    /// returned an array of zero or one such entries).
    pub fn note(&mut self, ssrc: u32, seq: u16, now: f64) -> Option<NackRequest> {
        let Some(st) = self.streams.get_mut(&ssrc) else {
            self.streams.insert(
                ssrc,
                NackStream {
                    highest: seq,
                    miss: Vec::new(),
                },
            );
            return None;
        };
        let ahead = seq.wrapping_sub(st.highest);
        if ahead == 0 {
            return st.due(ssrc, now);
        }
        if ahead >= 0x8000 {
            st.remove(seq);
            return st.due(ssrc, now);
        }
        if ahead > NACK_MAX_HOLE {
            st.highest = seq;
            st.miss.clear();
            return None;
        }
        for d in 1..ahead {
            let missing = st.highest.wrapping_add(d);
            if !st.miss.iter().any(|(s, _)| *s == missing) {
                st.miss.push((missing, Miss { at: now, tries: 0 }));
            }
        }
        st.highest = seq;
        st.remove(seq);
        if st.miss.len() > NACK_KEEP {
            let excess = st.miss.len() - NACK_KEEP;
            st.miss.drain(..excess);
        }
        st.due(ssrc, now)
    }
}

// --- reception statistics (RFC 3550 A.1 / A.3 / 6.4.1) ---------------------------

const SEEN_KEEP: usize = 512;

/// `RxStats`: reception statistics of one incoming stream.
#[derive(Debug, Clone)]
pub struct RxStats {
    clock_hz: f64,
    pub ssrc: u32,
    pub started: bool,
    base_seq: u16,
    max_seq: u16,
    cycles: i64,
    received: i64,
    expected_prior: i64,
    received_prior: i64,
    jitter: f64,
    transit: Option<f64>,
    /// Extended seqs of the last 512 packets: relay + P2P deliver twice.
    seen: HashSet<i64>,
    seen_order: VecDeque<i64>,
    lsr: u32,
    lsr_at: f64,
}

impl RxStats {
    pub fn new(clock_hz: u32) -> Self {
        Self {
            clock_hz: f64::from(clock_hz),
            ssrc: 0,
            started: false,
            base_seq: 0,
            max_seq: 0,
            cycles: 0,
            received: 0,
            expected_prior: 0,
            received_prior: 0,
            jitter: 0.0,
            transit: None,
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
            lsr: 0,
            lsr_at: 0.0,
        }
    }

    /// One received RTP packet. Packets under 12 bytes are ignored (the JS
    /// threw reading them).
    pub fn on_packet(&mut self, rtp: &[u8], now_ms: f64) {
        if rtp.len() < 12 {
            return;
        }
        let seq = be16(rtp, 2);
        let ts = be32(rtp, 4);
        if self.started {
            let d = seq.wrapping_sub(self.max_seq);
            if d != 0 && d < 0x8000 {
                if seq < self.max_seq {
                    self.cycles += 0x1_0000;
                }
                self.max_seq = seq;
            }
        } else {
            self.started = true;
            self.ssrc = be32(rtp, 8);
            self.base_seq = seq;
            self.max_seq = seq;
        }
        let ext = self.cycles + i64::from(seq);
        if !self.seen.insert(ext) {
            return;
        }
        self.seen_order.push_back(ext);
        if self.seen_order.len() > SEEN_KEEP
            && let Some(old) = self.seen_order.pop_front()
        {
            self.seen.remove(&old);
        }
        self.received += 1;
        let arrival = (now_ms * self.clock_hz) / 1000.0;
        let transit = arrival - f64::from(ts);
        if let Some(prev) = self.transit {
            let dd = (transit - prev).abs();
            self.jitter += (dd - self.jitter) / 16.0;
        }
        self.transit = Some(transit);
    }

    /// The peer's sender report: remember its time for our LSR / DLSR.
    /// Ignored under 28 bytes.
    pub fn on_sr(&mut self, buf: &[u8], now_ms: f64) {
        if buf.len() < 28 {
            return;
        }
        self.lsr = ((be32(buf, 8) & 0xffff) << 16) | (be32(buf, 12) >> 16);
        self.lsr_at = now_ms;
    }

    /// The reception report block for this interval, `None` before any packet.
    pub fn block(&mut self, now_ms: f64) -> Option<ReportBlock> {
        if !self.started {
            return None;
        }
        let ext_high = self.cycles + i64::from(self.max_seq);
        let expected = ext_high - i64::from(self.base_seq) + 1;
        let received = self.received;
        let lost = expected - received;
        let exp_int = expected - self.expected_prior;
        let rec_int = received - self.received_prior;
        self.expected_prior = expected;
        self.received_prior = received;
        let lost_int = exp_int - rec_int;
        let fraction = if exp_int <= 0 || lost_int <= 0 {
            0
        } else {
            u8::try_from(((lost_int * 256) / exp_int).min(255)).unwrap_or(255)
        };
        // JS truthiness: 0 and NaN mean "no SR yet".
        let dlsr = if self.lsr_at != 0.0 && !self.lsr_at.is_nan() {
            to_uint32(round(((now_ms - self.lsr_at) * 65536.0) / 1000.0))
        } else {
            0
        };
        Some(ReportBlock {
            ssrc: self.ssrc,
            fraction_lost: fraction,
            cum_lost: lost.clamp(-0x80_0000, 0x7f_ffff) as i32,
            ext_high_seq: ext_high.cast_unsigned() as u32,
            jitter: to_uint32(round(self.jitter)),
            lsr: self.lsr,
            dlsr,
        })
    }
}

/// Which RTP stream / RTCP channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Video,
}

/// How many of each RTCP packet [`RtcpFeedback`] produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RtcpCounters {
    pub twcc: u64,
    pub reports: u64,
    pub pli: u64,
    pub nack: u64,
}

/// `RtcpFeedback`: all of the above for one call. Feed it every received RTP
/// / RTCP packet, ask it for what to send.
#[derive(Debug, Clone)]
pub struct RtcpFeedback {
    pub local_ssrc: u32,
    pub twcc: TwccRecorder,
    pub audio: RxStats,
    pub video: RxStats,
    /// Media SSRC of the peer (its UID), from the first packet; 0 before.
    pub peer_ssrc: u32,
    pub counters: RtcpCounters,
}

impl RtcpFeedback {
    pub fn new(local_ssrc: u32) -> Self {
        Self {
            local_ssrc,
            twcc: TwccRecorder::new(),
            audio: RxStats::new(16_000),
            video: RxStats::new(90_000),
            peer_ssrc: 0,
            counters: RtcpCounters::default(),
        }
    }

    fn stats(&mut self, kind: MediaKind) -> &mut RxStats {
        match kind {
            MediaKind::Audio => &mut self.audio,
            MediaKind::Video => &mut self.video,
        }
    }

    pub fn on_rtp(&mut self, kind: MediaKind, rtp: &[u8], now_ms: f64) {
        if rtp.len() < 12 {
            return;
        }
        if self.peer_ssrc == 0 {
            self.peer_ssrc = be32(rtp, 8);
        }
        if let Some(tw) = read_tw_seq(rtp) {
            self.twcc.add(tw, now_ms);
        }
        self.stats(kind).on_packet(rtp, now_ms);
    }

    /// Compound RTCP from the peer: remember its SR time for our DLSR.
    pub fn on_rtcp(&mut self, kind: MediaKind, buf: &[u8], now_ms: f64) {
        let st = self.stats(kind);
        let mut o = 0;
        while o + 4 <= buf.len() {
            if buf[o] >> 6 != 2 {
                return;
            }
            let len = (usize::from(be16(buf, o + 2)) + 1) * 4;
            if buf[o + 1] == PT_SR && o + len <= buf.len() {
                st.on_sr(&buf[o..o + len], now_ms);
            }
            o += len;
        }
    }

    pub fn twcc_packets(&mut self) -> Vec<Vec<u8>> {
        if self.peer_ssrc == 0 {
            return Vec::new();
        }
        let pk = self.twcc.build(self.local_ssrc, self.peer_ssrc);
        self.counters.twcc += pk.len() as u64;
        pk
    }

    /// Audio channel: SR (we send audio) with the audio reception block, + SDES.
    pub fn audio_report(&mut self, now_ms: f64, rtp_ts: u32, packets: u32, octets: u32) -> Vec<u8> {
        let blk = self.audio.block(now_ms);
        self.counters.reports += 1;
        let mut out = SenderReport {
            ssrc: self.local_ssrc,
            now_ms,
            rtp_ts,
            packets,
            octets,
            blocks: blk.into_iter().collect(),
        }
        .build()
        .expect("at most one block");
        out.extend_from_slice(&build_sdes(self.local_ssrc));
        out
    }

    /// Video channel: RR with the video reception block, + SDES. `None` before any video.
    pub fn video_report(&mut self, now_ms: f64) -> Option<Vec<u8>> {
        let blk = self.video.block(now_ms)?;
        self.counters.reports += 1;
        let mut out = build_rr(self.local_ssrc, &[blk]).expect("one block");
        out.extend_from_slice(&build_sdes(self.local_ssrc));
        Some(out)
    }

    pub fn pli(&mut self) -> Option<[u8; 12]> {
        if !self.video.started {
            return None;
        }
        self.counters.pli += 1;
        Some(build_pli(self.local_ssrc, self.video.ssrc))
    }
}

#[cfg(test)]
mod loss_tests {
    use super::*;

    #[test]
    fn a_receiver_report_about_us_is_read() {
        // RR (PT 201), one block: ssrc 7, fraction lost 64.
        let mut rr = vec![0x81, 201, 0, 7, 0, 0, 0, 9];
        rr.extend([0, 0, 0, 7, 64]);
        rr.extend([0; 19]);
        assert_eq!(reported_loss(&rr, 7), Some(64));
        assert_eq!(reported_loss(&rr, 8), None);
        assert_eq!(reported_loss(&rr[..10], 7), None);
    }
}
