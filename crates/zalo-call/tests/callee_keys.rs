//! The callee's side of an incoming 1-1 call: the caller (the phone) protects
//! its media with the native engine's derivation (`srtp-aes.js`:
//! `sessionKeys(masterFromSessId(sessId))`, SSRC = the caller's media UID),
//! and our `RelaySession` as the callee must authenticate and decrypt it.
//!
//! The vectors below were produced by running the engine's own
//! `native-engine/srtp-aes.js` and `rtp.js` (zcall, read-only) with node over
//! synthetic 152-character session ids (the length of the 2026-09-30 capture)
//! and caller media UID 123456789. The plaintexts are the strings next to them.

use std::net::SocketAddr;
use std::time::Instant;

use serde_json::{Value, json};
use zalo_call::call::{CallConfig, CallEngine, MediaCommand, MediaParams, Output};
use zalo_call::relay::{KeySource, RelayConfig, RelayEvent, RelaySession, Transmit};
use zalo_call::signal::{CallKind, RelayServer, VoipControl};
use zalo_call::srtp;
use zalo_call::zrtp::{self, ControlHeader, Packet, Role, command, msg_type};

const CALL_ID: u32 = 1_834_000_001;
const CALLER_UID: u32 = 123_456_789;
const CALLEE_UID: u32 = 444_555_666;
const RELAY: &str = "203.0.113.7:4200";

/// `request.session`.
const SESSION: &str = "QlkW5vPn0Xq8CT41uUduhWwTc9XIsJicXHAllzRwaO5vFFxzx+i3qo47g96wJv5djnsZu+uTtF8noGwPZW51qMe9c0jyugoxFBgP+IRUXDjEjv8b2EAYBwE9z2Mzfhohh5+Zs8DeMa3iG+l2I8TgvUQX";
/// Another session id (`request.params.sessId` / `zrtc_config.srtpKey` in
/// the scenarios where it differs).
const OTHER: &str = "gW43Qd3BSkh+TqRpjRjGvVXbm56ssCx9b1N0acPbacdEnXS4LbQl3PyjfIHpBlPh/WXh9rZQQqCPGPyxPowJ6MYsBQZgQuImDWogZ1vRhQkymofmjwstx4zrLz+hK04xqsrdDtdGV9ssXCaodkfzYZAk";

const AUDIO_PLAIN: &[u8] = b"opus frame from the phone";
/// Audio seq 4660, ts 320000, ROC 0, keyed with [`SESSION`].
const A_SESSION: &str = "907012340004e200075bcd15bede0001510007009a3d7e409de8d1bc602d53951bd2cf36d4548168081746e42749b73dc9fe8f05e2e0f0";
/// Audio seq 4661, ts 320320, ROC 0, keyed with [`OTHER`].
const A_OTHER: &str = "907012350004e340075bcd15bede00015100070053b7f2ccf6cecddb0a4fe9e2bda876a7d8c82a1a568fb842004c75712864b3fac9d95f";
const VIDEO_PLAIN: &[u8] = b"h264 nal from the phone";
/// Video (PT 98) seq 1000, ts 90000, ROC 0, keyed with [`SESSION`].
const V_SESSION: &str = "906203e800015f90075bcd15bede000151000700b172c91b08f4025c8b180bd4cc7ad2bf3127ce7f948cafaad880a6a7f1af8091eb";
const ROC_PLAIN: &[u8] = b"after a wrap";
/// Audio seq 5, ROC 1 (the phone's stream already wrapped), [`SESSION`].
const A_ROC1: &str =
    "9070000500050910075bcd15bede00015100070026d36183caae72db056d26c871ce5648694279b10852";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn relay_addr() -> SocketAddr {
    RELAY.parse().unwrap()
}

fn relay_server() -> RelayServer {
    RelayServer {
        rtp_addr: RELAY.into(),
        rtcp_addr: RELAY.into(),
        ..RelayServer::default()
    }
}

fn callee_params(alt: &[&str], zrtc_config: Value) -> MediaParams {
    MediaParams {
        role: Role::Callee,
        call_id: CALL_ID,
        kind: CallKind::Video,
        local_uid: CALLEE_UID,
        peer_uid: CALLER_UID,
        sess_id: SESSION.into(),
        alt_sess_ids: alt.iter().map(|s| (*s).to_owned()).collect(),
        servers: vec![relay_server()],
        zrtc_config,
        peer_p2p: vec![],
        muted: false,
    }
}

