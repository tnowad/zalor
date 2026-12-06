//! Vectors from the zalo-for-linux JS tests (`tests/zcall-*.test.js`), plus
//! known-answer vectors produced by running the JS modules
//! (`native-engine/{rtp,rtcp,srtp-aes,zrtp-packet}.js`,
//! `tools/lib/callv2-crypto.js`) on node v24 with the inputs below.

mod common;

use common::{hex, to_hex};
use zalo_call::rtcp::{
    self, MediaKind, NackRequest, NackTracker, ReportBlock, RtcpFeedback, SenderReport,
    TwccRecorder,
};
use zalo_call::rtp::{
    AUDIO_PT, AudioRtpHeader, DEFAULT_SFU_BYTE0, GroupAudioRtpHeader, GroupVideoRtpHeader, SfuExt,
};
use zalo_call::srtp::{self, SrtpError};
use zalo_call::zrtp::{
    self, ControlBody, ControlHeader, GroupInitLayout, Packet, Role, command, msg_type, p2p_kind,
};
use zalo_call::{callv2, zrtp::VidQualEntry, zrtp::VidQualLayer};

fn ext_ids(h: &[u8]) -> Vec<(u8, usize)> {
    assert_eq!(u16::from_be_bytes([h[12], h[13]]), 0xbede);
    let end = 16 + 4 * usize::from(u16::from_be_bytes([h[14], h[15]]));
    let mut out = Vec::new();
    let mut o = 16;
    while o < end {
        if h[o] == 0 {
            o += 1;
            continue;
        }
        let (id, len) = (h[o] >> 4, usize::from(h[o] & 0x0f) + 1);
        out.push((id, len));
        o += 1 + len;
    }
    out
}

// --- zcall-rtp-rate.test.js ------------------------------------------------------

#[test]
fn audio_rtp_header_builds_and_parses() {
    let h = AudioRtpHeader {
        marker: true,
        pt: AUDIO_PT,
        seq: 105,
        ts: 960_320,
        ssrc: 987_654_321,
        tw_seq: Some(502),
    };
    let b = h.build();
    assert_eq!(b.len(), 20);
    assert_eq!(to_hex(&b), "90f00069000ea7403ade68b1bede00015101f600");
    assert_eq!(AudioRtpHeader::read(&b), Some(h));
}

// --- zcall-group-audio-twcc.test.js ----------------------------------------------

#[test]
fn group_audio_header_has_level_and_capture_time_no_twcc() {
    let h = GroupAudioRtpHeader {
        seq: 0x3bcd,
        ts: 1,
        ssrc: 0x0764_2455,
        marker: false,
        pt: AUDIO_PT,
        capture_ms: 1_759_900_000_123.5,
        level: 80,
    }
    .build();
    assert_eq!(h.len(), 28);
    assert_eq!(u16::from_be_bytes([h[14], h[15]]), 3);
    assert_eq!(ext_ids(&h), vec![(2, 1), (13, 7)]);
    assert_eq!(h[17], 80);
    assert_eq!(
        to_hex(&h),
        "90703bcd0000000107642455bede00032050d6906fe01f9db0000000"
    );
}

fn gv(sfu: Option<SfuExt>) -> GroupVideoRtpHeader {
    GroupVideoRtpHeader {
        seq: 1,
        ts: 1,
        ssrc: 1,
        tw_seq: 7,
        marker: false,
        pt: 97,
        sfu,
        layer_seq: 0x1234,
        capture_ms: 1_759_900_000_123.0,
        send_ms: 1_759_900_000_130.0,
        sfu_byte0: DEFAULT_SFU_BYTE0,
    }
}

#[test]
fn group_video_header_keeps_twcc() {
    let h = gv(Some(SfuExt {
        id: 12,
        long: false,
    }))
    .build();
    assert!(ext_ids(&h).iter().any(|&(id, _)| id == 5));
    assert_eq!(
        to_hex(&h),
        "906100010000000100000001bede00053280851e510007c2031234d6906fe01f7cf00000"
    );
    assert_eq!(rtcp::read_tw_seq(&h), Some(7));
}

