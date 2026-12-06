//! 1-1 video: packetizer and frame assembler round trips (fragmentation, reordering, loss), the
//! video ladder of `zrtc_config`, and the relay session's video path between two sessions
//! through a fake relay: SRTP video both ways, key frame requests (start, PLI, FIR), NACK and
//! retransmission, pacing, and the RTCP feedback timers.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde_json::json;
use zalo_call::call::MediaParams;
use zalo_call::relay::{KeyRequest, RelayConfig, RelayEvent, RelaySession};
use zalo_call::rtcp::{self, Feedback};
use zalo_call::signal::{CallKind, RelayServer};
use zalo_call::video::{
    self, AssembledFrame, DELTA_PT, FEC_PT, FrameAssembler, KEY_PT, MAX_CHUNK, Piece, VideoPacket,
    packetize, plan_from_zrtc_config,
};
use zalo_call::zrtp::{self, ControlHeader, Packet, Role, command, msg_type};

// ---- packetizer / assembler ------------------------------------------------------------------

/// A fake access unit: SPS, PPS and an IDR slice of `len` bytes (key), or one P slice.
fn access_unit(len: usize, key: bool, seed: u8) -> Vec<u8> {
    let mut au = Vec::new();
    if key {
        au.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1e, 0x8c]);
        au.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
    }
    au.extend_from_slice(&[0, 0, 0, 1, if key { 0x65 } else { 0x41 }]);
    au.extend((0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) | 1));
    au
}

/// RTP packets of one frame starting at `index`.
fn packets(au: &[u8], key: bool, ts: u32, index: u64) -> Vec<VideoPacket> {
    let chunks = packetize(au, MAX_CHUNK);
    let n = chunks.len();
    chunks
        .into_iter()
        .enumerate()
        .map(|(i, payload)| VideoPacket {
            index: index + i as u64,
            ts,
            pt: if key { KEY_PT } else { DELTA_PT },
            marker: i + 1 == n,
            ssrc: 7,
            payload,
        })
        .collect()
}

fn drain(asm: &mut FrameAssembler) -> Vec<AssembledFrame> {
    std::iter::from_fn(|| asm.poll_frame()).collect()
}

#[test]
fn packetize_round_trip_whole_and_fragmented() {
    for len in [
        1,
        100,
        MAX_CHUNK - 30,
        MAX_CHUNK,
        MAX_CHUNK + 1,
        5 * MAX_CHUNK + 7,
        70_000,
    ] {
        let au = access_unit(len, true, 3);
        let chunks = packetize(&au, MAX_CHUNK);
        assert_eq!(chunks.len(), au.len().div_ceil(MAX_CHUNK), "len {len}");
        for c in &chunks {
            assert!(c.len() <= MAX_CHUNK + 2);
        }
        if chunks.len() == 1 {
            assert_eq!(Piece::parse(&chunks[0]), Piece::Whole(&au));
        } else {
            assert!(matches!(
                Piece::parse(&chunks[0]),
                Piece::Fragment {
                    first: true,
                    last: false,
                    ..
                }
            ));
            assert!(matches!(
                Piece::parse(chunks.last().unwrap()),
                Piece::Fragment {
                    first: false,
                    last: true,
                    ..
                }
            ));
        }
        let joined: Vec<u8> = chunks
            .iter()
            .flat_map(|c| Piece::parse(c).data().to_vec())
            .collect();
        assert_eq!(joined, au);
    }
    assert!(packetize(&[], MAX_CHUNK).is_empty());
}

