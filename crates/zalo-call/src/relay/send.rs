//! Sending media and the session's control packets.

use super::{KeyRequest, RelayError, RelayEvent, RelaySession, State, Transmit};
use crate::call::PreparedRelay;
use crate::rtcp::{self};
use crate::rtp::{AUDIO_PT, AudioRtpHeader, FRAME_SAMPLES};
use crate::srtp::{self};
use crate::video::{self, DELTA_PT, KEY_PT};
use crate::zrtp::{self, msg_type};
use std::time::{Duration, Instant};

#[allow(clippy::too_many_lines)] // one field per line
impl RelaySession {
    pub fn send_audio(&mut self, opus: &[u8]) -> Result<(), RelayError> {
        self.send_audio_inner(opus, None)
    }

    /// [`Self::send_audio`] at `now`: the rate controller also measures the
    /// queueing delay on it.
    pub fn send_audio_at(&mut self, opus: &[u8], now: Instant) -> Result<(), RelayError> {
        self.send_audio_inner(opus, Some(now))
    }

    pub(super) fn send_audio_inner(
        &mut self,
        opus: &[u8],
        now: Option<Instant>,
    ) -> Result<(), RelayError> {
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
    /// channel), at most once per [`RelayConfig::pli_min_gap`](crate::relay::RelayConfig::pli_min_gap). Returns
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

    // ---- internals ----

    pub(super) fn send_init(&mut self, now: Instant) {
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

    pub(super) fn on_init_reply(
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

    pub(super) fn finish_init(&mut self, now: Instant) {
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

    pub(super) fn send_ping(&mut self, i: usize) {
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

    pub(super) fn send_forward(&mut self, i: usize, sub_cmd: u8, payload: &[u8], seq: u32) {
        let token = self.servers[i].token.unwrap_or(0);
        let data = zrtp::build_req_forward_packet(self.local_uid, token, seq, sub_cmd, payload);
        self.out.push_back(Transmit {
            to: self.servers[i].addr,
            data,
        });
    }

    pub(super) fn end_server(&mut self, i: usize) {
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
    pub(super) fn release_video(&mut self, now: Instant) {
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
    pub(super) fn send_rtcp(&mut self, video: bool, payload: &[u8]) {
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
}