#[test]
fn group_video_header_long_and_default_kat() {
    let long = GroupVideoRtpHeader {
        seq: 65535,
        ts: 0xffff_ffff,
        ssrc: 0xdead_beef,
        tw_seq: 0xfffe,
        marker: true,
        pt: 96,
        sfu: Some(SfuExt { id: 0, long: true }),
        layer_seq: 9,
        capture_ms: 1_759_900_000_999.75,
        send_ms: 1_759_900_001_000.0,
        sfu_byte0: DEFAULT_SFU_BYTE0,
    };
    assert_eq!(
        to_hex(&long.build()),
        "90e0ffffffffffffdeadbeefbede00063284000051fffee603000900000000d6906fe0ffefa00000"
    );
    let none = GroupVideoRtpHeader {
        seq: 2,
        ts: 3,
        ssrc: 4,
        tw_seq: 5,
        layer_seq: 0,
        pt: 97,
        capture_ms: 0.0,
        send_ms: 0.0,
        ..gv(None)
    };
    assert_eq!(
        to_hex(&none.build()),
        "906100020000000300000004bede000532000000510005c2030000d6aa7e800000000000"
    );
}

// --- zcall-crypto-srtp.test.js ---------------------------------------------------

#[test]
fn session_keys_lengths_and_kat() {
    let k = srtp::session_keys(&[0x42; 30]).unwrap();
    assert_eq!(to_hex(&k.enc), "180212d38dfa9cee5c5ac2c75c22e2d3");
    assert_eq!(to_hex(&k.auth), "26113213c6e2fabbfd6acf67a7ce3bb231d3bbe3");
    assert_eq!(to_hex(&k.salt), "66a5af7287c145c490e707d7473b");
    let k = srtp::session_keys(b"0123456789abcdefghijklmnopqrst").unwrap();
    assert_eq!(to_hex(&k.enc), "c783957b095650efb316d543a3576cfa");
    assert_eq!(to_hex(&k.auth), "a4250f3c85fe6eec6ccb572dc456b50d250d594c");
    assert_eq!(to_hex(&k.salt), "b09e1335bbda82a3696548531def");
}

#[test]
fn session_keys_reject_short_master() {
    assert_eq!(
        srtp::session_keys(&[0; 29]),
        Err(SrtpError::MasterTooShort(29))
    );
}

#[test]
fn master_from_sess_id() {
    let s = b"012345678901234567890123456789extra";
    assert_eq!(srtp::master_from_sess_id(s).unwrap(), &s[..30]);
    assert_eq!(
        srtp::master_from_sess_id(b"short"),
        Err(SrtpError::SessIdTooShort(5))
    );
}

#[test]
fn packet_iv_deterministic_and_kat() {
    let k = srtp::session_keys(&[0x42; 30]).unwrap();
    let a = srtp::packet_iv(&k.salt, 0x1234_5678, 100, 0);
    assert_eq!(a, srtp::packet_iv(&k.salt, 0x1234_5678, 100, 0));
    assert_ne!(a, srtp::packet_iv(&k.salt, 0x1234_5678, 101, 0));
    assert_eq!(to_hex(&a), "66a5af7295f513bc90e707d7475f0000");
    assert_eq!(
        to_hex(&srtp::packet_iv(&k.salt, 0x1234_5678, 0xffff, 0x0102_0304)),
        "66a5af7295f513bc91e504d3b8c40000"
    );
}

fn plain_header(seq: u16, ts: u32, ssrc: u32) -> Vec<u8> {
    let mut h = vec![0u8; 12];
    h[0] = 0x80;
    h[1] = 112;
    h[2..4].copy_from_slice(&seq.to_be_bytes());
    h[4..8].copy_from_slice(&ts.to_be_bytes());
    h[8..12].copy_from_slice(&ssrc.to_be_bytes());
    h
}