#[test]
fn assembler_rebuilds_frames_in_order_through_reordering() {
    let t0 = Instant::now();
    let mut asm = FrameAssembler::default();
    let key = access_unit(4000, true, 1);
    let d1 = access_unit(1500, false, 2);
    let d2 = access_unit(300, false, 3);
    let mut all = packets(&key, true, 1000, 100);
    let next = 100 + all.len() as u64;
    all.extend(packets(&d1, false, 4000, next));
    let next = 100 + all.len() as u64;
    all.extend(packets(&d2, false, 7000, next));
    // Swap neighbours: every packet arrives, out of order.
    for pair in all.chunks_mut(2) {
        pair.reverse();
    }
    for p in all {
        asm.push(p, t0);
    }
    let frames = drain(&mut asm);
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].data, key);
    assert!(frames[0].key && !frames[0].after_gap);
    assert_eq!(frames[1].data, d1);
    assert_eq!(frames[2].data, d2);
    assert!(frames.iter().all(|f| !f.after_gap));
    assert_eq!(asm.stats().gaps, 0);
}

#[test]
fn assembler_skips_a_lost_frame_after_waiting_and_reports_the_gap() {
    let t0 = Instant::now();
    let mut asm = FrameAssembler::default();
    let key = access_unit(2500, true, 1);
    let lost = access_unit(2500, false, 2);
    let after = access_unit(200, false, 3);
    let k = packets(&key, true, 0, 0);
    let l = packets(&lost, false, 3000, k.len() as u64);
    let a = packets(&after, false, 6000, (k.len() + l.len()) as u64);
    for p in k {
        asm.push(p, t0);
    }
    assert_eq!(drain(&mut asm).len(), 1);
    // The middle packet of the second frame is lost.
    for (i, p) in l.into_iter().enumerate() {
        if i != 1 {
            asm.push(p, t0);
        }
    }
    for p in a {
        asm.push(p, t0 + Duration::from_millis(10));
    }
    // Held while the hole may still fill.
    assert!(drain(&mut asm).is_empty());
    let wake = asm.poll_timeout().expect("a frame is held");
    asm.handle_timeout(wake);
    let frames = drain(&mut asm);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].data, after);
    assert!(frames[0].after_gap);
    assert_eq!(asm.stats().gaps, 1);
    assert_eq!(asm.stats().dropped, 1);
}

#[test]
fn assembler_waits_for_the_first_key_frame_and_ignores_other_types() {
    let t0 = Instant::now();
    let mut asm = FrameAssembler::default();
    let delta = access_unit(100, false, 1);
    for mut p in packets(&delta, false, 0, 0) {
        asm.push(p.clone(), t0);
        p.pt = FEC_PT;
        asm.push(p, t0);
    }
    assert!(
        drain(&mut asm).is_empty(),
        "a delta before any key is useless"
    );
    assert!(!asm.started());
    // The key frame is recognised by its NAL units even without PT 98.
    let key = access_unit(100, true, 2);
    for p in packets(&key, false, 3000, 5) {
        asm.push(p, t0);
    }
    let frames = drain(&mut asm);
    assert_eq!(frames.len(), 1);
    assert!(frames[0].key);
    // A late duplicate of an emitted packet changes nothing.
    for p in packets(&key, false, 3000, 5) {
        asm.push(p, t0);
    }
    assert!(drain(&mut asm).is_empty());
    assert!(asm.stats().late >= 1);
}

#[test]
fn sps_size_reads_the_picture_size() {
    // Baseline 640x360: 40x23 macroblocks (368 rows) with 8 rows cropped at the bottom.
    let sps = [
        0x67, 0x42, 0xc0, 0x1e, 0xda, 0x02, 0x80, 0xbf, 0xe5, 0x9b, 0x04,
    ];
    assert_eq!(video::sps_size(&sps), Some((640, 360)));
}

