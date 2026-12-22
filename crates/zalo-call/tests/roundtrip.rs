//! Build -> parse round trips.

use zalo_call::callv2;
use zalo_call::rtcp::{self, TwccRecorder};
use zalo_call::rtp::{AUDIO_PT, AudioRtpHeader};
use zalo_call::srtp;
use zalo_call::zrtp::{self, ControlBody, Packet, Role, command, msg_type};

#[test]
fn audio_header_round_trip() {
    for (seq, ts, ssrc, tw, marker, pt) in [
        (0, 0, 0, 0, false, 0),
        (65535, u32::MAX, u32::MAX, 65535, true, 127),
        (1, 320, 7, 9, false, AUDIO_PT),
    ] {
        let h = AudioRtpHeader {
            marker,
            pt,
            seq,
            ts,
            ssrc,
            tw_seq: Some(tw),
        };
        assert_eq!(AudioRtpHeader::read(&h.build()), Some(h));
        assert_eq!(rtcp::read_tw_seq(&h.build()), Some(tw));
    }
}

#[test]
fn srtp_round_trip_sizes_rocs_and_no_seq() {
    let keys = srtp::session_keys(b"0123456789abcdefghijklmnopqrstuvwxyz").unwrap();
    for len in [0usize, 1, 15, 16, 17, 160, 1500] {
        let payload: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
        for roc in [0, 1, 0xffff_ffff] {
            let hdr = AudioRtpHeader {
                marker: false,
                pt: AUDIO_PT,
                seq: 40000,
                ts: 1,
                ssrc: 99,
                tw_seq: Some(1),
            }
            .build();
            let p = srtp::protect_rtp(&hdr, &payload, &keys, 40000, 99, roc, false).unwrap();
            let u = srtp::unprotect_rtp(&p, &keys, roc).expect("auth");
            assert_eq!(u.payload, payload);
            let n = srtp::protect_rtp(&hdr, &payload, &keys, 40000, 99, roc, true).unwrap();
            assert_eq!(n.len(), hdr.len() + len);
            // An empty noSeq payload is below NO_SEQ_MIN_PAYLOAD.
            assert_eq!(
                srtp::unprotect_rtp_no_seq(&n, &keys)
                    .map(srtp::Unauthenticated::into_unverified)
                    .map(|u| u.payload),
                (len >= srtp::NO_SEQ_MIN_PAYLOAD).then(|| payload.clone())
            );
        }
    }
}

#[test]
fn srtp_refuses_payloads_past_the_keystream_period() {
    // aesCmExpand has a 16-bit block counter that wraps without carry, so
    // past 1 MiB the keystream would repeat within the packet.
    let keys = srtp::session_keys(&[7; 30]).unwrap();
    let hdr = [0x80, 112, 0, 1, 0, 0, 0, 0, 0, 0, 0, 5];
    let max = vec![0u8; srtp::MAX_PAYLOAD_LEN];
    for no_seq in [false, true] {
        let p = srtp::protect_rtp(&hdr, &max, &keys, 1, 5, 0, no_seq).unwrap();
        // The full period never repeats a 32-byte block of keystream start.
        assert_ne!(p[12..44], p[p.len() - 32..]);
        let over = vec![0u8; srtp::MAX_PAYLOAD_LEN + 1];
        assert_eq!(
            srtp::protect_rtp(&hdr, &over, &keys, 1, 5, 0, no_seq),
            Err(srtp::SrtpError::PayloadTooLong(srtp::MAX_PAYLOAD_LEN + 1))
        );
    }
    let p = srtp::protect_rtp(&hdr, &max, &keys, 1, 5, 0, false).unwrap();
    assert_eq!(srtp::unprotect_rtp(&p, &keys, 0).unwrap().payload, max);
    // Over-long input is refused on the receive side too.
    let mut big = hdr.to_vec();
    big.resize(12 + srtp::MAX_PAYLOAD_LEN + 1 + srtp::AUTH_TAG_LEN, 0);
    assert!(srtp::unprotect_rtp(&big, &keys, 0).is_none());
    big.truncate(12 + srtp::MAX_PAYLOAD_LEN + 1);
    assert!(srtp::unprotect_rtp_no_seq(&big, &keys).is_none());
    big.pop();
    assert!(srtp::unprotect_rtp_no_seq(&big, &keys).is_some());
}

#[test]
fn twcc_round_trip() {
    let mut rec = TwccRecorder::new();
    let arrivals: Vec<(u16, f64)> = (0..300u16)
        .filter(|s| s % 5 != 2)
        .map(|s| (s.wrapping_add(65400), 5000.0 + f64::from(s) * 3.3))
        .collect();
    for &(s, t) in &arrivals {
        rec.add(s, t);
    }
    let fb = rec.build(1, 2);
    assert_eq!(fb.len(), 1);
    let p = rtcp::parse_twcc(&fb[0]).unwrap();
    assert_eq!(p.base, 65400);
    assert_eq!(p.count, 300); // first to last arrival, the missing ones included
    let received = p.status.iter().filter(|&&s| s != 0).count();
    assert_eq!(received, arrivals.len());
    // Sum of deltas from the reference time reaches the last arrival.
    let total: i64 = p.delta_q.iter().map(|&d| i64::from(d)).sum();
    let last_q = (arrivals.last().unwrap().1 * 4.0).round() as i64;
    assert_eq!(i64::from(p.ref_units) * 256 + total, last_q);
}