#[test]
fn protect_unprotect_kat() {
    let k = srtp::session_keys(&[0x42; 30]).unwrap();
    let hdr = plain_header(1234, 960_000, 0xdead_beef);
    let opus = b"Testing Opus Audio Frame Payload 1234567890!@#$%^&*()";
    let p = srtp::protect_rtp(&hdr, opus, &k, 1234, 0xdead_beef, 0, false).unwrap();
    assert_eq!(p.len(), hdr.len() + opus.len() + 10);
    assert_eq!(
        to_hex(&p),
        "807004d2000ea600deadbeef69daad9c871d1f3a6b2f72128bbbdab29c2e5704da9c7435f7d4d4a34d486925cae08232c13bc86e264c6d74ab4edb8d9724e277fa86c24fd991c0f304e5d2"
    );
    let u = srtp::unprotect_rtp(&p, &k, 0).unwrap();
    assert_eq!(
        (u.seq, u.ssrc, u.payload.as_slice()),
        (1234, 0xdead_beef, &opus[..])
    );

    let p7 = srtp::protect_rtp(&hdr, opus, &k, 1234, 0xdead_beef, 7, false).unwrap();
    assert_eq!(
        to_hex(&p7),
        "807004d2000ea600deadbeef94f938af4f20a487e0ace9d70f0be38ea63b10fc4ef3e92d8c4e4a1231fc4734b0009eeff716ec9513db830a93cd4250116babb8d85471ed412c7ce4b1a38e"
    );
    assert_eq!(srtp::unprotect_rtp(&p7, &k, 7).unwrap().payload, opus);
    assert!(
        srtp::unprotect_rtp(&p7, &k, 0).is_none(),
        "wrong ROC fails the tag"
    );
}

#[test]
fn protect_with_extension_header_kat() {
    let k = srtp::session_keys(b"0123456789abcdefghijklmnopqrst").unwrap();
    let hdr = AudioRtpHeader {
        marker: false,
        pt: AUDIO_PT,
        seq: 50000,
        ts: 50000 * 320,
        ssrc: 2002,
        tw_seq: Some(50000),
    }
    .build();
    let p = srtp::protect_rtp(&hdr, &[0xf8, 0xff, 0xfe], &k, 50000, 2002, 0, false).unwrap();
    assert_eq!(
        to_hex(&p),
        "9070c35000f42400000007d2bede000151c3500013ab9d3cdf9ce5958b4627a6ff"
    );
    assert_eq!(
        srtp::unprotect_rtp(&p, &k, 0).unwrap().payload,
        [0xf8, 0xff, 0xfe]
    );
}

#[test]
fn rejects_tampered_payload_or_tag() {
    let k = srtp::session_keys(&[0x42; 30]).unwrap();
    let hdr = plain_header(55, 1000, 0x1122_3344);
    let p =
        srtp::protect_rtp(&hdr, b"Authentic audio data", &k, 55, 0x1122_3344, 0, false).unwrap();
    let mut t = p.clone();
    t[15] ^= 0xff;
    assert!(srtp::unprotect_rtp(&t, &k, 0).is_none());
    let mut t = p.clone();
    *t.last_mut().unwrap() ^= 0x01;
    assert!(srtp::unprotect_rtp(&t, &k, 0).is_none());
}

// --- zcall-srtp-noseq.test.js ----------------------------------------------------

fn noseq_hdr(seq: u16) -> Vec<u8> {
    hex(&format!(
        "90f0{seq:04x}6520edc207642455bede00032050d6b35d374de7429a0000"
    ))
}

#[test]
fn no_seq_aes_cm_index_zero_no_tag() {
    let k = srtp::session_keys(b"0123456789abcdefghijklmnopqrst").unwrap();
    let opus = b"opus frame";
    let pkt =
        srtp::protect_rtp(&noseq_hdr(0x3bcd), opus, &k, 0x3bcd, 0x0764_2455, 5, true).unwrap();
    assert_eq!(u16::from_be_bytes([pkt[2], pkt[3]]), 0x3bcd);
    assert_eq!(
        pkt.len(),
        noseq_hdr(0).len() + opus.len(),
        "null auth: no tag"
    );
    assert_eq!(
        to_hex(&pkt),
        "90f03bcd6520edc207642455bede00032050d6b35d374de7429a0000c855119fc6112ef895cd"
    );
    let other = srtp::protect_rtp(&noseq_hdr(1), opus, &k, 1, 0x0764_2455, 0, true).unwrap();
    assert_eq!(pkt[4..], other[4..]);
    let got = srtp::unprotect_rtp_no_seq(&pkt, &k)
        .map(srtp::Unauthenticated::into_unverified)
        .unwrap();
    assert_eq!(got.seq, 0x3bcd);
    assert_eq!(got.payload, b"opus frame");
}

