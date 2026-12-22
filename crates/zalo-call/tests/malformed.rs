//! Malformed and truncated input: parsers return None / errors, never panic.

use zalo_call::callv2::{self, CallV2Error, Frame, FrameParser};
use zalo_call::rtcp::{self, MediaKind, RtcpError, RtcpFeedback, RxStats, TwccRecorder};
use zalo_call::rtp::AudioRtpHeader;
use zalo_call::srtp;
use zalo_call::zrtp::{self, ControlBody, Packet, ZrtpError};

/// Deterministic pseudo-random bytes (xorshift).
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn every_prefix(full: &[u8], mut f: impl FnMut(&[u8])) {
    for n in 0..=full.len() {
        f(&full[..n]);
    }
}

#[test]
fn rtp_short_and_garbage() {
    let full = AudioRtpHeader {
        marker: true,
        pt: 112,
        seq: 1,
        ts: 2,
        ssrc: 3,
        tw_seq: Some(4),
    }
    .build();
    every_prefix(&full, |b| {
        assert_eq!(AudioRtpHeader::read(b).is_some(), b.len() == 20);
        let _ = rtcp::read_tw_seq(b);
        let _ = srtp::parse_rtp(b);
    });
    for seed in 0..2000 {
        let b = noise(seed, (seed % 64) as usize);
        let _ = AudioRtpHeader::read(&b);
        let _ = rtcp::read_tw_seq(&b);
        let _ = srtp::parse_rtp(&b);
    }
}

