//! SRTP `AES_CM_128_HMAC_SHA1_80` as Zalo's zrtc uses it (libsrtp2); port of
//! `native-engine/srtp-aes.js`.
//!
//! The master key and salt are the first 30 bytes of the call's `sessId`
//! (when `srtpKey` is empty), the session keys come from the RFC 3711 KDF, and
//! the packet is `RTP header + AES-CM payload + 10-byte HMAC-SHA1 tag`, the tag
//! covering header, ciphertext and the big-endian 32-bit ROC.
//!
//! Group calls with `srtpNoSeq` / `audSrtpNoSeq` use AES-CM with packet index 0
//! and no tag (libsrtp `aes_cm_128_null_auth`, with seq 0 written into the
//! header around protect/unprotect); the header keeps the real seq.
//!
//! # noSeq packets are unauthenticated
//!
//! In noSeq mode the peer sends no tag at all (`srtp-aes.js` writes
//! `header || ciphertext` in `protectRtp` and reads the whole payload as
//! ciphertext in `unprotectRtp`; the zrtc suite is `null_auth`). There is
//! nothing to verify: anyone on the path can forge or flip bits in such a
//! packet, and since every packet of an SSRC reuses the same keystream
//! (index 0), XOR-ing two payloads cancels the encryption too. That is the
//! protocol, not this port. [`unprotect_rtp_no_seq`] therefore returns an
//! [`Unauthenticated`] wrapper, and the tag-checked [`unprotect_rtp`] has no
//! noSeq switch, so code cannot treat the two alike by accident.

use aes::Aes128;
use ctr::Ctr128BE;
use ctr::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

use crate::rtp::{be16, be32};

/// Length of the master key + master salt.
pub const MASTER_LEN: usize = 30;
/// Length of the truncated HMAC-SHA1 tag.
pub const AUTH_TAG_LEN: usize = 10;

/// Longest payload one packet can carry: 2^16 AES blocks (1 MiB). The JS
/// keystream counter is 16 bits and wraps without carry, so a longer payload
/// would reuse its own keystream (RFC 3711 likewise caps a packet at 2^16
/// keystream blocks). UDP datagrams are far smaller, so the official client
/// never comes near it.
pub const MAX_PAYLOAD_LEN: usize = 16 * 0x1_0000;

/// Smallest payload [`unprotect_rtp_no_seq`] accepts: one byte (an Opus TOC
/// byte or an H.264 NAL header; an empty media payload carries nothing).
pub const NO_SEQ_MIN_PAYLOAD: usize = 1;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SrtpError {
    /// `sessionKeys`: "master key+salt must be 30 bytes".
    #[error("master key+salt must be 30 bytes, got {0}")]
    MasterTooShort(usize),
    /// `masterFromSessId`: "sessId shorter than 30".
    #[error("sessId shorter than 30 bytes, got {0}")]
    SessIdTooShort(usize),
    /// The payload exceeds [`MAX_PAYLOAD_LEN`] (the keystream would repeat).
    #[error("payload of {0} bytes exceeds the 1 MiB AES-CM keystream")]
    PayloadTooLong(usize),
}

/// Session keys derived from the master key and salt.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionKeys {
    /// AES-128 session encryption key (KDF label 0).
    pub enc: [u8; 16],
    /// HMAC-SHA1 session authentication key (KDF label 1).
    pub auth: [u8; 20],
    /// Session salt (KDF label 2).
    pub salt: [u8; 14],
}

impl core::fmt::Debug for SessionKeys {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SessionKeys { .. }")
    }
}

/// AES-CM keystream as `aesCmExpand` makes it: blocks `E(k, iv[0..14] || ctr16)`
/// for a 16-bit counter starting at 0. The counter wraps after 65536 blocks
/// (1 MiB) without carrying into byte 13, so the keystream repeats from there;
/// the public functions refuse payloads past [`MAX_PAYLOAD_LEN`], so only the
/// first period is ever used.
fn aes_cm_xor(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    const PERIOD: usize = 16 * 0x1_0000;
    let mut start = *iv;
    start[14] = 0;
    start[15] = 0;
    for chunk in data.chunks_mut(PERIOD) {
        // Within one period a 128-bit big-endian counter from `start` only
        // touches bytes 14..16, which is exactly the JS block layout.
        let mut c = Ctr128BE::<Aes128>::new(key.into(), (&start).into());
        c.apply_keystream(chunk);
    }
}