// --- zcall-zrtp-packet.test.js ---------------------------------------------------

#[test]
fn wraps_and_unwraps_media() {
    let payload = b"audio-payload-sample-bytes";
    let pkt = zrtp::wrap_media_packet(msg_type::AUDIO_RTP, 0x1234_5678, payload);
    assert_eq!(pkt.len(), zrtp::MEDIA_HEADER_LEN + payload.len());
    assert_eq!(
        to_hex(&pkt),
        "0378563412617564696f2d7061796c6f61642d73616d706c652d6279746573"
    );
    assert_eq!(
        zrtp::unwrap_packet(&pkt),
        Some(Packet::Media {
            msg_type: msg_type::AUDIO_RTP,
            token: Some(0x1234_5678),
            payload
        })
    );
}

#[test]
fn control_header_layout() {
    let h = ControlHeader {
        seq: 42,
        uid: 10001,
        token: 9999,
        ..ControlHeader::new(command::PING)
    }
    .build();
    assert_eq!(h.len(), zrtp::CONTROL_HEADER_LEN);
    assert_eq!(h[0], msg_type::CONTROL);
    assert_eq!(h[1], zrtp::MAGIC_BYTE);
    assert_eq!(to_hex(&h), "017e000000002a000000112700000f270000020000");
}

#[test]
fn ping_and_end_call() {
    let ping = zrtp::build_ping_packet(12345, 67890, b"session-id-123").unwrap();
    assert!(ping.len() > zrtp::CONTROL_HEADER_LEN);
    assert_eq!(ping[1], 0x01);
    assert_eq!(
        to_hex(&ping),
        "0101000000000000000039300000320901000200010e0073657373696f6e2d69642d313233"
    );
    let end = zrtp::build_end_call_packet(12345, 67890, 999);
    assert_eq!(end.len(), zrtp::CONTROL_HEADER_LEN + 4);
    assert_eq!(
        to_hex(&end),
        "017e00000000000000003930000032090100030000e7030000"
    );
}

#[test]
fn init_zrtp_caller_and_callee() {
    let pkt_caller =
        zrtp::build_init_zrtp_packet(Role::Caller, 1001, 3003, 2002, b"my-session-token", b"", 2)
            .unwrap();
    assert_eq!(pkt_caller[0], msg_type::CONTROL);
    assert_eq!(
        u16::from_le_bytes([pkt_caller[18], pkt_caller[19]]),
        command::INIT_CALL_CALLER
    );
    assert_eq!(
        to_hex(&pkt_caller),
        "017e0000000000000000e9030000000000000b0002d2070000bb0b000010006d792d73657373696f6e2d746f6b656e"
    );
    let callee_pkt = zrtp::build_init_zrtp_packet(
        Role::Callee,
        3003,
        1001,
        2002,
        b"my-session-token",
        b"xy",
        2,
    )
    .unwrap();
    assert_eq!(
        u16::from_le_bytes([callee_pkt[18], callee_pkt[19]]),
        command::INIT_CALL_CALLEE
    );
    assert_eq!(
        to_hex(&callee_pkt),
        "017e0000000000000000bb0b0000000000000c0002d2070000e903000010006d792d73657373696f6e2d746f6b656e02007879"
    );
}

// --- zcall-audio.test.js (wire part) ---------------------------------------------

#[test]
fn change_address_and_p2p_signal() {
    let pkt = zrtp::build_change_address_packet(123_456, 0xdead_beef, 1, b"sess-xyz").unwrap();
    assert_eq!(
        to_hex(&pkt),
        "0101000000000100000040e20100efbeadde0e00010800736573732d78797a"
    );
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&pkt) else {
        panic!("control")
    };
    assert_eq!(
        (c.header.cmd, c.header.sub_cmd, c.header.uid, c.header.token),
        (command::CHANGE_ADDRESS, 1, 123_456, 0xdead_beef)
    );
    let stop = zrtp::build_p2p_signal(Role::Caller, 999, 2, 0);
    assert_eq!(stop.len(), 14);
    assert_eq!(stop[7], p2p_kind::SIGNAL);
    assert_eq!(stop[9], 2);
    assert_eq!(to_hex(&stop), "7f0000e703000005000200000000");
}