#[test]
fn read_tw_seq_edge_cases() {
    // X bit set but extension length runs past the end; id 15 stops the walk.
    let mut b = vec![
        0x90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xbe, 0xde, 0xff, 0xff, 0x51, 0x12,
    ];
    assert_eq!(rtcp::read_tw_seq(&b), None, "element cut short");
    b.push(0x34);
    assert_eq!(rtcp::read_tw_seq(&b), Some(0x1234));
    let c = [
        0x90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xbe, 0xde, 0, 1, 0xf0, 0x51, 0, 0,
    ];
    assert_eq!(rtcp::read_tw_seq(&c), None);
    // CSRC count pointing past the end
    let d = [0x9f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(rtcp::read_tw_seq(&d), None);
}

#[test]
fn srtp_parse_and_unprotect_garbage() {
    let keys = srtp::session_keys(&[3; 30]).unwrap();
    // CSRC count past end, extension past end
    assert!(srtp::parse_rtp(&[0x8f; 20]).is_none());
    assert!(
        srtp::parse_rtp(&[
            0x90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xbe, 0xde, 0xff, 0xff
        ])
        .is_none()
    );
    assert!(srtp::parse_rtp(&[0x90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xbe]).is_none());
    // too short for a tag
    assert!(
        srtp::unprotect_rtp(&[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3], &keys, 0).is_none()
    );
    let good = srtp::protect_rtp(
        &[0x80, 112, 0, 9, 0, 0, 0, 1, 0, 0, 0, 2],
        b"hello",
        &keys,
        9,
        2,
        0,
        false,
    )
    .unwrap();
    every_prefix(&good, |b| {
        let ok = srtp::unprotect_rtp(b, &keys, 0).is_some();
        assert_eq!(ok, b.len() == good.len());
        let _ = srtp::unprotect_rtp_no_seq(b, &keys).map(srtp::Unauthenticated::into_unverified);
    });
    for seed in 0..1000 {
        let b = noise(seed, (seed % 80) as usize);
        assert!(srtp::unprotect_rtp(&b, &keys, 0).is_none());
        let _ = srtp::unprotect_rtp_no_seq(&b, &keys).map(srtp::Unauthenticated::into_unverified);
    }
}

#[test]
fn twcc_parse_garbage_and_truncation() {
    assert_eq!(rtcp::parse_twcc(&[]), Err(RtcpError::NotTwcc));
    assert_eq!(
        rtcp::parse_twcc(&[0x8f, 205, 0, 0]),
        Err(RtcpError::NotTwcc)
    );
    assert_eq!(rtcp::parse_twcc(&[0x8e; 24]), Err(RtcpError::NotTwcc));
    let mut rec = TwccRecorder::new();
    for (s, t) in [(1u16, 0.0), (2, 1.0), (3, 300.0), (9, 301.0)] {
        rec.add(s, t);
    }
    let fb = rec.build(1, 2).remove(0);
    let mut truncated = 0;
    every_prefix(&fb, |b| match rtcp::parse_twcc(b) {
        Ok(_) | Err(RtcpError::NotTwcc) => {}
        Err(RtcpError::Truncated) => truncated += 1,
        Err(e) => panic!("{e}"),
    });
    assert!(truncated > 0);
    for seed in 0..2000 {
        let mut b = noise(seed, 20 + (seed % 60) as usize);
        b[0] = 0x8f;
        b[1] = 205;
        let _ = rtcp::parse_twcc(&b);
    }
}

#[test]
fn encode_twcc_guards() {
    let arrivals = std::collections::BTreeMap::from([(10i64, 100i64)]);
    assert_eq!(
        rtcp::encode_twcc(1, 2, 0, 5, &arrivals, 0),
        Err(RtcpError::NoArrival)
    );
    assert_eq!(
        rtcp::encode_twcc(1, 2, 5, 4, &arrivals, 0),
        Err(RtcpError::RangeTooLarge(0))
    );
    assert_eq!(
        rtcp::encode_twcc(1, 2, 0, 70000, &arrivals, 0),
        Err(RtcpError::RangeTooLarge(70001))
    );
    assert!(rtcp::encode_twcc(1, 2, 10, 10, &arrivals, 0).is_ok());
}

#[test]
fn rtcp_state_machines_take_garbage() {
    let mut fb = RtcpFeedback::new(1);
    let mut rx = RxStats::new(48_000);
    for seed in 0..2000u32 {
        let b = noise(u64::from(seed), (seed % 70) as usize);
        let t = f64::from(seed) * 3.7;
        fb.on_rtp(MediaKind::Audio, &b, t);
        fb.on_rtp(MediaKind::Video, &b, t);
        fb.on_rtcp(MediaKind::Audio, &b, t);
        rx.on_packet(&b, t);
        rx.on_sr(&b, t);
        let _ = fb.twcc_packets();
        let _ = fb.audio_report(t, 0, 0, 0);
        let _ = fb.video_report(t);
        let _ = rx.block(t);
    }
    // zero-length compound RTCP header (length 0 => 4 bytes) must advance
    fb.on_rtcp(MediaKind::Video, &[0x80, 200, 0, 0, 0x80, 200, 0, 0], 1.0);
    // NaN / infinite times do not panic
    fb.on_rtp(MediaKind::Audio, &[0x90; 20], f64::NAN);
    fb.on_rtp(MediaKind::Audio, &[0x90; 24], f64::INFINITY);
    let _ = fb.twcc_packets();
    let _ = fb.audio_report(f64::NAN, 0, 0, 0);
}

#[test]
fn nack_tracker_random_sequences() {
    let mut nt = rtcp::NackTracker::new();
    let seqs = noise(42, 4000);
    for (i, pair) in (0u32..).zip(seqs.as_chunks::<2>().0) {
        let seq = u16::from_be_bytes([pair[0], pair[1]]);
        let ssrc = u32::from(pair[0] & 3);
        if let Some(r) = nt.note(ssrc, seq, f64::from(i)) {
            assert!(!r.seqs.is_empty() && r.seqs.len() <= rtcp::NACK_KEEP);
            let _ = rtcp::build_nack(1, ssrc, &r.seqs);
        }
    }
}

#[test]
fn zrtp_unwrap_every_prefix_and_garbage() {
    let samples = [
        zrtp::build_init_zrtp_packet(zrtp::Role::Caller, 1, 2, 3, b"session", b"extra", 2).unwrap(),
        zrtp::build_ping_packet(1, 2, b"session").unwrap(),
        zrtp::build_end_call_packet(1, 2, 3),
        zrtp::wrap_media_packet(3, 1, b"rtp"),
        zrtp::build_p2p_signal(zrtp::Role::Callee, 1, 1, 1),
    ];
    for s in &samples {
        every_prefix(s, |b| {
            let p = zrtp::unwrap_packet(b);
            assert_eq!(p.is_none(), b.is_empty());
        });
    }
    // media shorter than its header
    assert_eq!(
        zrtp::unwrap_packet(&[3, 1, 2]),
        Some(Packet::MediaTruncated {
            msg_type: 3,
            raw: &[3, 1, 2]
        })
    );
    // control too short -> Other
    assert!(matches!(
        zrtp::unwrap_packet(&[1; 20]),
        Some(Packet::Other { msg_type: 1, .. })
    ));
    for seed in 0..5000 {
        let mut b = noise(seed, (seed % 90) as usize);
        if let Some(first) = b.first_mut() {
            *first = [1, 2, 3, 4, 0x7f, 0x0e, 0x55][(seed % 7) as usize];
        }
        if b.len() > 19 {
            b[18] = [2, 3, 11, 12, 32][(seed % 5) as usize];
            b[19] = 0;
        }
        let _ = zrtp::unwrap_packet(&b);
        let _ = zrtp::parse_room_updated(&b);
    }
}

#[test]
fn zrtp_lengths_past_the_end_are_clamped() {
    // InitZRTP request whose sessId length claims 0xffff bytes
    let mut init = zrtp::ControlHeader::new(zrtp::command::INIT_CALL_CALLER)
        .build()
        .to_vec();
    init.extend_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0, 0xff, 0xff, b'a', b'b']);
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&init) else {
        panic!()
    };
    assert_eq!(
        c.body,
        ControlBody::InitRequest {
            call_id: 1,
            peer_uid: 2,
            sess_id: b"ab",
            extra: None
        }
    );
    // server reply with a refusal, and with an address length past the end
    let mut reply = zrtp::ControlHeader {
        msg_type: 2,
        ..zrtp::ControlHeader::new(12)
    }
    .build()
    .to_vec();
    reply.extend_from_slice(&[5, 0, 0, 0]);
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&reply) else {
        panic!()
    };
    assert_eq!(
        c.body,
        ControlBody::InitReply {
            res: 5,
            accepted: None
        }
    );
    reply[21] = 0;
    reply.extend_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0, 0x40, 0, b'x']);
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&reply) else {
        panic!()
    };
    let ControlBody::InitReply {
        res: 0,
        accepted: Some(a),
    } = c.body
    else {
        panic!()
    };
    assert_eq!(a.public_addr, Some(&b"x"[..]));
    // Ping body too short for its length
    let mut ping = zrtp::ControlHeader::new(zrtp::command::PING)
        .build()
        .to_vec();
    ping.extend_from_slice(&[9, 0, b'q']);
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&ping) else {
        panic!()
    };
    assert_eq!(c.body, ControlBody::Ping { sess_id: b"q" });
}