/// The relay's answer to the callee's `InitZRTP` (cmd 12).
fn init_reply(cmd: u16, token: u32) -> Vec<u8> {
    let mut b = ControlHeader {
        msg_type: msg_type::SERVER_REPLY,
        ..ControlHeader::new(cmd)
    }
    .build()
    .to_vec();
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&CALL_ID.to_le_bytes());
    b.extend_from_slice(&token.to_le_bytes());
    let public = "198.51.100.9|40000";
    b.extend_from_slice(&u16::try_from(public.len()).unwrap().to_le_bytes());
    b.extend_from_slice(public.as_bytes());
    b
}

fn events(s: &mut RelaySession) -> Vec<RelayEvent> {
    std::iter::from_fn(|| s.poll_event()).collect()
}

fn transmits(s: &mut RelaySession) -> Vec<Transmit> {
    std::iter::from_fn(|| s.poll_transmit()).collect()
}

/// A callee session that answered: `InitZRTP` to the caller's relay, its
/// reply, then `start(None)` (the callee keeps the caller's relay).
fn started_callee(params: &MediaParams, t0: Instant) -> RelaySession {
    started(params, command::INIT_CALL_CALLEE, CALLEE_UID, t0)
}

fn started(params: &MediaParams, cmd: u16, uid: u32, t0: Instant) -> RelaySession {
    let mut s = RelaySession::new(params, RelayConfig::default(), 100, 7).unwrap();
    s.prepare(t0);
    let tx = transmits(&mut s);
    let Some(Packet::Control(cp)) = zrtp::unwrap_packet(&tx[0].data) else {
        panic!("InitZRTP expected")
    };
    assert_eq!(cp.header.cmd, cmd);
    assert_eq!(cp.header.uid, uid, "the header carries our media uid");
    s.handle_datagram(relay_addr(), &init_reply(cmd, 0xabcd), t0);
    s.handle_timeout(t0 + RelayConfig::default().init_wait);
    assert!(
        events(&mut s)
            .iter()
            .any(|e| matches!(e, RelayEvent::Prepared(Some(_))))
    );
    s.start(None, t0);
    assert!(s.is_started());
    transmits(&mut s);
    s
}

/// Relay to client: `MsgType` | RTP, no token.
fn down(kind: u8, rtp_hex: &str) -> Vec<u8> {
    let mut b = vec![kind];
    b.extend_from_slice(&hex(rtp_hex));
    b
}

fn audio_payloads(ev: &[RelayEvent]) -> Vec<(u32, Vec<u8>)> {
    ev.iter()
        .filter_map(|e| match e {
            RelayEvent::Audio(a) => Some((a.ssrc, a.payload.clone())),
            _ => None,
        })
        .collect()
}

/// What we send: `MsgType 3 | token | SRTP`; decrypt it as the phone would,
/// with the keys of `sess`, and check the SSRC is our media uid.
fn reads_our_audio(s: &mut RelaySession, sess: &str, ssrc: u32) -> bool {
    s.send_audio(b"our opus").unwrap();
    let tx = transmits(s);
    let up = tx
        .iter()
        .find(|t| t.data[0] == msg_type::AUDIO_RTP)
        .expect("an audio packet");
    assert_eq!(
        u32::from_le_bytes(up.data[1..5].try_into().unwrap()),
        0xabcd
    );
    let keys = srtp::session_keys(srtp::master_from_sess_id(sess.as_bytes()).unwrap()).unwrap();
    let Some(u) = srtp::unprotect_rtp(&up.data[5..], &keys, 0) else {
        return false;
    };
    assert_eq!(u.ssrc, ssrc);
    assert_eq!(u.payload, b"our opus");
    true
}

fn phone_reads_our_audio(s: &mut RelaySession, sess: &str) -> bool {
    reads_our_audio(s, sess, CALLEE_UID)
}