#[test]
fn ladder_from_zrtc_config() {
    // No config: the default ladder, starting at 300 kbps (360p, 15 fps), safety key 10 s.
    let plan = plan_from_zrtc_config(&serde_json::Value::Null);
    let start = plan.start_rung();
    assert_eq!(
        (start.width, start.height, start.fps, start.kbps),
        (640, 360, 15, 300)
    );
    assert_eq!(plan.key_interval, Duration::from_secs(10));
    assert!(plan.ladder.iter().all(|r| r.kbps >= 100));
    // The server's ladder, bounded by maxBitrate / maxHeight / codecMaxFps.
    let cfg = json!({
        "bwProfiles": [
            {"id": 7, "res": 720, "fps": 30, "bitrate": 1100},
            {"id": 4, "res": 360, "fps": 30, "bitrate": 500},
            {"id": 6, "res": 480, "fps": 24, "bitrate": 900},
        ],
        "maxHeight": 480, "codecMaxFps": "20", "maxBitrate": 1000,
        "startupBitrate": 600, "keyFrameIntervalMs": 3000,
    });
    let plan = plan_from_zrtc_config(&cfg);
    assert_eq!(plan.ladder.iter().map(|r| r.id).collect::<Vec<_>>(), [4, 6]);
    assert_eq!(plan.start_rung().id, 4);
    assert!(plan.ladder.iter().all(|r| r.fps <= 20));
    assert_eq!(plan.key_interval, Duration::from_secs(3));
}

#[test]
fn rtcp_feedback_parses_pli_fir_and_nack() {
    let mut buf = rtcp::build_pli(1, 2).to_vec();
    buf.extend_from_slice(&rtcp::build_fir(1, 3, 9));
    buf.extend_from_slice(&rtcp::build_nack(1, 2, &[65_535, 0, 5, 40]));
    let fb = rtcp::parse_feedback(&buf);
    assert_eq!(
        fb,
        [
            Feedback::Pli {
                sender: 1,
                media: 2
            },
            Feedback::Fir {
                sender: 1,
                media: 3
            },
            Feedback::Nack {
                sender: 1,
                media: 2,
                seqs: vec![65_535, 0, 5, 40]
            },
        ]
    );
    assert!(rtcp::parse_feedback(&[0x81, 206, 0, 9, 0, 0]).is_empty());
}

// ---- relay session -----------------------------------------------------------------------------

const SESS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCD";
const CALL_ID: u32 = 1_234_567_890;
const A_UID: u32 = 111_222_333;
const B_UID: u32 = 444_555_666;

fn relay_addr() -> SocketAddr {
    "203.0.113.7:4200".parse().unwrap()
}

fn session(role: Role, local: u32, peer: u32, cfg: RelayConfig) -> RelaySession {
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
    RelaySession::new(&p, cfg, 65_500, 0).unwrap()
}

fn init_answer(data: &[u8], token: u32) -> Option<Vec<u8>> {
    let Some(Packet::Control(cp)) = zrtp::unwrap_packet(data) else {
        return None;
    };
    if cp.header.cmd != command::INIT_CALL_CALLER && cp.header.cmd != command::INIT_CALL_CALLEE {
        return None;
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
    Some(b)
}

fn connect(s: &mut RelaySession, token: u32, now: Instant) {
    s.prepare(now);
    while let Some(t) = s.poll_transmit() {
        if let Some(reply) = init_answer(&t.data, token) {
            s.handle_datagram(relay_addr(), &reply, now);
        }
    }
    assert!(matches!(
        s.poll_event(),
        Some(RelayEvent::Prepared(Some(_)))
    ));
    s.start(None, now);
    while s.poll_transmit().is_some() {}
}

/// What the relay forwards to the other side for one datagram: media up (3 / 13) comes down as
/// 4 / 14 without the token; RTCP (5 / 15) keeps its 5-byte header. `None` for the rest.
fn forward(data: &[u8]) -> Option<Vec<u8>> {
    match zrtp::unwrap_packet(data)? {
        Packet::Media {
            msg_type: t @ (msg_type::AUDIO_RTP | msg_type::VIDEO_RTP),
            payload,
            ..
        } => {
            let down = if t == msg_type::AUDIO_RTP {
                msg_type::AUDIO_RTP_DOWN
            } else {
                msg_type::VIDEO_DOWN
            };
            let mut d = vec![down];
            d.extend_from_slice(payload);
            Some(d)
        }
        Packet::Media {
            msg_type: msg_type::AUDIO_FEC | msg_type::VIDEO_FEC,
            ..
        } => Some(data.to_vec()),
        _ => None,
    }
}

fn pair(cfg: RelayConfig, t0: Instant) -> (RelaySession, RelaySession) {
    let mut a = session(Role::Caller, A_UID, B_UID, cfg);
    let mut b = session(Role::Callee, B_UID, A_UID, cfg);
    connect(&mut a, 0x1111, t0);
    connect(&mut b, 0x2222, t0);
    (a, b)
}

/// Moves everything `from` sends to `to`; returns the forwarded datagrams.
fn pump(from: &mut RelaySession, to: &mut RelaySession, now: Instant) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(t) = from.poll_transmit() {
        if let Some(d) = forward(&t.data) {
            to.handle_datagram(relay_addr(), &d, now);
            out.push(t.data);
        }
    }
    out
}

