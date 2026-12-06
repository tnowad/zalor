//! Bounds added on top of the JS behaviour: callv2 reassembly limits, noSeq
//! SRTP being unauthenticated, the RTCP report-count cap and the P2P kind.

use zalo_call::callv2::{self, CallV2Error, Frame, FrameParser, FrameParserLimits};
use zalo_call::rtcp::{self, ReportBlock, RtcpError, SenderReport};
use zalo_call::srtp::{self, Unauthenticated};
use zalo_call::zrtp::{self, Packet, Role};

const KEY: [u8; 16] = [9; 16];

/// Hex of a message long enough to split into `parts` frames.
fn split_message(parts: usize, msg_id: u64) -> (Vec<u8>, String, Vec<String>) {
    // 4000 hex = 2000 ciphertext bytes; leave room for the PKCS#7 block.
    let plain: Vec<u8> = (0..2000 * parts - 32)
        .map(|i| b'a' + (i % 26) as u8)
        .collect();
    let hex = callv2::encrypt(&plain, &KEY);
    let frames = callv2::encode_frames(&hex, msg_id);
    assert_eq!(frames.len(), parts);
    (plain, hex, frames)
}

fn limits() -> FrameParserLimits {
    FrameParserLimits::default()
}

// --- callv2 -----------------------------------------------------------------

#[test]
fn default_limits_parse_official_streams() {
    let mut p = FrameParser::new(KEY, true);
    let (plain, hex, frames) = split_message(5, 1_700_000_000_000);
    let small = callv2::encrypt(b"{}", &KEY);
    let mut stream = format!("tok\n{small}$");
    stream.extend(frames.iter().map(String::as_str));
    let out = p.push_at(stream.as_bytes(), 123);
    assert_eq!(
        out,
        [
            Frame::Token("tok".into()),
            Frame::Message {
                plain: b"{}".to_vec(),
                raw: small
            },
            Frame::Message { plain, raw: hex }
        ]
    );
    assert_eq!(p.partial_messages(), 0);
}

#[test]
fn abandoned_messages_are_evicted_oldest_first() {
    let mut p = FrameParser::with_limits(
        KEY,
        false,
        FrameParserLimits {
            max_partial_messages: 3,
            ..limits()
        },
    );
    for id in 0..3 {
        assert!(p.push(format!("00#{id}#2#0#$").as_bytes()).is_empty());
    }
    assert_eq!(p.partial_messages(), 3);
    let out = p.push(b"00#3#2#0#$");
    assert_eq!(
        out,
        [Frame::Dropped {
            msg_id: "0".into(),
            error: CallV2Error::Evicted
        }]
    );
    // Touching message 1 again does not make it younger: it was first.
    let out = p.push(b"00#1#2#0#$00#4#2#0#$");
    assert_eq!(
        out,
        [Frame::Dropped {
            msg_id: "1".into(),
            error: CallV2Error::Evicted
        }]
    );
    assert_eq!(p.partial_messages(), 3);

    // Many abandoned ids: memory stays bounded by the default cap.
    let mut p = FrameParser::new(KEY, false);
    let mut dropped = 0;
    for id in 0..10_000u32 {
        dropped += p.push(format!("00#{id}#2#0#$").as_bytes()).len();
    }
    assert_eq!(p.partial_messages(), limits().max_partial_messages);
    assert_eq!(dropped, 10_000 - limits().max_partial_messages);

    // A message evicted mid-way is lost, but the parser keeps working.
    let mut p = FrameParser::with_limits(
        KEY,
        false,
        FrameParserLimits {
            max_partial_messages: 1,
            ..limits()
        },
    );
    let (plain, hex, frames) = split_message(2, 77);
    p.push(frames[0].as_bytes());
    let out = p.push(b"00#9#2#0#$");
    assert!(matches!(&out[..], [Frame::Dropped { msg_id, .. }] if msg_id == "77"));
    p.push(frames[1].as_bytes());
    // Part 1 of 77 now starts a fresh partial (evicting 9); part 0 completes it.
    let out = p.push(frames[0].as_bytes());
    assert_eq!(out, [Frame::Message { plain, raw: hex }]);
}