#[test]
fn callee_decrypts_the_engine_callers_audio_and_video() {
    let t0 = Instant::now();
    let mut s = started_callee(&callee_params(&[], json!({"srtpMode": 1})), t0);
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_SESSION), t0);
    s.handle_datagram(relay_addr(), &down(msg_type::VIDEO_DOWN, V_SESSION), t0);
    let ev = events(&mut s);
    assert_eq!(audio_payloads(&ev), [(CALLER_UID, AUDIO_PLAIN.to_vec())]);
    let video: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            RelayEvent::Video(v) => Some((v.ssrc, v.pt, v.payload.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(video, [(CALLER_UID, 98, VIDEO_PLAIN.to_vec())]);
    let st = s.stats();
    assert_eq!(
        (st.rx, st.rx_bad, st.video_rx, st.video_rx_bad),
        (1, 0, 1, 0)
    );
    assert_eq!(s.key_source(), KeySource::Session);
    assert!(phone_reads_our_audio(&mut s, SESSION));
}

#[test]
fn callee_switches_to_params_sess_id_when_the_caller_keyed_with_it() {
    let t0 = Instant::now();
    let mut s = started_callee(&callee_params(&[OTHER], Value::Null), t0);
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_OTHER), t0);
    assert_eq!(
        audio_payloads(&events(&mut s)),
        [(CALLER_UID, AUDIO_PLAIN.to_vec())]
    );
    assert_eq!(s.key_source(), KeySource::AltSession(0));
    let st = s.stats();
    assert_eq!((st.rx, st.rx_bad, st.rx_rescued), (1, 0, 1));
    // Both ways: what we send is now keyed like the phone's.
    assert!(phone_reads_our_audio(&mut s, OTHER));
}

/// The official rule: a non-empty `srtpKey` is the key from the first packet,
/// for sending too, before anything arrives.
#[test]
fn callee_sends_with_srtp_key_from_the_first_packet() {
    let t0 = Instant::now();
    let mut s = started_callee(&callee_params(&[], json!({"srtpKey": OTHER})), t0);
    assert_eq!(s.key_source(), KeySource::SrtpKey);
    assert!(phone_reads_our_audio(&mut s, OTHER));
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_OTHER), t0);
    assert_eq!(audio_payloads(&events(&mut s)).len(), 1);
    assert_eq!(s.key_source(), KeySource::SrtpKey);
    assert_eq!(s.stats().rx_rescued, 0);
}

#[test]
fn callee_falls_back_to_the_session_when_srtp_key_is_empty() {
    let t0 = Instant::now();
    for cfg in [json!({"srtpKey": ""}), json!({"srtpMode": 1})] {
        let mut s = started_callee(&callee_params(&[], cfg), t0);
        assert_eq!(s.key_source(), KeySource::Session);
        assert!(phone_reads_our_audio(&mut s, SESSION));
    }
}

/// A peer that keyed with the session despite an `srtpKey` still gets through
/// (the ring's fallback), and then both ways follow it.
#[test]
fn callee_falls_back_to_the_session_when_the_peer_used_it() {
    let t0 = Instant::now();
    let mut s = started_callee(&callee_params(&[], json!({"srtpKey": OTHER})), t0);
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_SESSION), t0);
    assert_eq!(audio_payloads(&events(&mut s)).len(), 1);
    assert_eq!(s.key_source(), KeySource::Session);
    assert!(phone_reads_our_audio(&mut s, SESSION));
}

fn caller_params(zrtc_config: Value) -> MediaParams {
    MediaParams {
        role: Role::Caller,
        local_uid: CALLER_UID,
        peer_uid: CALLEE_UID,
        alt_sess_ids: vec![],
        zrtc_config,
        ..callee_params(&[], Value::Null)
    }
}

#[test]
fn caller_sends_with_srtp_key_when_the_401_answer_has_one() {
    let t0 = Instant::now();
    let p = caller_params(json!({"srtpMode": 1, "srtpKey": OTHER}));
    let mut s = started(&p, command::INIT_CALL_CALLER, CALLER_UID, t0);
    assert_eq!(s.key_source(), KeySource::SrtpKey);
    assert!(reads_our_audio(&mut s, OTHER, CALLER_UID));
}

#[test]
fn caller_uses_the_session_without_srtp_key() {
    let t0 = Instant::now();
    let p = caller_params(json!({"srtpMode": 1}));
    let mut s = started(&p, command::INIT_CALL_CALLER, CALLER_UID, t0);
    assert_eq!(s.key_source(), KeySource::Session);
    assert!(reads_our_audio(&mut s, SESSION, CALLER_UID));
}