fn video_packets(s: &mut RelaySession) -> (Vec<VideoPacket>, Vec<KeyRequest>) {
    let mut pkts = Vec::new();
    let mut keys = Vec::new();
    while let Some(e) = s.poll_event() {
        match e {
            RelayEvent::Video(p) => pkts.push(p),
            RelayEvent::KeyFrameRequest(k) => keys.push(k),
            _ => {}
        }
    }
    (pkts, keys)
}

#[test]
fn relay_carries_video_both_ways_with_srtp() {
    let t0 = Instant::now();
    let (mut a, mut b) = pair(RelayConfig::default(), t0);
    // A delta before any key frame is dropped and asks for a key frame.
    assert_eq!(
        a.send_video_frame(&access_unit(50, false, 0), false, t0),
        Ok(0)
    );
    assert_eq!(video_packets(&mut a).1, [KeyRequest::Start]);

    let key = access_unit(3000, true, 1);
    let delta = access_unit(500, false, 2);
    let n = a.send_video_frame(&key, true, t0).unwrap();
    assert_eq!(n, 3);
    a.send_video_frame(&delta, false, t0 + Duration::from_millis(66))
        .unwrap();
    let up = pump(&mut a, &mut b, t0);
    assert!(up.iter().all(|d| d[0] == msg_type::VIDEO_RTP));
    assert_eq!(&up[0][1..5], &0x1111u32.to_le_bytes(), "the token");

    let (pkts, _) = video_packets(&mut b);
    assert_eq!(pkts.len(), 4);
    assert!(pkts.iter().all(|p| p.ssrc == A_UID));
    assert_eq!(
        pkts[..3].iter().map(|p| p.pt).collect::<Vec<_>>(),
        [KEY_PT; 3]
    );
    assert_eq!(pkts[3].pt, DELTA_PT);
    assert_eq!(pkts.iter().filter(|p| p.marker).count(), 2);
    // 66 ms at 90 kHz.
    assert_eq!(pkts[3].ts.wrapping_sub(pkts[0].ts), 66 * 90);
    // The video sequence is its own (the audio one started at 65 500).
    let mut asm = FrameAssembler::default();
    for p in pkts {
        asm.push(p, t0);
    }
    let frames = drain(&mut asm);
    assert_eq!(
        frames.iter().map(|f| f.data.clone()).collect::<Vec<_>>(),
        [key, delta]
    );
    assert_eq!(b.stats().video_rx, 4);
    assert_eq!(a.stats().video_tx, 4);

    // Audio still flows on its own sequence, and the other way works too.
    b.send_audio(&[9; 40]).unwrap();
    b.send_video_frame(&access_unit(10, true, 5), true, t0)
        .unwrap();
    pump(&mut b, &mut a, t0);
    let mut audio = 0;
    let mut video = 0;
    while let Some(e) = a.poll_event() {
        match e {
            RelayEvent::Audio(p) => {
                assert_eq!(p.ssrc, B_UID);
                audio += 1;
            }
            RelayEvent::Video(p) => {
                assert_eq!(p.ssrc, B_UID);
                video += 1;
            }
            _ => {}
        }
    }
    assert_eq!((audio, video), (1, 1));

    // A tampered video packet fails authentication; PT 100 is set aside unread.
    a.send_video_frame(&access_unit(10, false, 6), false, t0)
        .unwrap();
    let mut t = a.poll_transmit().unwrap();
    let mut down = forward(&t.data).unwrap();
    let last = down.len() - 1;
    down[last] ^= 1;
    b.handle_datagram(relay_addr(), &down, t0);
    assert_eq!(b.stats().video_rx_bad, 1);
    t.data[6] = (t.data[6] & 0x80) | FEC_PT;
    b.handle_datagram(relay_addr(), &forward(&t.data).unwrap(), t0);
    assert_eq!(b.stats().video_rx_fec, 1);
}

