//! RTP headers as `ZaloCall` writes them (port of `native-engine/rtp.js`).
//!
//! 1-1 audio (capture 2026-09-29):
//! `90 70 | seq | ts | ssrc | be de 00 01 | 51 <tw seq hi> <tw seq lo> 00`:
//! V=2, X=1, PT 112 (opus/16000/1), timestamp +320 per 20 ms frame, SSRC = the
//! local UID, one RFC 8285 one-byte extension id 5 (transport-wide sequence).
//!
//! Group calls add abs-send-time (id 3), the SFU layer extension (id 12 short /
//! 14 long), the frame capture time on the NTP clock (id 13), and on audio the
//! RFC 6464 audio level (id 2). See the comments in `rtp.js` for the captures
//! each layout was checked against.

use crate::js::to_uint32;

/// Opus/16000/1 payload type.
pub const AUDIO_PT: u8 = 112;
/// Samples per 20 ms frame at 16 kHz.
pub const FRAME_SAMPLES: u32 = 320;
/// One-byte extension id of the transport-wide sequence number.
pub const TWCC_EXT_ID: u8 = 5;
/// One-byte extension id of the RFC 6464 audio level.
pub const AUDIO_LEVEL_EXT_ID: u8 = 2;
/// One-byte extension id of abs-send-time.
pub const ABS_SEND_TIME_EXT_ID: u8 = 3;
/// One-byte extension id of the capture time (NTP clock).
pub const CAPTURE_NTP_EXT_ID: u8 = 13;
/// Default first byte of the SFU extension (the JS reads `ZCALL_SFU_BYTE0`).
pub const DEFAULT_SFU_BYTE0: u8 = 0x03;
/// Seconds from 1900-01-01 (NTP) to 1970-01-01 (Unix).
pub const NTP_UNIX_OFFSET: u32 = 2_208_988_800;

/// The 20-byte 1-1 audio header (`buildAudioRtpHeader` / `readAudioRtpHeader`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioRtpHeader {
    pub marker: bool,
    /// Payload type, 7 bits ([`AUDIO_PT`] by default).
    pub pt: u8,
    pub seq: u16,
    pub ts: u32,
    pub ssrc: u32,
    /// Transport-wide sequence number. `read` gives `None` when the first
    /// extension element is not id 5; `build` writes 0 for `None`.
    pub tw_seq: Option<u16>,
}

impl AudioRtpHeader {
    /// Serialize to the 20-byte header `ZaloCall` sends.
    pub fn build(&self) -> [u8; 20] {
        let mut h = [0u8; 20];
        h[0] = 0x90;
        h[1] = (if self.marker { 0x80 } else { 0 }) | (self.pt & 0x7f);
        h[2..4].copy_from_slice(&self.seq.to_be_bytes());
        h[4..8].copy_from_slice(&self.ts.to_be_bytes());
        h[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
        h[12..14].copy_from_slice(&0xbede_u16.to_be_bytes());
        h[14..16].copy_from_slice(&1_u16.to_be_bytes());
        h[16] = (TWCC_EXT_ID << 4) | 1;
        h[17..19].copy_from_slice(&self.tw_seq.unwrap_or(0).to_be_bytes());
        h[19] = 0;
        h
    }

    /// Read the fields back. `None` unless the packet is at least 20 bytes,
    /// starts with `0x90` and carries the `0xbede` profile at offset 12.
    pub fn read(rtp: &[u8]) -> Option<Self> {
        if rtp.len() < 20 || rtp[0] != 0x90 || be16(rtp, 12) != 0xbede {
            return None;
        }
        Some(Self {
            marker: rtp[1] & 0x80 != 0,
            pt: rtp[1] & 0x7f,
            seq: be16(rtp, 2),
            ts: be32(rtp, 4),
            ssrc: be32(rtp, 8),
            tw_seq: (rtp[16] >> 4 == TWCC_EXT_ID).then(|| be16(rtp, 17)),
        })
    }
}

/// The SFU extension registered for a group call's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SfuExt {
    /// Extension id; 0 picks the default (14 long, 12 short), as the JS `||` did.
    pub id: u8,
    /// Long form: 7 data bytes (id 14) instead of 3 (id 12).
    pub long: bool,
}