// --- known-answer vectors from the JS modules -----------------------------------

#[test]
fn group_and_share_packets_kat() {
    let want = [
        "017e000000000000000007000000000000000c0004000000000000000002006773040000050001",
        "017e000000000000000007000000000000000b00060d0c0b0a01050002006773040000050101",
        "017e000000000000000007000000000000000c00040d0c0b0a0000000002006773040000050101",
        "017e000000000000000007000000000000000c00040d0c0b0a0403020102006773040000050101",
    ];
    for (layout, want) in GroupInitLayout::ALL.into_iter().zip(want) {
        let host = layout == GroupInitLayout::Sub6;
        let video = layout != GroupInitLayout::Zero;
        let p = zrtp::build_group_init_zrtp_packet(
            host,
            7,
            b"gs",
            video,
            0x0a0b_0c0d,
            0x0102_0304,
            layout,
        )
        .unwrap();
        assert_eq!(to_hex(&p), want, "{layout:?}");
    }
    assert_eq!(
        to_hex(&zrtp::build_share_init_zrtp_packet(12044, b"ss").unwrap()),
        "017e00000000000000000c2f0000000000000c0004000000000000000002007373040000ff0100"
    );
    assert_eq!(
        to_hex(&zrtp::build_share_zavi_ping_packet(12044, 5, b"ss").unwrap()),
        "017e00000000000000000c2f000005000000330001000000000000000002007373"
    );
    assert_eq!(
        to_hex(&zrtp::build_zavi_ping_packet(1, 2, b"s", false).unwrap()),
        "017e0000000000000000010000000200000033000100000000000000000100730300000500"
    );
}

#[test]
fn req_forward_vid_qual_sync_kat() {
    let p = zrtp::build_req_forward_packet(1, 2, 3, 10, &zrtp::req_forward_status(49, 24, 3));
    assert_eq!(
        to_hex(&p),
        "01010000000003000000010000000200000020000a140000001800000001000000010000003100000003000000"
    );
    let entries = [
        VidQualEntry {
            uid: 0x1122_3344,
            quality_id: 0xff,
        },
        VidQualEntry {
            uid: 5,
            quality_id: 0,
        },
    ];
    assert_eq!(
        to_hex(&zrtp::build_group_vid_qual_req(1, 2, 0, &entries).unwrap()),
        "01010000000000000000010000000200000020000d0b000244332211ff0500000000"
    );
    let layers = [
        VidQualLayer {
            id: 0,
            a: 300,
            b: 720,
            c: 360,
        },
        VidQualLayer {
            id: 4,
            a: 700,
            b: 960,
            c: 480,
        },
    ];
    assert_eq!(
        to_hex(&zrtp::build_group_vid_qual_config(1, 2, 0, &layers).unwrap()),
        "01010000000000000000010000000200000020000c130002002c010000d002680104bc020000c003e001"
    );
    assert_eq!(
        to_hex(&zrtp::build_group_sync_packet(1, 2, 3, 14)),
        "01010000000003000000010000000200000021000e"
    );
}

#[test]
fn p2p_packets_kat() {
    assert_eq!(
        to_hex(&zrtp::build_p2p_bind(Role::Callee, 999, 0x1234, 3)),
        "7f0001e70300000100341200000003"
    );
    let bind_peer = hex(
        "7f000001020304020034120000000305000000", /* seq, index, len 5 */
    );
    let mut req = bind_peer.clone();
    req.extend_from_slice(b"12|3\xff");
    let ans = zrtp::build_p2p_bind_answer(Role::Callee, 0x0403_0201, &req, b"1.2.3.4|5");
    assert_eq!(
        to_hex(&ans),
        "7f000101020304030034120000000309000000312e322e332e347c35"
    );
    let ping = hex("7f000001020304040001");
    assert_eq!(
        to_hex(&zrtp::build_p2p_pong(Role::Callee, &ping)),
        "7f000101020304040002"
    );
    assert_eq!(
        to_hex(&zrtp::wrap_p2p_audio(Role::Caller, 1, &[0xab, 0xcd])),
        "7f0000010000000600abcd"
    );
    assert_eq!(
        to_hex(&zrtp::wrap_p2p_video(Role::Callee, 1, &[0xab, 0xcd])),
        "7f0001010000000800abcd"
    );
    assert_eq!(
        to_hex(&zrtp::wrap_p2p_rtcp(Role::Caller, 1, false, &[0x80])),
        "7f000001000000070080"
    );
    assert_eq!(
        to_hex(&zrtp::wrap_p2p_rtcp(Role::Caller, 1, true, &[0x80])),
        "7f000001000000090080"
    );
}