#[test]
fn big_frames_are_paced() {
    let t0 = Instant::now();
    let (mut a, _) = pair(RelayConfig::default(), t0);
    let n = a
        .send_video_frame(&access_unit(30 * MAX_CHUNK, true, 1), true, t0)
        .unwrap();
    assert!(n > 25);
    let mut sent = std::iter::from_fn(|| a.poll_transmit()).count();
    assert_eq!(sent, 8, "the first burst");
    let mut now = t0;
    while sent < n {
        let wake = a.poll_timeout().unwrap();
        assert!(wake <= now + Duration::from_millis(1));
        now = wake;
        a.handle_timeout(now);
        sent += std::iter::from_fn(|| a.poll_transmit())
            .filter(|t| t.data[0] == msg_type::VIDEO_RTP)
            .count();
    }
    assert_eq!(sent, n);
    assert!(now - t0 < Duration::from_millis(5));
}

#[test]
fn key_frame_requests_go_both_ways() {
    let t0 = Instant::now();
    let (mut a, mut b) = pair(RelayConfig::default(), t0);
    a.send_video_frame(&access_unit(100, true, 1), true, t0)
        .unwrap();
    pump(&mut a, &mut b, t0);
    video_packets(&mut b);

    // B's picture broke: one PLI, then not again within a second.
    assert!(b.request_key_frame(t0));
    assert!(!b.request_key_frame(t0 + Duration::from_millis(500)));
    let rtcp_up = pump(&mut b, &mut a, t0);
    assert_eq!(rtcp_up.len(), 1);
    assert_eq!(rtcp_up[0][0], msg_type::VIDEO_FEC);
    let fb = rtcp::parse_feedback(&rtcp_up[0][5..]);
    assert_eq!(
        fb,
        [Feedback::Pli {
            sender: B_UID,
            media: A_UID
        }]
    );
    assert_eq!(video_packets(&mut a).1, [KeyRequest::Pli]);
    assert_eq!(a.stats().key_requests, 1);
    assert_eq!(b.rtcp_counters().pli, 1);
    assert!(b.request_key_frame(t0 + Duration::from_millis(1001)));

    // A FIR naming A works the same; one naming someone else is ignored.
    let mut fir = vec![msg_type::VIDEO_FEC, 0, 0, 0, 0];
    fir.extend_from_slice(&rtcp::build_fir(B_UID, A_UID, 1));
    fir.extend_from_slice(&rtcp::build_pli(B_UID, 42));
    a.handle_datagram(relay_addr(), &fir, t0);
    assert_eq!(video_packets(&mut a).1, [KeyRequest::Fir]);
}