#[test]
fn zrtp_builders_reject_oversized_strings() {
    let big = vec![0u8; 70_000];
    assert_eq!(
        zrtp::build_ping_packet(1, 2, &big),
        Err(ZrtpError::StringTooLong(70_000))
    );
    assert!(zrtp::build_init_zrtp_packet(zrtp::Role::Caller, 1, 2, 3, b"s", &big, 2).is_err());
    assert!(zrtp::build_ping_packet(1, 2, &big[..65535]).is_ok());
    assert_eq!(zrtp::parse_room_updated(&[1, 2, 3]), None);
    // short ping / bind request
    assert_eq!(
        zrtp::build_p2p_pong(zrtp::Role::Callee, &[0x7f]),
        vec![0x7f]
    );
    assert_eq!(
        zrtp::build_p2p_bind_answer(zrtp::Role::Caller, 1, &[1, 2, 3], b"a").len(),
        9 + 4 + 1
    );
}

#[test]
fn callv2_bad_frames() {
    let key = [5u8; 16];
    assert_eq!(callv2::decrypt("", &key), Err(CallV2Error::BlockLength(0)));
    assert_eq!(
        callv2::decrypt("abc", &key),
        Err(CallV2Error::BlockLength(1))
    );
    assert_eq!(
        callv2::decrypt(&"00".repeat(16), &key),
        Err(CallV2Error::BadDecrypt)
    );
    // Node's hex decoder stops at the first bad pair.
    let good = callv2::encrypt(b"hi", &key);
    assert_eq!(
        callv2::decrypt(&format!("{good}zz11"), &key).unwrap(),
        b"hi"
    );
    assert_eq!(callv2::decrypt(&format!("{good}1"), &key).unwrap(), b"hi");
    // wrong key: node says "bad decrypt" for this vector
    assert_eq!(
        callv2::decrypt(&good, &[6u8; 16]),
        Err(CallV2Error::BadDecrypt)
    );

    let mut p = FrameParser::new(key, true);
    assert!(p.push(b"no newline yet").is_empty());
    let out = p.push(b"\n$$ \t$zz#1#2#x#$nothex$");
    assert_eq!(out.len(), 3);
    assert_eq!(out[0], Frame::Token("no newline yet".into()));
    assert!(
        matches!(&out[1], Frame::Error { raw, error: CallV2Error::BlockLength(0) } if raw == "zz#1#2#x#")
    );
    assert!(
        matches!(&out[2], Frame::Error { raw, error: CallV2Error::BlockLength(0) } if raw == "nothex")
    );
    // An index past the total (the JS ignored one past 2^32 - 2) is rejected.
    let out = p.push(b"00#5#1#99999999999#$");
    assert_eq!(
        out,
        [Frame::Error {
            error: CallV2Error::PartIndexOutOfRange {
                index: 99_999_999_999,
                total: 1
            },
            raw: "00#5#1#99999999999#".into()
        }]
    );
    // A total of 0 (which the JS completed at once) is rejected.
    let out = p.push(format!("{good}#6#0#0#$").as_bytes());
    assert!(matches!(
        &out[..],
        [Frame::Error {
            error: CallV2Error::ZeroTotal,
            ..
        }]
    ));
    assert_eq!(p.partial_messages(), 0);
    // error raw is cut to 80 chars
    let long = "g".repeat(200);
    let out = p.push(format!("{long}$").as_bytes());
    assert!(matches!(&out[0], Frame::Error { raw, .. } if raw.len() == 80));
    for seed in 0..500u64 {
        let _ = p.push(&noise(seed, 100));
    }
}