#[test]
fn init_reply_parse_kat() {
    let rep = hex(
        "027e000000000000000009000000000000000b0002000000000d0c0b0a28dfe6130b003132372e302e302e317c35",
    );
    let Some(Packet::Control(c)) = zrtp::unwrap_packet(&rep) else {
        panic!("control")
    };
    assert_eq!(c.header.msg_type, 2);
    assert_eq!(c.header.magic, 126);
    assert_eq!((c.header.uid, c.header.cmd, c.header.sub_cmd), (9, 11, 2));
    let ControlBody::InitReply {
        res: 0,
        accepted: Some(a),
    } = c.body
    else {
        panic!("{:?}", c.body)
    };
    assert_eq!(a.call_id, 168_496_141);
    assert_eq!(a.server_token, 333_897_512);
    assert_eq!(zrtp::latin1(a.public_addr.unwrap()), "127.0.0.1|5");
}

#[test]
fn room_updated_kat() {
    assert_eq!(
        zrtp::parse_room_updated(&hex("0100000002000000ffffffff")),
        Some(vec![1, 2, 0xffff_ffff])
    );
}

#[test]
fn twcc_feedback_kat() {
    let mut rec = TwccRecorder::new();
    for (s, t) in [
        (100, 1000.0),
        (101, 1000.25),
        (103, 1010.0),
        (104, 1009.0),
        (110, 1500.0),
        (111, 1501.0),
        (112, 1502.0),
        (113, 1503.0),
        (114, 1504.0),
        (115, 1505.0),
        (116, 1506.0),
        (117, 1507.0),
        (118, 1508.0),
        (119, 1600.0),
    ] {
        rec.add(s, t);
    }
    let fb = rec.build(0x1111_1111, 0x2222_2222);
    assert_eq!(fb.len(), 1);
    assert_eq!(
        to_hex(&fb[0]),
        "8fcd000a11111111222222220064001400000f00d460c095d558a00127fffc07ac0404040404040404017000"
    );
    let p = rtcp::parse_twcc(&fb[0]).unwrap();
    assert_eq!(
        (
            p.sender_ssrc,
            p.media_ssrc,
            p.base,
            p.count,
            p.ref_units,
            p.fb_count
        ),
        (0x1111_1111, 0x2222_2222, 100, 20, 15, 0)
    );
    assert_eq!(
        p.status,
        [1, 1, 0, 1, 2, 0, 0, 0, 0, 0, 2, 1, 1, 1, 1, 1, 1, 1, 1, 2]
    );
    assert_eq!(
        p.delta_q,
        [160, 1, 39, -4, 1964, 4, 4, 4, 4, 4, 4, 4, 4, 368]
    );
    assert!(rec.build(1, 2).is_empty());
}

#[test]
fn twcc_wrap_and_multi_kat() {
    let mut rec = TwccRecorder::new();
    for (s, t) in [(65534, 5.0), (65535, 6.0), (0, 7.0), (2, 8.0)] {
        rec.add(s, t);
    }
    assert_eq!(
        rec.build(1, 2)
            .iter()
            .map(|b| to_hex(b))
            .collect::<Vec<_>>(),
        ["8fcd00060000000100000002fffe000500000000d510140404040000"]
    );

    let mut rec = TwccRecorder::new();
    for i in (0..900u16).step_by(3) {
        rec.add(i, 10000.0 + f64::from(i));
    }
    let fb = rec.build(1, 2);
    assert_eq!(fb.len(), 3);
    assert_eq!(rec.sent, 3);
    // first 24 bytes of each, then the full third one
    assert!(to_hex(&fb[0]).starts_with("8fcd004300000001000000020000019000009c00d041c104c410"));
    assert!(to_hex(&fb[1]).starts_with("8fcd00430000000100000002019001900000a201c104c410d041"));
    assert_eq!(
        to_hex(&fb[2]),
        "8fcd00140000000100000002032000620000a802c410d041c104c410d041c104c410d041c104c410d041c104c410d041c40c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c000000"
    );
}