#[test]
fn lost_video_is_nacked_and_resent() {
    let t0 = Instant::now();
    let (mut a, mut b) = pair(RelayConfig::default(), t0);
    let key = access_unit(5 * MAX_CHUNK, true, 1);
    a.send_video_frame(&key, true, t0).unwrap();
    // The relay loses the third packet.
    let mut lost = None;
    for (i, t) in std::iter::from_fn(|| a.poll_transmit()).enumerate() {
        if i == 2 {
            lost = Some(t);
            continue;
        }
        b.handle_datagram(relay_addr(), &forward(&t.data).unwrap(), t0);
    }
    let lost = lost.unwrap();
    let mut asm = FrameAssembler::default();
    for p in video_packets(&mut b).0 {
        asm.push(p, t0);
    }
    assert!(drain(&mut asm).is_empty());
    // B NACKed the hole as soon as the next packet showed it.
    assert_eq!(b.rtcp_counters().nack, 1);
    let nack = pump(&mut b, &mut a, t0);
    assert_eq!(nack.len(), 1);
    assert!(matches!(
        rtcp::parse_feedback(&nack[0][5..])[..],
        [Feedback::Nack { media: A_UID, .. }]
    ));
    // A resends the very packet it lost.
    let resent = a.poll_transmit().unwrap();
    assert_eq!(resent.data, lost.data);
    assert_eq!(a.stats().retransmits, 1);
    b.handle_datagram(relay_addr(), &forward(&resent.data).unwrap(), t0);
    for p in video_packets(&mut b).0 {
        asm.push(p, t0);
    }
    let frames = drain(&mut asm);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].data, key);
}

#[test]
fn rtcp_feedback_timers() {
    let t0 = Instant::now();
    let (mut a, mut b) = pair(RelayConfig::default(), t0);
    a.set_wall_clock(t0, 1_700_000_000_000.0);
    // Some audio and video from B, so A has something to report on.
    for i in 0..10u64 {
        b.send_audio(&[1; 30]).unwrap();
        b.send_video_frame(&access_unit(100, i == 0, 1), i == 0, t0)
            .unwrap();
    }
    pump(&mut b, &mut a, t0);
    while a.poll_event().is_some() {}
    // Transport-cc at 50 ms on the audio RTCP channel.
    a.handle_timeout(t0 + Duration::from_millis(50));
    let tx: Vec<_> = std::iter::from_fn(|| a.poll_transmit()).collect();
    assert!(!tx.is_empty());
    assert!(tx.iter().all(|t| t.data[0] == msg_type::AUDIO_FEC));
    assert!(
        tx.iter()
            .all(|t| t.data[6] == rtcp::PT_RTPFB && t.data[5] & 0x1f == 15)
    );
    // At one second: SR on the audio channel, RR on the video channel.
    a.handle_timeout(t0 + Duration::from_secs(1));
    let tx: Vec<_> = std::iter::from_fn(|| a.poll_transmit()).collect();
    let sr = tx
        .iter()
        .find(|t| t.data[0] == msg_type::AUDIO_FEC && t.data[6] == rtcp::PT_SR);
    let rr = tx
        .iter()
        .find(|t| t.data[0] == msg_type::VIDEO_FEC && t.data[6] == rtcp::PT_RR);
    assert!(sr.is_some() && rr.is_some(), "{tx:?}");
    assert_eq!(a.rtcp_counters().reports, 2);

    // Off: no feedback at all.
    let cfg = RelayConfig {
        rtcp: false,
        ..RelayConfig::default()
    };
    let (mut c, _) = pair(cfg, t0);
    c.handle_timeout(t0 + Duration::from_millis(50));
    assert!(c.poll_transmit().is_none());
}

#[test]
fn video_needs_a_started_session() {
    let t0 = Instant::now();
    let mut a = session(Role::Caller, A_UID, B_UID, RelayConfig::default());
    assert!(a.send_video_frame(&[0, 0, 1, 0x65], true, t0).is_err());
    assert!(!a.request_key_frame(t0));
    connect(&mut a, 1, t0);
    a.stop();
    assert!(a.send_video_frame(&[0, 0, 1, 0x65], true, t0).is_err());
}