#[test]
fn a_verified_key_is_not_given_up_for_a_stray_packet() {
    let t0 = Instant::now();
    let mut s = started_callee(&callee_params(&[OTHER], Value::Null), t0);
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_SESSION), t0);
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_OTHER), t0);
    assert_eq!(audio_payloads(&events(&mut s)).len(), 2);
    assert_eq!(s.key_source(), KeySource::Session);
    assert!(phone_reads_our_audio(&mut s, SESSION));
}

#[test]
fn first_packet_after_a_wrap_uses_the_fallback_roc() {
    let t0 = Instant::now();
    let mut s = started_callee(&callee_params(&[], Value::Null), t0);
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_ROC1), t0);
    let ev = events(&mut s);
    let got: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            RelayEvent::Audio(a) => Some((a.index, a.payload.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(got, [((1 << 16) | 5, ROC_PLAIN.to_vec())]);
    assert_eq!(s.stats().rx_rescued, 1);
}

#[test]
fn bad_duplicate_and_unknown_packets_are_counted_apart() {
    let t0 = Instant::now();
    let mut s = started_callee(&callee_params(&[], Value::Null), t0);
    // Keyed with a session we do not know: authentication fails.
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_OTHER), t0);
    // Too short for a tag.
    s.handle_datagram(
        relay_addr(),
        &down(msg_type::AUDIO_RTP_DOWN, "8070000100000000075bcd150102"),
        t0,
    );
    // Our own SSRC with a broken tag.
    let mut own = hex(A_SESSION);
    own[8..12].copy_from_slice(&CALLEE_UID.to_be_bytes());
    let mut d = vec![msg_type::VIDEO_DOWN];
    d.extend_from_slice(&own);
    s.handle_datagram(relay_addr(), &d, t0);
    // Good, then the same again.
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_SESSION), t0);
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_SESSION), t0);
    // A MsgType nobody uses, and a datagram from elsewhere.
    s.handle_datagram(relay_addr(), &[0x42, 1, 2, 3], t0);
    s.handle_datagram(
        "198.51.100.1:5000".parse().unwrap(),
        &down(4, A_SESSION),
        t0,
    );
    let st = s.stats();
    assert_eq!((st.rx, st.rx_bad, st.video_rx_bad), (1, 2, 1));
    assert_eq!(st.rx_not_rtp, 1);
    assert_eq!(st.rx_foreign_ssrc, 1, "only the packet with our SSRC");
    assert_eq!((st.rx_dup, st.rx_other, st.rx_foreign_addr), (1, 1, 1));
    assert_eq!(s.key_source(), KeySource::Session);
}

/// The engine end to end: a `request` control whose `params.sessId` differs
/// from `session` gives the media session both, and the local / peer media
/// uids are `uidTo` / `uidFrom`.
#[test]
fn request_control_hands_both_session_ids_to_the_media_session() {
    let t0 = Instant::now();
    let params = json!({
        "Dname": "Caller",
        "avatar": "",
        "sessId": OTHER,
        "zrtc_config": {"srtpMode": 1},
        "extendData": "{\"callType\":1}\n",
    });
    let data = json!({
        "callId": CALL_ID,
        "uidN": "1234567890123456789",
        "uidFrom": CALLER_UID,
        "uidTo": CALLEE_UID,
        "session": SESSION,
        "rtpAddress": RELAY,
        "rtcpAddress": RELAY,
        "params": params.to_string(),
    });
    let control = VoipControl::parse("request", &data).unwrap();
    let mut e = CallEngine::new(CallConfig::default());
    e.on_control(control, 1_765_000_000_000, t0);
    e.answer(t0).unwrap();
    let out: Vec<Output> = std::iter::from_fn(|| e.poll_output()).collect();
    let p = out
        .iter()
        .find_map(|o| match o {
            Output::Media(MediaCommand::Negotiate(p)) => Some(p.clone()),
            _ => None,
        })
        .expect("Negotiate");
    assert_eq!((p.local_uid, p.peer_uid), (CALLEE_UID, CALLER_UID));
    assert_eq!(p.sess_id, SESSION);
    assert_eq!(p.alt_sess_ids, [OTHER]);
    assert_eq!(p.servers, [relay_server()]);

    // ... and the session picks the right one from the phone's first packet.
    let mut s = started_callee(&p, t0);
    s.handle_datagram(relay_addr(), &down(msg_type::AUDIO_RTP_DOWN, A_OTHER), t0);
    assert_eq!(audio_payloads(&events(&mut s)).len(), 1);
    assert!(phone_reads_our_audio(&mut s, OTHER));
}