#[test]
fn reports_kat() {
    let sr = SenderReport {
        ssrc: 0xaabb_ccdd,
        now_ms: 1_759_900_000_123.0,
        rtp_ts: 123_456,
        packets: 50,
        octets: 4000,
        blocks: vec![ReportBlock {
            ssrc: 0x0102_0304,
            fraction_lost: 25,
            cum_lost: -3,
            ext_high_seq: 0x10005,
            jitter: 77,
            lsr: 0x1234_5678,
            dlsr: 0x9abc,
        }],
    };
    assert_eq!(
        to_hex(&sr.build().unwrap()),
        "81c8000caabbccddec906fe01f7ced910001e2400000003200000fa00102030419fffffd000100050000004d1234567800009abc"
    );
    let rr = rtcp::build_rr(
        5,
        &[ReportBlock {
            ssrc: 6,
            fraction_lost: 0,
            cum_lost: 0x7f_ffff,
            ext_high_seq: 7,
            jitter: 8,
            lsr: 9,
            dlsr: 10,
        }],
    )
    .unwrap();
    assert_eq!(
        to_hex(&rr),
        "81c900070000000500000006007fffff0000000700000008000000090000000a"
    );
    assert_eq!(
        to_hex(&rtcp::build_sdes(0x0102_0304)),
        "81ca00020102030401000000"
    );
    assert_eq!(to_hex(&rtcp::build_pli(1, 2)), "81ce00020000000100000002");
    assert_eq!(
        to_hex(&rtcp::build_nack(
            1,
            2,
            &[65534, 65535, 0, 5, 30, 31, 47, 48]
        )),
        "81cd00050000000100000002fffe0043001e0001002f0001"
    );
    assert_eq!(
        rtcp::ntp_now(1_759_900_000_123.0),
        (3_968_888_800, 528_280_977)
    );
}

#[test]
fn nack_tracker_kat() {
    let mut nt = NackTracker::new();
    let r = |seqs: &[u16]| {
        Some(NackRequest {
            ssrc: 7,
            seqs: seqs.to_vec(),
        })
    };
    assert_eq!(nt.note(7, 65530, 0.0), None);
    assert_eq!(nt.note(7, 65534, 10.0), r(&[65531, 65532, 65533]));
    assert_eq!(nt.note(7, 2, 20.0), r(&[65535, 0, 1]));
    assert_eq!(nt.note(7, 2, 50.0), r(&[65531, 65532, 65533]));
    assert_eq!(nt.note(7, 2, 100.0), r(&[65531, 65532, 65533, 65535, 0, 1]));
    assert_eq!(nt.note(7, 65533, 101.0), r(&[65535, 0, 1]));
    assert_eq!(nt.note(7, 2, 130.0), r(&[65531, 65532]));
    assert_eq!(nt.note(7, 200, 140.0), None);
    assert_eq!(nt.note(7, 201, 150.0), None);
    assert_eq!(nt.note(7, 2, 600.0), None);
}