fn aes_cm_expand<const N: usize>(key: &[u8; 16], iv: &[u8; 16]) -> [u8; N] {
    let mut out = [0u8; N];
    aes_cm_xor(key, iv, &mut out);
    out
}

fn kdf<const N: usize>(master_key: &[u8; 16], master_salt: &[u8; 14], label: u8) -> [u8; N] {
    let mut x = [0u8; 16];
    x[..14].copy_from_slice(master_salt);
    x[7] ^= label;
    aes_cm_expand(master_key, &x)
}

/// `sessionKeys`: RFC 3711 KDF (key derivation rate 0, index 0) over the first
/// 30 bytes of `master30` (16 key + 14 salt). Extra bytes are ignored.
pub fn session_keys(master30: &[u8]) -> Result<SessionKeys, SrtpError> {
    if master30.len() < MASTER_LEN {
        return Err(SrtpError::MasterTooShort(master30.len()));
    }
    let mk: &[u8; 16] = master30[..16].try_into().expect("16 bytes");
    let ms: &[u8; 14] = master30[16..30].try_into().expect("14 bytes");
    Ok(SessionKeys {
        enc: kdf(mk, ms, 0x00),
        auth: kdf(mk, ms, 0x01),
        salt: kdf(mk, ms, 0x02),
    })
}

/// `masterFromSessId`: the first 30 bytes of the session id (UTF-8 of a
/// string session id).
pub fn master_from_sess_id(sess_id: &[u8]) -> Result<&[u8], SrtpError> {
    if sess_id.len() < MASTER_LEN {
        return Err(SrtpError::SessIdTooShort(sess_id.len()));
    }
    Ok(&sess_id[..MASTER_LEN])
}

/// `packetIv`: `(ssrc << 64 | index << 16) XOR salt << 16`, index = `roc << 16 | seq`.
pub fn packet_iv(session_salt: &[u8; 14], ssrc: u32, seq: u16, roc: u32) -> [u8; 16] {
    let idx = (u64::from(roc) << 16) | u64::from(seq);
    let shifted = idx << 16;
    let mut iv = [0u8; 16];
    iv[4..8].copy_from_slice(&ssrc.to_be_bytes());
    iv[8..16].copy_from_slice(&shifted.to_be_bytes());
    for (b, s) in iv.iter_mut().zip(session_salt) {
        *b ^= s;
    }
    iv
}

/// An RTP packet split at the end of its header (CSRCs and extension included).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtpView<'a> {
    pub seq: u16,
    pub ssrc: u32,
    pub header: &'a [u8],
    pub payload: &'a [u8],
}

/// `parseRtp`: `None` when shorter than 12 bytes or the CSRC list / extension
/// runs past the end. The version and padding bits are not checked.
pub fn parse_rtp(buf: &[u8]) -> Option<RtpView<'_>> {
    if buf.len() < 12 {
        return None;
    }
    let x = (buf[0] >> 4) & 1;
    let mut off = 12 + 4 * usize::from(buf[0] & 0x0f);
    if x != 0 {
        if buf.len() < off + 4 {
            return None;
        }
        let words = usize::from(be16(buf, off + 2));
        off += 4 + 4 * words;
    }
    if off > buf.len() {
        return None;
    }
    Some(RtpView {
        seq: be16(buf, 2),
        ssrc: be32(buf, 8),
        header: &buf[..off],
        payload: &buf[off..],
    })
}

/// A decrypted packet.
#[derive(Clone, PartialEq, Eq)]
pub struct Unprotected {
    pub seq: u16,
    pub ssrc: u32,
    /// The plaintext payload (Opus for audio).
    pub payload: Vec<u8>,
}

zalo_redact::redacted_debug!(struct Unprotected { seq, ssrc });

fn tag(keys: &SessionKeys, header: &[u8], body: &[u8], roc: u32) -> Hmac<Sha1> {
    let mut mac =
        <Hmac<Sha1> as KeyInit>::new_from_slice(&keys.auth).expect("HMAC takes any key length");
    mac.update(header);
    mac.update(body);
    mac.update(&roc.to_be_bytes());
    mac
}

