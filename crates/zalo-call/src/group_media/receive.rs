//! Handling datagrams from the relay.

use super::{GroupMediaEvent, GroupSession, MAX_MEMBERS, rtp_audio_level};
use crate::rtcp::read_tw_seq;
use crate::srtp::{self};
use crate::video::{DELTA_PT, FEC_PT, KEY_PT, VideoPacket};
use crate::zrtp::{self, ControlBody, Packet, command, msg_type};
use std::net::SocketAddr;
use std::time::Instant;

impl GroupSession {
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
                            self.forget(c.header.uid);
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

    pub(super) fn on_rtcp(&mut self, buf: &[u8]) {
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
    pub(super) fn open(&mut self, rtp: &[u8], video: bool) -> Option<(u32, u16, u32, Vec<u8>)> {
        let view = srtp::parse_rtp(rtp)?;
        let (ssrc, seq) = (view.ssrc, view.seq);
        let full = self.members.len() >= MAX_MEMBERS && !self.members.contains_key(&ssrc);
        if ssrc == self.params.local_uid || ssrc == 0 || full {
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

    pub(super) fn on_audio(&mut self, rtp: &[u8], now: Instant) {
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

    pub(super) fn on_video(&mut self, rtp: &[u8], now: Instant) {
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
}