#[test]
fn rtcp_feedback_kat() {
    let mk = |seq: u16, ts: u32, tw: u16| {
        AudioRtpHeader {
            marker: false,
            pt: AUDIO_PT,
            seq,
            ts,
            ssrc: 2002,
            tw_seq: Some(tw),
        }
        .build()
    };
    let mut fb = RtcpFeedback::new(1001);
    fb.on_rtp(MediaKind::Audio, &mk(10, 3200, 1), 1000.0);
    fb.on_rtp(MediaKind::Audio, &mk(11, 3520, 2), 1021.0);
    fb.on_rtp(MediaKind::Audio, &mk(13, 4160, 4), 1059.0);
    fb.on_rtp(MediaKind::Audio, &mk(13, 4160, 4), 1060.0);
    fb.on_rtp(MediaKind::Audio, &mk(12, 3840, 3), 1070.0);
    let mut sr_in = SenderReport {
        ssrc: 2002,
        now_ms: 1_759_900_000_500.0,
        rtp_ts: 1,
        packets: 1,
        octets: 1,
        blocks: vec![],
    }
    .build()
    .unwrap();
    sr_in.extend_from_slice(&rtcp::build_sdes(2002));
    fb.on_rtcp(MediaKind::Audio, &sr_in, 1080.0);
    let tw = fb.twcc_packets();
    assert_eq!(
        tw.iter().map(|b| to_hex(b)).collect::<Vec<_>>(),
        ["8fcd0006000003e9000007d20001000400000f00d580a054c4ffd400"]
    );
    assert_eq!(
        to_hex(&fb.audio_report(1500.0, 99, 3, 300)),
        "81c8000c000003e983aa7e818000000000000063000000030000012c000007d2000000000000000d000000226fe0800000006b8581ca0002000003e901000000"
    );
    assert_eq!(fb.video_report(1500.0), None);
    fb.on_rtp(MediaKind::Video, &mk(500, 90000, 5), 1600.0);
    fb.on_rtp(MediaKind::Video, &mk(502, 93000, 6), 1640.0);
    assert_eq!(
        to_hex(&fb.video_report(1700.0).unwrap()),
        "81c90007000003e9000007d255000001000001f600000026000000000000000081ca0002000003e901000000"
    );
    assert_eq!(to_hex(&fb.pli().unwrap()), "81ce0002000003e9000007d2");
    assert_eq!(
        to_hex(&fb.audio_report(2500.0, 100, 4, 400)),
        "81c8000c000003e983aa7e8280000000000000640000000400000190000007d2000000000000000d000000226fe0800000016b8581ca0002000003e901000000"
    );
    assert_eq!(fb.counters.twcc, 1);
    assert_eq!(fb.counters.reports, 3);
    assert_eq!(fb.counters.pli, 1);
}

// --- call-v2 ---------------------------------------------------------------------

const KEY: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const CALL_STATE: &str = r#"{"type":"update","command":"callState","data":{"state":"incall"}}"#;
const CALL_STATE_HEX: &str = "a0190af09eb56eebec1647cd4014008f5544c69ee8a8647fe28675f111d64c20f1b03e73bcdec1b32b65812be486107d1a9bb0395292d030e86f3c124601eb2f447a91622729480dcdf15d4a3357fb4f";

#[test]
fn callv2_encrypt_kat() {
    assert_eq!(callv2::encrypt(CALL_STATE.as_bytes(), &KEY), CALL_STATE_HEX);
    assert_eq!(
        callv2::decrypt(CALL_STATE_HEX, &KEY).unwrap(),
        CALL_STATE.as_bytes()
    );
}

#[test]
fn callv2_frame_parser_kat() {
    let big_json = format!(r#"{{"x":"{}"}}"#, "y".repeat(2500));
    let big = callv2::encrypt(big_json.as_bytes(), &KEY);
    assert_eq!(big.len(), 5024);
    let (p0, p1) = big.split_at(4000);
    let mut p = callv2::FrameParser::new(KEY, true);
    let mut frames = p.push(format!("TOKEN123\n{CALL_STATE_HEX}$ \n").as_bytes());
    frames.extend(p.push(format!("{p1}#77#2#1#$").as_bytes()));
    frames.extend(p.push(format!("{p0}#77#2#0#$zz$").as_bytes()));
    assert_eq!(frames.len(), 4);
    assert_eq!(frames[0], callv2::Frame::Token("TOKEN123".into()));
    assert_eq!(
        frames[1],
        callv2::Frame::Message {
            plain: CALL_STATE.as_bytes().to_vec(),
            raw: CALL_STATE_HEX.into()
        }
    );
    let callv2::Frame::Message { plain, raw } = &frames[2] else {
        panic!("{:?}", frames[2])
    };
    assert_eq!(plain, big_json.as_bytes());
    assert_eq!(raw, &big);
    // node: "error:1C80006B:Provider routines::wrong final block length", raw "zz"
    assert_eq!(
        frames[3],
        callv2::Frame::Error {
            error: callv2::CallV2Error::BlockLength(0),
            raw: "zz".into()
        }
    );
}