/// Group video header (`buildGroupVideoRtpHeader`): abs-send-time, transport-cc,
/// SFU layer, capture time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupVideoRtpHeader {
    pub seq: u16,
    pub ts: u32,
    pub ssrc: u32,
    pub tw_seq: u16,
    pub marker: bool,
    pub pt: u8,
    /// `None` behaves as the JS `sfu` being null: a short id 12 element.
    pub sfu: Option<SfuExt>,
    /// Packet counter of the layer (SFU bytes 1-2).
    pub layer_seq: u16,
    /// Frame capture time, Unix milliseconds.
    pub capture_ms: f64,
    /// Send time, Unix milliseconds.
    pub send_ms: f64,
    /// SFU byte 0 (`ZCALL_SFU_BYTE0` in the JS, default [`DEFAULT_SFU_BYTE0`]).
    pub sfu_byte0: u8,
}

impl GroupVideoRtpHeader {
    pub fn build(&self) -> Vec<u8> {
        let long = self.sfu.is_some_and(|s| s.long);
        let id = match self.sfu {
            Some(s) if s.id != 0 => s.id,
            _ if long => 14,
            _ => 12,
        };
        let data_len = if long { 7 } else { 3 };
        let ext_bytes = 4 + 3 + (1 + data_len) + 8;
        let padded = (ext_bytes + 3) & !3;
        let mut h = vec![0u8; 12 + 4 + padded];
        h[0] = 0x90;
        h[1] = (if self.marker { 0x80 } else { 0 }) | (self.pt & 0x7f);
        h[2..4].copy_from_slice(&self.seq.to_be_bytes());
        h[4..8].copy_from_slice(&self.ts.to_be_bytes());
        h[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
        h[12..14].copy_from_slice(&0xbede_u16.to_be_bytes());
        h[14..16].copy_from_slice(&((padded / 4) as u16).to_be_bytes());
        let mut o = 16;
        h[o] = (ABS_SEND_TIME_EXT_ID << 4) | 2;
        o += 1;
        // (ms << 18) / 1000, 24 bits
        let abs = to_uint32((self.send_ms * 262.144).floor() % 16_777_216.0);
        h[o..o + 3].copy_from_slice(&abs.to_be_bytes()[1..]);
        o += 3;
        h[o] = (TWCC_EXT_ID << 4) | 1;
        h[o + 1..o + 3].copy_from_slice(&self.tw_seq.to_be_bytes());
        o += 3;
        h[o] = ((id & 0x0f) << 4) | if long { 6 } else { 2 };
        h[o + 1] = self.sfu_byte0;
        h[o + 2..o + 4].copy_from_slice(&self.layer_seq.to_be_bytes());
        o += 4;
        if long {
            o += 4;
        }
        write_capture_ntp(&mut h, o, self.capture_ms);
        h
    }
}

/// Group audio header (`buildGroupAudioRtpHeader`): audio level (id 2) and
/// capture time (id 13), no transport-cc. 28 bytes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupAudioRtpHeader {
    pub seq: u16,
    pub ts: u32,
    pub ssrc: u32,
    pub marker: bool,
    pub pt: u8,
    /// Frame capture time, Unix milliseconds.
    pub capture_ms: f64,
    /// -dBov, clamped to 0..=127 (127 is silence; the JS default).
    pub level: i32,
}

impl GroupAudioRtpHeader {
    pub fn build(&self) -> [u8; 28] {
        let mut h = [0u8; 28];
        h[0] = 0x90;
        h[1] = (if self.marker { 0x80 } else { 0 }) | (self.pt & 0x7f);
        h[2..4].copy_from_slice(&self.seq.to_be_bytes());
        h[4..8].copy_from_slice(&self.ts.to_be_bytes());
        h[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
        h[12..14].copy_from_slice(&0xbede_u16.to_be_bytes());
        h[14..16].copy_from_slice(&3_u16.to_be_bytes());
        h[16] = AUDIO_LEVEL_EXT_ID << 4;
        h[17] = u8::try_from(self.level.clamp(0, 127)).unwrap_or(0);
        write_capture_ntp(&mut h, 18, self.capture_ms);
        h
    }
}

/// id 13 element at `o`: header byte, low 24 bits of the NTP seconds, 32-bit
/// fraction. Returns the offset after it. `h` must have 8 bytes from `o`.
fn write_capture_ntp(h: &mut [u8], o: usize, capture_ms: f64) -> usize {
    h[o] = (CAPTURE_NTP_EXT_ID << 4) | 6;
    let ntp = capture_ms / 1000.0 + f64::from(NTP_UNIX_OFFSET);
    let sec = ntp.floor();
    let frac = to_uint32(((ntp - sec) * 4_294_967_296.0).floor());
    h[o + 1..o + 4].copy_from_slice(&to_uint32(sec).to_be_bytes()[1..]);
    h[o + 4..o + 8].copy_from_slice(&frac.to_be_bytes());
    o + 8
}

pub(crate) fn be16(b: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([b[o], b[o + 1]])
}

pub(crate) fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