#[test]
fn rejects_zero_total_bad_index_and_huge_totals() {
    let mut p = FrameParser::with_limits(
        KEY,
        false,
        FrameParserLimits {
            max_parts: 8,
            ..limits()
        },
    );
    let err = |out: Vec<Frame>| match &out[..] {
        [Frame::Error { error, .. }] => error.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(err(p.push(b"00#1#0#0#$")), CallV2Error::ZeroTotal);
    assert_eq!(
        err(p.push(b"00#1#2#2#$")),
        CallV2Error::PartIndexOutOfRange { index: 2, total: 2 }
    );
    // 2^32 - 1: ignored by the JS array, an error here.
    assert_eq!(
        err(p.push(b"00#1#2#4294967295#$")),
        CallV2Error::PartIndexOutOfRange {
            index: 4_294_967_295,
            total: 2
        }
    );
    assert_eq!(
        err(p.push(b"00#1#9#0#$")),
        CallV2Error::TooManyParts { total: 9, max: 8 }
    );
    assert_eq!(
        err(p.push(b"00#1#99999999999999999999999#0#$")),
        CallV2Error::TooManyParts {
            total: u64::MAX,
            max: 8
        }
    );
    // None of these left a partial message behind.
    assert_eq!(p.partial_messages(), 0);
    // The default allows 1024 parts.
    let mut p = FrameParser::new(KEY, false);
    assert!(p.push(b"00#1#1024#1023#$").is_empty());
    assert!(matches!(
        &p.push(b"00#2#1025#0#$")[..],
        [Frame::Error {
            error: CallV2Error::TooManyParts { .. },
            ..
        }]
    ));
}

#[test]
fn total_mismatch_drops_the_message() {
    let mut p = FrameParser::new(KEY, false);
    assert!(p.push(b"00#5#3#0#$").is_empty());
    let out = p.push(b"00#5#2#1#$");
    let e = CallV2Error::TotalMismatch {
        expected: 3,
        got: 2,
    };
    assert_eq!(
        out,
        [
            Frame::Dropped {
                msg_id: "5".into(),
                error: e.clone()
            },
            Frame::Error {
                error: e,
                raw: "00#5#2#1#".into()
            }
        ]
    );
    assert_eq!(p.partial_messages(), 0);
}

#[test]
fn message_byte_cap() {
    let mut p = FrameParser::with_limits(
        KEY,
        false,
        FrameParserLimits {
            max_message_bytes: 10,
            ..limits()
        },
    );
    assert!(p.push(b"0123456789#1#3#0#$").is_empty());
    // Re-sending the same index replaces it and does not double count.
    assert!(p.push(b"0123456789#1#3#0#$").is_empty());
    let out = p.push(b"0#1#3#1#$");
    assert!(matches!(
        &out[..],
        [
            Frame::Dropped { msg_id, error: CallV2Error::MessageTooLarge { max: 10 } },
            Frame::Error { error: CallV2Error::MessageTooLarge { max: 10 }, .. }
        ] if msg_id == "1"
    ));
    assert_eq!(p.partial_messages(), 0);
}

#[test]
fn age_based_eviction_uses_the_given_clock() {
    let mut p = FrameParser::with_limits(
        KEY,
        false,
        FrameParserLimits {
            max_partial_age_ms: Some(1000),
            ..limits()
        },
    );
    assert!(p.push_at(b"00#1#2#0#$", 10_000).is_empty());
    assert!(p.push_at(b"00#2#2#0#$", 10_500).is_empty());
    // Exactly at the limit is kept; a later part does not refresh the age.
    assert!(p.push_at(b"00#1#2#0#$", 11_000).is_empty());
    assert!(p.expire(11_000).is_empty());
    assert_eq!(
        p.expire(11_001),
        [Frame::Dropped {
            msg_id: "1".into(),
            error: CallV2Error::Expired
        }]
    );
    // `push` never expires anything by itself.
    assert!(p.push(b"").is_empty());
    assert_eq!(p.partial_messages(), 1);
    let out = p.push_at(b"00#3#2#0#$", 20_000);
    assert_eq!(
        out,
        [Frame::Dropped {
            msg_id: "2".into(),
            error: CallV2Error::Expired
        }]
    );
    assert_eq!(p.partial_messages(), 1);

    // A complete message split over pushes within the age still arrives
    // (message 3, started at 20 000, expires on the way).
    let (plain, hex, frames) = split_message(2, 5);
    assert!(p.push_at(frames[0].as_bytes(), 20_100).is_empty());
    assert_eq!(
        p.push_at(frames[1].as_bytes(), 21_100),
        [
            Frame::Dropped {
                msg_id: "3".into(),
                error: CallV2Error::Expired
            },
            Frame::Message { plain, raw: hex }
        ]
    );

    // Disabled: nothing expires.
    let mut p = FrameParser::with_limits(
        KEY,
        false,
        FrameParserLimits {
            max_partial_age_ms: None,
            ..limits()
        },
    );
    p.push_at(b"00#1#2#0#$", 0);
    assert!(p.expire(u64::MAX).is_empty());
    assert_eq!(p.partial_messages(), 1);
}

#[test]
fn over_long_frames_are_discarded_and_the_stream_resyncs() {
    let mut p = FrameParser::with_limits(
        KEY,
        false,
        FrameParserLimits {
            max_frame_bytes: 100,
            ..limits()
        },
    );
    let good = callv2::encrypt(b"ok", &KEY);
    // Terminated but too long.
    let out = p.push(format!("{}${good}$", "a".repeat(101)).as_bytes());
    assert_eq!(out.len(), 2);
    assert!(matches!(
        &out[0],
        Frame::Error { error: CallV2Error::FrameTooLong { max: 100 }, raw } if raw.len() == 80
    ));
    assert!(matches!(&out[1], Frame::Message { plain, .. } if plain == b"ok"));
    // Never terminated: the buffer is dropped once over the limit, one error
    // is reported, and everything up to the next `$` is discarded.
    let out = p.push(&[b'f'; 150]);
    assert!(matches!(
        &out[..],
        [Frame::Error {
            error: CallV2Error::FrameTooLong { .. },
            ..
        }]
    ));
    assert!(p.push(&[b'f'; 150]).is_empty());
    let out = p.push(format!("fff${good}$").as_bytes());
    assert!(matches!(&out[..], [Frame::Message { plain, .. }] if plain == b"ok"));

    // A token line that never ends is given up on too.
    let mut p = FrameParser::with_limits(
        KEY,
        true,
        FrameParserLimits {
            max_frame_bytes: 100,
            ..limits()
        },
    );
    let out = p.push(&[b'x'; 150]);
    assert!(matches!(
        &out[..],
        [Frame::Error {
            error: CallV2Error::FrameTooLong { .. },
            ..
        }]
    ));
    let out = p.push(format!("\n${good}$").as_bytes());
    assert!(matches!(&out[..], [Frame::Message { plain, .. }] if plain == b"ok"));
}

// --- srtp noSeq -------------------------------------------------------------

#[test]
fn no_seq_is_unauthenticated_and_says_so() {
    let keys = srtp::session_keys(b"0123456789abcdefghijklmnopqrst").unwrap();
    let other = srtp::session_keys(&[1; 30]).unwrap();
    let hdr = [0x80, 112, 0, 7, 0, 0, 0, 1, 0, 0, 0, 2];
    let pkt = srtp::protect_rtp(&hdr, b"opus", &keys, 7, 2, 0, true).unwrap();
    assert_eq!(pkt.len(), hdr.len() + 4, "no tag on the wire");
    let got: Unauthenticated<srtp::Unprotected> = srtp::unprotect_rtp_no_seq(&pkt, &keys).unwrap();
    assert_eq!(got.unverified().payload, b"opus");

    // Wrong key and flipped bits still "decrypt": there is nothing to check.
    assert_ne!(
        srtp::unprotect_rtp_no_seq(&pkt, &other)
            .unwrap()
            .into_unverified()
            .payload,
        b"opus"
    );
    let mut flipped = pkt.clone();
    flipped[12] ^= 0x20;
    assert_eq!(
        srtp::unprotect_rtp_no_seq(&flipped, &keys)
            .unwrap()
            .into_unverified()
            .payload,
        b"Opus",
        "a bit flip in the ciphertext flips the plaintext"
    );
    // ...while the tag-checked path rejects noSeq packets outright.
    assert!(srtp::unprotect_rtp(&pkt, &keys, 0).is_none());

    // Length and version checks.
    assert!(
        srtp::unprotect_rtp_no_seq(&hdr, &keys).is_none(),
        "empty payload"
    );
    assert!(srtp::unprotect_rtp_no_seq(&hdr[..11], &keys).is_none());
    let mut v1 = pkt.clone();
    v1[0] = 0x40;
    assert!(srtp::unprotect_rtp_no_seq(&v1, &keys).is_none());
    let mut v0 = pkt;
    v0[0] = 0x00;
    assert!(srtp::unprotect_rtp_no_seq(&v0, &keys).is_none());
}

// --- rtcp -------------------------------------------------------------------

#[test]
fn report_block_count_is_capped_at_31() {
    let blocks = vec![ReportBlock::default(); rtcp::MAX_REPORT_BLOCKS];
    let sr = SenderReport {
        ssrc: 1,
        now_ms: 0.0,
        rtp_ts: 0,
        packets: 0,
        octets: 0,
        blocks,
    };
    let b = sr.build().unwrap();
    assert_eq!(b[0], 0x9f, "V=2, P=0, RC=31");
    assert_eq!(b.len(), 28 + 24 * 31);
    let rr = rtcp::build_rr(1, &sr.blocks).unwrap();
    assert_eq!(rr[0], 0x9f);

    let blocks = vec![ReportBlock::default(); 32];
    // The JS wrote 0x80 | 32 = 0xa0: the padding bit, with RC 0.
    assert_eq!(
        rtcp::build_rr(1, &blocks),
        Err(RtcpError::TooManyBlocks(32))
    );
    let sr = SenderReport { blocks, ..sr };
    assert_eq!(sr.build(), Err(RtcpError::TooManyBlocks(32)));
    assert_eq!(rtcp::build_rr(1, &[]).unwrap()[0], 0x80);
}

// --- zrtp P2P ---------------------------------------------------------------

#[test]
fn p2p_kind_is_byte_seven_alone() {
    let mut pkt = zrtp::build_p2p_signal(Role::Caller, 9, 2, 1);
    let Some(Packet::P2p { kind, cmd, .. }) = zrtp::unwrap_packet(&pkt) else {
        panic!()
    };
    assert_eq!((kind, cmd), (zrtp::p2p_kind::SIGNAL, 5));
    // A peer setting the reserved byte 8 changes the JS `cmd`, not the kind.
    pkt[8] = 0x01;
    let Some(Packet::P2p { kind, cmd, .. }) = zrtp::unwrap_packet(&pkt) else {
        panic!()
    };
    assert_eq!((kind, cmd), (zrtp::p2p_kind::SIGNAL, 0x0105));
}
