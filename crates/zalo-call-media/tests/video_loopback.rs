//! Video end to end without a camera or network: a synthetic camera (the test pattern) through
//! `VideoSender` (`OpenH264`), `RelaySession` SRTP video, a fake relay that loses packets, the other
//! side's `RelaySession`, and `VideoReceiver` (frame assembly, `OpenH264` decoding). Checks that the
//! frames arrive decoded and in order, that NACKs repair losses, and the key frame request flow:
//! a lost key frame is asked for again with a PLI and the sender answers with an IDR.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use zalo_call::call::MediaParams;
use zalo_call::relay::{KeyRequest, RelayConfig, RelayEvent, RelaySession};
use zalo_call::signal::{CallKind, RelayServer};
use zalo_call::video::{self, nal_units};
use zalo_call::zrtp::{self, ControlHeader, Packet, Role, command, msg_type};
use zalo_call_media::video::pipeline::SenderConfig;
use zalo_call_media::video::{
    EncoderSettings, H264Decoder, H264Encoder, I420Frame, TestPattern, VideoReceiver, VideoSender,
};

const W: u32 = 320;
const H: u32 = 180;

fn small_config() -> SenderConfig {
    SenderConfig {
        width: W,
        height: H,
        fps: 15,
        bitrate_bps: 400_000,
        key_interval: Duration::from_secs(10),
    }
}

#[test]
fn h264_round_trip_keeps_the_picture() {
    let pattern = TestPattern::new(W, H, 0);
    let mut enc = H264Encoder::new(EncoderSettings {
        width: W,
        height: H,
        fps: 15,
        bitrate_bps: 400_000,
    })
    .unwrap();
    let mut dec = H264Decoder::new().unwrap();
    let mut decoded = Vec::new();
    for n in 0..10 {
        let out = enc.encode(&pattern.frame(n), n == 6).unwrap().unwrap();
        assert_eq!(out.key, n == 0 || n == 6, "frame {n}");
        if out.key {
            // SPS (Constrained Baseline, the picture size) and PPS in front of the IDR.
            let units = nal_units(&out.data);
            let sps = units.iter().find(|u| u[0] & 0x1f == 7).expect("an SPS");
            assert_eq!(sps[1], 66, "profile_idc: Baseline");
            assert_eq!(video::sps_size(sps), Some((W, H)));
            assert!(units.iter().any(|u| u[0] & 0x1f == 8), "a PPS");
            assert!(video::is_key_frame(&out.data));
        }
        if let Some(p) = dec.decode(&out.data).unwrap() {
            assert_eq!((p.width(), p.height()), (W, H));
            decoded.push(TestPattern::read_counter(&p));
        }
    }
    assert_eq!(decoded, (0..10).map(Some).collect::<Vec<_>>());
    // The wrong size is refused.
    assert!(enc.encode(&I420Frame::new(64, 64), false).is_err());
}

// ---- through the relay ----------------------------------------------------------------------

const SESS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCD";
const CALL_ID: u32 = 1_234_567_890;

fn relay_addr() -> SocketAddr {
    "203.0.113.7:4200".parse().unwrap()
}

fn session(role: Role, local: u32, peer: u32) -> RelaySession {
    let p = MediaParams {
        role,
        call_id: CALL_ID,
        kind: CallKind::Video,
        local_uid: local,
        peer_uid: peer,
        sess_id: SESS.into(),
        alt_sess_ids: vec![],
        servers: vec![RelayServer {
            rtp_addr: relay_addr().to_string(),
            rtcp_addr: relay_addr().to_string(),
            ..RelayServer::default()
        }],
        zrtc_config: serde_json::Value::Null,
        peer_p2p: vec![],
        muted: false,
    };
    RelaySession::new(&p, RelayConfig::default(), 1000, 0).unwrap()
}

fn connect(s: &mut RelaySession, token: u32, now: Instant) {
    s.prepare(now);
    while let Some(t) = s.poll_transmit() {
        let Some(Packet::Control(cp)) = zrtp::unwrap_packet(&t.data) else {
            continue;
        };
        if cp.header.cmd != command::INIT_CALL_CALLER && cp.header.cmd != command::INIT_CALL_CALLEE
        {
            continue;
        }
        let mut b = ControlHeader {
            msg_type: msg_type::SERVER_REPLY,
            ..ControlHeader::new(cp.header.cmd)
        }
        .build()
        .to_vec();
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&CALL_ID.to_le_bytes());
        b.extend_from_slice(&token.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        s.handle_datagram(relay_addr(), &b, now);
    }
    assert!(matches!(
        s.poll_event(),
        Some(RelayEvent::Prepared(Some(_)))
    ));
    s.start(None, now);
    while s.poll_transmit().is_some() {}
}

/// The relay: video up (13) comes down as 14, RTCP (5 / 15) passes through. `lose` decides,
/// per video packet number, whether the relay drops it.
struct FakeRelay {
    video_seen: u64,
    lost: u64,
}

