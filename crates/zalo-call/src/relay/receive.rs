//! Handling datagrams: control feedback, unprotecting, video and audio.

use super::{
    AudioPacket, DIAG_MAX, KeyRequest, KeySource, RelayEvent, RelaySession, RxFail, State,
    Transmit, hex_prefix, roc_candidates,
};
use crate::call::MediaEvent;
use crate::rtcp::{self, Feedback, MediaKind};
use crate::srtp::{self};
use crate::video::{FEC_PT, VideoPacket};
use crate::zrtp::{self, ControlBody, Packet, command, msg_type};
use std::net::SocketAddr;
use std::time::Instant;

#[allow(clippy::too_many_lines)] // one field per line
impl RelaySession {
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

    /// RTCP from the peer (through the relay, 5-byte header removed).
    pub(super) fn on_rtcp(&mut self, video: bool, buf: &[u8], now: Instant) {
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
    pub(super) fn bwe_rtcp(&mut self, buf: &[u8], now: Instant) {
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
    pub(super) fn unprotect_rx(
        &mut self,
        rtp: &[u8],
        guess: u32,
    ) -> Result<(srtp::Unprotected, u32), RxFail> {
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

    pub(super) fn ssrc_note(&self, rtp: &[u8]) -> &'static str {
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
    pub(super) fn note_bad(&mut self, kind: u8, rtp: &[u8], why: RxFail) {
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

    pub(super) fn note_dup(&mut self, kind: u8, rtp: &[u8]) {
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

    pub(super) fn note_other(&mut self, what: &str, len: usize) {
        self.stats.rx_other += 1;
        if self.diag_other < DIAG_MAX {
            self.diag_other += 1;
            log::debug!(
                "call {} rx: {what} ({len} bytes) from the relay, not used",
                self.call_id
            );
        }
    }

    pub(super) fn on_video(&mut self, rtp: &[u8], now: Instant) {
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

    pub(super) fn on_audio(&mut self, rtp: &[u8], now: Instant) {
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