#[test]
fn nack_build_covers_seqs() {
    let seqs = [65530, 65531, 65535, 0, 3, 20, 21, 22];
    let b = rtcp::build_nack(1, 2, &seqs);
    let mut got = Vec::new();
    for item in b[12..].as_chunks::<4>().0 {
        let pid = u16::from_be_bytes([item[0], item[1]]);
        let blp = u16::from_be_bytes([item[2], item[3]]);
        got.push(pid);
        for bit in 0..16 {
            if blp & (1 << bit) != 0 {
                got.push(pid.wrapping_add(bit + 1));
            }
        }
    }
    assert_eq!(got, seqs);
}

#[test]
fn zrtp_init_round_trip() {
    let pkt = zrtp::build_init_zrtp_packet(Role::Callee, 5, 6, 7, b"sess", b"extra", 2).unwrap();
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&pkt) else {
        panic!()
    };
    assert_eq!(c.header.cmd, command::INIT_CALL_CALLEE);
    assert_eq!(c.header.uid, 5);
    assert_eq!(
        c.body,
        ControlBody::InitRequest {
            call_id: 7,
            peer_uid: 6,
            sess_id: b"sess",
            extra: Some(b"extra")
        }
    );

    let pkt = zrtp::build_init_zrtp_packet(Role::Caller, 5, 6, 7, b"sess", b"", 2).unwrap();
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&pkt) else {
        panic!()
    };
    assert_eq!(
        c.body,
        ControlBody::InitRequest {
            call_id: 7,
            peer_uid: 6,
            sess_id: b"sess",
            extra: None
        }
    );
}

#[test]
fn zrtp_ping_end_media_p2p_round_trip() {
    let ping = zrtp::build_ping_packet(1, 2, b"abc").unwrap();
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&ping) else {
        panic!()
    };
    assert_eq!(c.body, ControlBody::Ping { sess_id: b"abc" });
    assert_eq!((c.header.magic, c.header.token), (1, 2));
    let end = zrtp::build_end_call_packet(1, 2, 0xfeed);
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&end) else {
        panic!()
    };
    assert_eq!(c.body, ControlBody::EndCall { call_id: 0xfeed });
    for t in [
        msg_type::AUDIO_RTP,
        msg_type::AUDIO_FEC,
        msg_type::AUDIO_RTCP,
        msg_type::VIDEO_RTP,
        msg_type::VIDEO_FEC,
    ] {
        let p = zrtp::wrap_media_packet(t, 0xabcd, b"rtp");
        assert_eq!(
            zrtp::unwrap_packet(&p),
            Some(Packet::Media {
                msg_type: t,
                token: Some(0xabcd),
                payload: b"rtp"
            })
        );
    }
    let down = [msg_type::AUDIO_RTP_DOWN, 1, 2, 3];
    assert_eq!(
        zrtp::unwrap_packet(&down),
        Some(Packet::Media {
            msg_type: 4,
            token: None,
            payload: &[1, 2, 3]
        })
    );
    let a = zrtp::wrap_p2p_audio(Role::Callee, 0x0102_0304, b"xyz");
    assert_eq!(
        zrtp::unwrap_packet(&a),
        Some(Packet::P2p {
            b1: 0,
            b2: 1,
            field38: 0x0102_0304,
            kind: zrtp::p2p_kind::AUDIO,
            cmd: u16::from(zrtp::p2p_kind::AUDIO),
            data: b"xyz"
        })
    );
}

#[test]
fn callv2_round_trip_and_split() {
    let key = [9u8; 16];
    for len in [0usize, 1, 15, 16, 17, 1999, 2000, 2001, 5000] {
        let plain: Vec<u8> = (0..len).map(|i| b'a' + (i % 26) as u8).collect();
        let hex = callv2::encrypt(&plain, &key);
        let frames = callv2::encode_frames(&hex, 1_700_000_000_000);
        assert_eq!(frames.len(), hex.len().div_ceil(callv2::MAX_FRAME_HEX));
        let mut p = callv2::FrameParser::new(key, false);
        // feed in odd-sized pieces, frames reversed to check out-of-order parts
        let stream: String = frames.iter().rev().cloned().collect();
        let mut out = Vec::new();
        for piece in stream.as_bytes().chunks(777) {
            out.extend(p.push(piece));
        }
        assert_eq!(out, [callv2::Frame::Message { plain, raw: hex }]);
    }
}

#[test]
fn callv2_frame_that_is_not_a_token() {
    // expect_token, but the first bytes are already a hex frame
    let key = [1u8; 16];
    let hex = callv2::encrypt(b"{}", &key);
    let mut p = callv2::FrameParser::new(key, true);
    let out = p.push(format!("{hex}$\n").as_bytes());
    assert_eq!(
        out,
        [callv2::Frame::Message {
            plain: b"{}".to_vec(),
            raw: hex
        }]
    );
}