impl FakeRelay {
    fn carry(
        &mut self,
        from: &mut RelaySession,
        to: &mut RelaySession,
        now: Instant,
        lose: &mut impl FnMut(u64) -> bool,
    ) {
        // Run the pacer until the queue is empty.
        let mut t = now;
        loop {
            while let Some(tx) = from.poll_transmit() {
                match zrtp::unwrap_packet(&tx.data) {
                    Some(Packet::Media {
                        msg_type: msg_type::VIDEO_RTP,
                        payload,
                        ..
                    }) => {
                        self.video_seen += 1;
                        if lose(self.video_seen) {
                            self.lost += 1;
                            continue;
                        }
                        let mut down = vec![msg_type::VIDEO_DOWN];
                        down.extend_from_slice(payload);
                        to.handle_datagram(relay_addr(), &down, t);
                    }
                    Some(Packet::Media {
                        msg_type: msg_type::VIDEO_FEC | msg_type::AUDIO_FEC,
                        ..
                    }) => to.handle_datagram(relay_addr(), &tx.data, t),
                    _ => {}
                }
            }
            match from.poll_timeout() {
                Some(next) if next <= now + Duration::from_millis(20) => {
                    t = t.max(next);
                    from.handle_timeout(t);
                }
                _ => break,
            }
        }
    }
}

struct Side {
    relay: RelaySession,
    sender: VideoSender,
    receiver: VideoReceiver,
    pattern: TestPattern,
    /// Frame numbers read from the decoded pictures of the other side.
    got: Vec<Option<u32>>,
    key_requests: Vec<KeyRequest>,
    plis: u64,
}

impl Side {
    fn new(relay: RelaySession, tint: u8) -> Self {
        Self {
            relay,
            sender: VideoSender::new(small_config()),
            receiver: VideoReceiver::new().unwrap(),
            pattern: TestPattern::new(640, 360, tint),
            got: Vec::new(),
            key_requests: Vec::new(),
            plis: 0,
        }
    }

    /// The camera takes frame `n`.
    fn capture(&mut self, n: u32, now: Instant) {
        // The camera gives 640x360; the sender scales to the rung (320x180).
        if let Some(f) = self.sender.push(&self.pattern.frame(n), now).unwrap() {
            self.relay.send_video_frame(&f.data, f.key, now).unwrap();
        }
    }

    /// Relay events: key frame requests to the sender, video to the receiver; decoded pictures
    /// out; PLI when the receiver wants a key frame.
    fn events(&mut self, now: Instant) {
        while let Some(e) = self.relay.poll_event() {
            match e {
                RelayEvent::KeyFrameRequest(k) => {
                    self.key_requests.push(k);
                    self.sender.request_key();
                }
                RelayEvent::Video(p) => self.receiver.push(p, now),
                _ => {}
            }
        }
        self.receiver.handle_timeout(now);
        while let Some(p) = self.receiver.poll_picture() {
            assert_eq!((p.width(), p.height()), (W, H));
            self.got.push(TestPattern::read_counter(&p));
        }
        if self.receiver.take_key_request() && self.relay.request_key_frame(now) {
            self.plis += 1;
        }
    }
}

#[test]
fn video_loopback_through_a_lossy_relay() {
    let t0 = Instant::now();
    let mut a = session(Role::Caller, 111_222_333, 444_555_666);
    let mut b = session(Role::Callee, 444_555_666, 111_222_333);
    connect(&mut a, 0x1111, t0);
    connect(&mut b, 0x2222, t0);
    let mut alice = Side::new(a, 0);
    let mut bob = Side::new(b, 90);
    let mut relay = FakeRelay {
        video_seen: 0,
        lost: 0,
    };
    // Alice's first key frame (her first packets) never arrives; later one packet in 11 is lost.
    let mut first_frame_packets = None;
    let frames = 45u32; // 3 s at 15 fps
    for n in 0..frames {
        let now = t0 + Duration::from_millis(u64::from(n) * 1000 / 15);
        alice.capture(n, now);
        bob.capture(n, now);
        if first_frame_packets.is_none() {
            first_frame_packets = Some(alice.relay.stats().video_tx);
        }
        let first = first_frame_packets.unwrap();
        let mut lose_a = |i: u64| i <= first || (i > 40 && i.is_multiple_of(11));
        let mut lose_none = |_: u64| false;
        relay.carry(&mut alice.relay, &mut bob.relay, now, &mut lose_a);
        relay.carry(&mut bob.relay, &mut alice.relay, now, &mut lose_none);
        bob.events(now);
        alice.events(now);
        // Feedback (NACK, PLI) back, and what it triggers (retransmissions).
        relay.carry(&mut bob.relay, &mut alice.relay, now, &mut lose_none);
        alice.events(now);
        relay.carry(&mut alice.relay, &mut bob.relay, now, &mut lose_none);
        bob.events(now);
    }
    assert!(relay.lost > 3, "{}", relay.lost);

    // Bob's side: his first frames were useless (no key frame), so he asked with a PLI and Alice
    // answered with an IDR; from then on every frame arrives, in order, readable.
    assert!(bob.plis >= 1);
    assert!(
        alice.key_requests.contains(&KeyRequest::Pli),
        "{:?}",
        alice.key_requests
    );
    assert!(alice.sender.stats().keys >= 2, "{:?}", alice.sender.stats());
    let got: Vec<u32> = bob
        .got
        .iter()
        .map(|g| g.expect("a readable frame"))
        .collect();
    assert!(
        got.len() >= 35,
        "only {} of {frames} frames: {got:?}",
        got.len()
    );
    assert!(got.windows(2).all(|w| w[0] < w[1]), "{got:?}");
    assert_eq!(*got.last().unwrap(), frames - 1);
    // Losses were repaired by retransmission, not by waiting for key frames.
    assert!(alice.relay.stats().retransmits > 0);
    assert!(bob.relay.rtcp_counters().nack > 0);

    // Alice's side: lossless, every frame.
    let got_a: Vec<Option<u32>> = alice.got.clone();
    assert_eq!(got_a, (0..frames).map(Some).collect::<Vec<_>>());
    assert_eq!(alice.receiver.stats().decode_errors, 0);
}