fn xor_payload(keys: &SessionKeys, ssrc: u32, seq: u16, roc: u32, data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    aes_cm_xor(&keys.enc, &packet_iv(&keys.salt, ssrc, seq, roc), &mut out);
    out
}

/// A value derived from data nobody authenticated: a noSeq SRTP packet
/// decrypts, under the right key or not, to *something*, and an attacker can
/// choose what. Take the value out with [`Self::into_unverified`] or
/// [`Self::unverified`] only where unauthenticated media is acceptable.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "an unauthenticated packet still has to be accepted or dropped explicitly"]
pub struct Unauthenticated<T>(T);

impl<T> Unauthenticated<T> {
    /// The value, accepting that it is unauthenticated.
    pub fn into_unverified(self) -> T {
        self.0
    }

    /// A reference to the value, accepting that it is unauthenticated.
    pub fn unverified(&self) -> &T {
        &self.0
    }
}

/// `unprotectRtp` without noSeq: the last 10 bytes are the tag, checked in
/// constant time over header, ciphertext and ROC before decrypting. `None`
/// for a packet that does not parse, is too short for a tag, carries more
/// than [`MAX_PAYLOAD_LEN`], or fails authentication.
pub fn unprotect_rtp(rtp: &[u8], keys: &SessionKeys, roc: u32) -> Option<Unprotected> {
    let p = parse_rtp(rtp)?;
    if p.payload.len() < AUTH_TAG_LEN || p.payload.len() - AUTH_TAG_LEN > MAX_PAYLOAD_LEN {
        return None;
    }
    let (body, got) = p.payload.split_at(p.payload.len() - AUTH_TAG_LEN);
    tag(keys, p.header, body, roc)
        .verify_truncated_left(got)
        .ok()?;
    Some(Unprotected {
        seq: p.seq,
        ssrc: p.ssrc,
        payload: xor_payload(keys, p.ssrc, p.seq, roc, body),
    })
}

/// `unprotectRtp` with noSeq: AES-CM at packet index 0 over the whole
/// payload. **There is no tag on the wire**, so nothing is authenticated (see
/// the [module docs](self)); the result is wrapped in [`Unauthenticated`].
///
/// Beyond the JS (which decrypted anything `parseRtp` accepted), the packet
/// must be RTP version 2 (as the JS plain-media path checks) and carry
/// [`NO_SEQ_MIN_PAYLOAD`]..=[`MAX_PAYLOAD_LEN`] payload bytes; this weeds
/// out stray non-RTP datagrams but is no substitute for a tag.
pub fn unprotect_rtp_no_seq(
    rtp: &[u8],
    keys: &SessionKeys,
) -> Option<Unauthenticated<Unprotected>> {
    let p = parse_rtp(rtp)?;
    if rtp[0] >> 6 != 2 || !(NO_SEQ_MIN_PAYLOAD..=MAX_PAYLOAD_LEN).contains(&p.payload.len()) {
        return None;
    }
    Some(Unauthenticated(Unprotected {
        seq: p.seq,
        ssrc: p.ssrc,
        payload: xor_payload(keys, p.ssrc, 0, 0, p.payload),
    }))
}

/// `protectRtp`: `header || AES-CM(payload) || tag`, or with `no_seq`
/// `header || AES-CM@index0(payload)` (no tag, as the official client sends
/// it). The header is taken as is; `seq` and `ssrc` must be the values
/// written in it. Fails for a payload over [`MAX_PAYLOAD_LEN`].
pub fn protect_rtp(
    header: &[u8],
    payload: &[u8],
    keys: &SessionKeys,
    seq: u16,
    ssrc: u32,
    roc: u32,
    no_seq: bool,
) -> Result<Vec<u8>, SrtpError> {
    if payload.len() > MAX_PAYLOAD_LEN {
        return Err(SrtpError::PayloadTooLong(payload.len()));
    }
    let mut out = Vec::with_capacity(header.len() + payload.len() + AUTH_TAG_LEN);
    out.extend_from_slice(header);
    if no_seq {
        out.extend_from_slice(&xor_payload(keys, ssrc, 0, 0, payload));
        return Ok(out);
    }
    let body = xor_payload(keys, ssrc, seq, roc, payload);
    let mac = tag(keys, header, &body, roc).finalize().into_bytes();
    out.extend_from_slice(&body);
    out.extend_from_slice(&mac[..AUTH_TAG_LEN]);
    Ok(out)
}
