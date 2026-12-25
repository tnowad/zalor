//! The call state machine (`zalo_call::call`) and the relay media session
//! (`zalo_call::relay`), driven without sockets or real time.

// Scenario tests read best as one long story each.
#![allow(clippy::too_many_lines, clippy::similar_names)]

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zalo_call::call::{
    CallConfig, CallEngine, CallError, CallEvent, CallIo, EndReason, MediaCommand, MediaEvent,
    MediaParams, Output, Peer, Phase, PreparedRelay, call_id_from_random,
};
use zalo_call::relay::{RelayConfig, RelayEvent, RelaySession, Transmit};
use zalo_call::signal::{
    AnswerStatus, CODEC_OPUS, CallControl, CallKind, EndStatus, ExtendData, IncomingCall,
    OutgoingSignal, PeerEnd, PeerMedia, RelayServer, SignalCommand, Toggle, VoipControl,
};
use zalo_call::zrtp::{self, ControlBody, ControlHeader, Packet, Role, command, msg_type};

const CALL_ID: u32 = 1_834_000_001;
const PEER: &str = "1234567890123456789";
const ME: &str = "9876543210987654321";
const SESS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCD";
const CALLER_UID: u32 = 111_222_333;
const CALLEE_UID: u32 = 444_555_666;
const NOW_MS: i64 = 1_765_000_000_000;

fn relay_server(port: u16) -> RelayServer {
    RelayServer {
        rtp_addr: format!("203.0.113.7:{port}"),
        rtcp_addr: format!("203.0.113.7:{port}"),
        ..RelayServer::default()
    }
}

fn drain(e: &mut CallEngine) -> Vec<Output> {
    std::iter::from_fn(|| e.poll_output()).collect()
}

fn signals(out: &[Output]) -> Vec<&OutgoingSignal> {
    out.iter()
        .filter_map(|o| match o {
            Output::Signal(s) => Some(s),
            _ => None,
        })
        .collect()
}

fn media(out: &[Output]) -> Vec<&MediaCommand> {
    out.iter()
        .filter_map(|o| match o {
            Output::Media(m) => Some(m),
            _ => None,
        })
        .collect()
}

fn ended(out: &[Output]) -> Option<(EndReason, u32)> {
    out.iter().find_map(|o| match o {
        Output::Event(CallEvent::Ended {
            reason, duration_s, ..
        }) => Some((reason.clone(), *duration_s)),
        _ => None,
    })
}

fn log_status(out: &[Output]) -> Option<EndStatus> {
    signals(out).into_iter().find_map(|s| match s {
        OutgoingSignal::LogEndCall { status, .. } => Some(*status),
        _ => None,
    })
}

fn ctl(control: CallControl) -> VoipControl {
    VoipControl {
        ts_ms: Some(NOW_MS),
        control,
    }
}

fn response_401() -> Value {
    json!({
        "status": 0,
        "servers": [relay_server(4200).to_server_entry(), relay_server(4201).to_server_entry()],
        "sessId": SESS,
        "fromId": CALLER_UID,
        "toId": CALLEE_UID,
        "zrtc_config": {"srtpMode": 1},
    })
}

fn peer() -> Peer {
    Peer {
        id: PEER.into(),
        name: "Peer".into(),
    }
}

/// An outgoing call up to "ringing".
fn ringing(t0: Instant) -> CallEngine {
    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Voice, CALL_ID, t0).unwrap();
    e.on_response(SignalCommand::RequestCall, &response_401(), t0);
    e.on_relay_prepared(
        Some(PreparedRelay {
            server: relay_server(4200),
            public_addr: Some("198.51.100.9|50000".into()),
        }),
        t0,
    );
    e.on_control(
        ctl(CallControl::RingRing {
            call_id: Some(CALL_ID),
        }),
        NOW_MS,
        t0,
    );
    drain(&mut e);
    e
}

#[test]
fn call_ids_fit_a_signed_int() {
    for r in [0, 1, u32::MAX, 0x7fff_ffff, 1_147_483_646] {
        let id = call_id_from_random(r);
        assert!((1_000_000_000..0x7fff_ffff).contains(&id), "{id}");
    }
}

#[test]
fn outgoing_call_answered_and_hung_up() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Voice, CALL_ID, t0).unwrap();
    assert_eq!(e.dial(peer(), CallKind::Voice, 1, t0), Err(CallError::Busy));
    let out = drain(&mut e);
    assert_eq!(
        signals(&out),
        [&OutgoingSignal::RequestCall {
            callee_id: PEER.into(),
            call_id: CALL_ID,
            codec: "[]\n".into(),
            kind: CallKind::Voice,
        }]
    );
    assert_eq!(e.phase(), Some(Phase::Calling));
    assert_eq!(e.poll_timeout(), Some(t0 + Duration::from_secs(15)));

    // 401: negotiate media with both servers, then probe them.
    e.on_response(SignalCommand::RequestCall, &response_401(), t0);
    let out = drain(&mut e);
    let m = media(&out);
    let MediaCommand::Negotiate(p) = m[0] else {
        panic!("{m:?}")
    };
    assert_eq!(p.role, Role::Caller);
    assert_eq!(p.servers.len(), 2);
    assert_eq!((p.local_uid, p.peer_uid), (CALLER_UID, CALLEE_UID));
    assert_eq!(p.sess_id, SESS);
    assert_eq!(m[1], &MediaCommand::Prepare);

    // InitZRTP done: 416 with our relay and extendData.
    e.on_relay_prepared(
        Some(PreparedRelay {
            server: relay_server(4200),
            public_addr: Some("198.51.100.9|50000".into()),
        }),
        t0,
    );
    let out = drain(&mut e);
    let OutgoingSignal::Request {
        rtp_address,
        codec,
        session,
        extend_data,
        ..
    } = signals(&out)[0]
    else {
        panic!()
    };
    assert_eq!(rtp_address, "203.0.113.7:4200");
    assert_eq!(codec, CODEC_OPUS);
    assert_eq!(session, SESS);
    let ext = ExtendData::parse(Some(&Value::String(extend_data.clone().unwrap())));
    assert_eq!(ext.p2p[0].port, 50_000);
    assert_eq!(ext.server_addr, [relay_server(4200)]);

    // ring_ring: ringing, 45 s timer.
    let t1 = t0 + Duration::from_secs(2);
    e.on_control(
        ctl(CallControl::RingRing {
            call_id: Some(CALL_ID),
        }),
        NOW_MS,
        t1,
    );
    assert_eq!(e.phase(), Some(Phase::Ringing));
    assert_eq!(e.poll_timeout(), Some(t1 + Duration::from_secs(45)));
    drain(&mut e);

    // A control for another call changes nothing.
    e.on_control(
        ctl(CallControl::Answer {
            call_id: Some(CALL_ID + 1),
            status: AnswerStatus::Accept,
            rtp_ser_ip: None,
        }),
        NOW_MS,
        t1,
    );
    assert!(drain(&mut e).is_empty());

    // answer: start on the callee's relay, 408.
    e.on_control(
        ctl(CallControl::Answer {
            call_id: Some(CALL_ID),
            status: AnswerStatus::Accept,
            rtp_ser_ip: Some("203.0.113.7:4201".into()),
        }),
        NOW_MS,
        t1,
    );
    let out = drain(&mut e);
    assert_eq!(
        media(&out),
        [&MediaCommand::Start {
            rtp_ser_ip: Some("203.0.113.7:4201".into())
        }]
    );
    assert_eq!(
        signals(&out),
        [&OutgoingSignal::AnswerAck {
            callee_id: PEER.into(),
            call_id: CALL_ID
        }]
    );
    assert_eq!(e.phase(), Some(Phase::Connected));
    assert_eq!(e.poll_timeout(), None);

    // mute: media + conf.
    e.set_muted(true);
    let out = drain(&mut e);
    assert_eq!(media(&out), [&MediaCommand::Mute(true)]);
    assert!(matches!(
        signals(&out)[0],
        OutgoingSignal::Conf {
            cam_on: Toggle::Keep,
            mic_muted: Toggle::Set(true),
            ..
        }
    ));

    // peer camera toggle reaches the UI.
    e.on_control(
        ctl(CallControl::PeerMedia {
            call_id: Some(CALL_ID),
            change: PeerMedia::Mic { muted: true },
        }),
        NOW_MS,
        t1,
    );
    assert!(matches!(
        drain(&mut e)[..],
        [Output::Event(CallEvent::PeerMedia {
            change: PeerMedia::Mic { muted: true },
            ..
        })]
    ));

    // hang up after 30.4 s: 409, Stop, 406 status 50, 30 s.
    e.set_media_stats(1500, 1520);
    e.hangup(t1 + Duration::from_millis(30_400)).unwrap();
    let out = drain(&mut e);
    let s = signals(&out);
    assert_eq!(
        s[0],
        &OutgoingSignal::EndCall {
            to_id: PEER.into(),
            call_id: CALL_ID
        }
    );
    let OutgoingSignal::LogEndCall {
        status,
        duration_s,
        caller,
        log_data,
        ..
    } = s[1]
    else {
        panic!()
    };
    assert_eq!(
        (*status, *duration_s, *caller),
        (EndStatus::Connected, 30, true)
    );
    assert!(log_data.contains("\"RxTotalPkt\":1500"));
    assert_eq!(media(&out), [&MediaCommand::Stop]);
    assert_eq!(ended(&out), Some((EndReason::Local, 30)));
    assert_eq!(e.phase(), None);
    assert_eq!(e.hangup(t1), Err(CallError::NoCall));
}

/// Video: the caller says its camera state on connecting and again 2 s later; toggles go out at
/// once when connected; an incoming video call answered without the camera says so after 402,
/// not before.
#[test]
fn video_camera_state() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Video, CALL_ID, t0).unwrap();
    e.on_response(SignalCommand::RequestCall, &response_401(), t0);
    e.on_relay_prepared(
        Some(PreparedRelay {
            server: relay_server(4200),
            public_addr: None,
        }),
        t0,
    );
    drain(&mut e);
    e.on_control(
        ctl(CallControl::Answer {
            call_id: Some(CALL_ID),
            status: AnswerStatus::Accept,
            rtp_ser_ip: None,
        }),
        NOW_MS,
        t0,
    );
    let cam = |out: &[Output]| -> Vec<Toggle> {
        signals(out)
            .into_iter()
            .filter_map(|s| match s {
                OutgoingSignal::Conf { cam_on, .. } => Some(*cam_on),
                _ => None,
            })
            .collect()
    };
    assert_eq!(cam(&drain(&mut e)), [Toggle::Set(true)]);
    assert_eq!(e.poll_timeout(), Some(t0 + Duration::from_secs(2)));
    e.handle_timeout(t0 + Duration::from_secs(2));
    assert_eq!(cam(&drain(&mut e)), [Toggle::Set(true)], "said again");
    assert_eq!(e.poll_timeout(), None);
    e.set_camera(false);
    assert_eq!(cam(&drain(&mut e)), [Toggle::Set(false)]);
    assert_eq!(e.camera_on(), Some(false));

    // Incoming video call, camera turned off before answering.
    let mut e = CallEngine::new(CallConfig::default());
    e.on_control(
        ctl(CallControl::Request(Box::new(incoming_call()))),
        NOW_MS,
        t0,
    );
    drain(&mut e);
    e.set_camera(false);
    assert!(cam(&drain(&mut e)).is_empty(), "nothing before the answer");
    e.answer(t0).unwrap();
    drain(&mut e);
    e.on_relay_prepared(
        Some(PreparedRelay {
            server: relay_server(4200),
            public_addr: None,
        }),
        t0,
    );
    let out = drain(&mut e);
    assert!(matches!(signals(&out)[0], OutgoingSignal::Answer { .. }));
    assert_eq!(cam(&out), [Toggle::Set(false)]);
}

#[test]
fn outgoing_declined_by_the_callee() {
    let t0 = Instant::now();
    let mut e = ringing(t0);
    e.on_control(
        ctl(CallControl::Answer {
            call_id: Some(CALL_ID),
            status: AnswerStatus::Decline,
            rtp_ser_ip: None,
        }),
        NOW_MS,
        t0,
    );
    let out = drain(&mut e);
    assert_eq!(log_status(&out), Some(EndStatus::Declined));
    assert_eq!(ended(&out), Some((EndReason::Declined, 0)));
    assert_eq!(media(&out), [&MediaCommand::Stop]);
}

#[test]
fn outgoing_timeouts_cancel() {
    // No ring within 15 s.
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Video, CALL_ID, t0).unwrap();
    drain(&mut e);
    e.handle_timeout(t0 + Duration::from_secs(14));
    assert!(drain(&mut e).is_empty());
    e.handle_timeout(t0 + Duration::from_secs(15));
    let out = drain(&mut e);
    assert_eq!(
        signals(&out)[0],
        &OutgoingSignal::Cancel {
            to_id: PEER.into(),
            call_id: CALL_ID,
            kind: CallKind::Video
        }
    );
    assert_eq!(log_status(&out), Some(EndStatus::NotConnected));
    assert_eq!(ended(&out), Some((EndReason::NoRing, 0)));
    // No media was negotiated, so nothing to stop.
    assert!(media(&out).is_empty());

    // Rang 45 s without an answer.
    let mut e = ringing(t0);
    e.handle_timeout(t0 + Duration::from_secs(45));
    let out = drain(&mut e);
    assert!(matches!(signals(&out)[0], OutgoingSignal::Cancel { .. }));
    assert_eq!(ended(&out), Some((EndReason::NoAnswer, 0)));
}

#[test]
fn request_call_failure_and_no_relay() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Voice, CALL_ID, t0).unwrap();
    drain(&mut e);
    e.on_response(
        SignalCommand::RequestCall,
        &json!({"status": 114, "msg": "invalid"}),
        t0,
    );
    let out = drain(&mut e);
    assert_eq!(
        ended(&out),
        Some((
            EndReason::RequestFailed {
                status: 114,
                msg: "invalid".into()
            },
            0
        ))
    );
    assert_eq!(log_status(&out), Some(EndStatus::NotConnected));

    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Voice, CALL_ID, t0).unwrap();
    e.on_response(SignalCommand::RequestCall, &response_401(), t0);
    drain(&mut e);
    e.on_relay_prepared(None, t0);
    let out = drain(&mut e);
    assert!(matches!(signals(&out)[0], OutgoingSignal::Cancel { .. }));
    assert_eq!(ended(&out), Some((EndReason::NoServer, 0)));
    assert_eq!(media(&out), [&MediaCommand::Stop]);
}

#[test]
fn early_audio_rings_then_connects() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Voice, CALL_ID, t0).unwrap();
    e.on_response(SignalCommand::RequestCall, &response_401(), t0);
    drain(&mut e);
    e.on_media_event(MediaEvent::FirstPeerAudio, t0);
    assert_eq!(e.phase(), Some(Phase::Ringing));
    e.on_media_event(MediaEvent::PeerAudioStream, t0);
    assert_eq!(e.phase(), Some(Phase::Connected));
    let out = drain(&mut e);
    assert!(media(&out).contains(&&MediaCommand::Start { rtp_ser_ip: None }));
    assert!(matches!(signals(&out)[0], OutgoingSignal::AnswerAck { .. }));

    // Media loss while connected hangs up with 409.
    e.on_media_event(MediaEvent::Timeout, t0 + Duration::from_secs(25));
    let out = drain(&mut e);
    assert!(matches!(signals(&out)[0], OutgoingSignal::EndCall { .. }));
    assert_eq!(ended(&out).unwrap().0, EndReason::MediaTimeout);
}

fn incoming_call() -> IncomingCall {
    IncomingCall {
        call_id: CALL_ID,
        caller_id: PEER.into(),
        caller_uid: CALLER_UID,
        callee_uid: CALLEE_UID,
        session: SESS.into(),
        params_sess_id: String::new(),
        server: relay_server(4200),
        caller_name: "Caller".into(),
        avatar: String::new(),
        extend_data: ExtendData::native(CallKind::Video, &relay_server(4200), vec![]),
        zrtc_config: json!({}),
    }
}

#[test]
fn a_dead_connected_call_gives_way_to_a_new_one() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.on_control(
        ctl(CallControl::Request(Box::new(incoming_call()))),
        NOW_MS,
        t0,
    );
    e.answer(t0).unwrap();
    e.on_relay_prepared(
        Some(PreparedRelay {
            server: relay_server(4200),
            public_addr: None,
        }),
        t0,
    );
    assert_eq!(e.phase(), Some(Phase::Connected));
    drain(&mut e);
    let mut again = incoming_call();
    again.call_id += 1;
    let again = ctl(CallControl::Request(Box::new(again)));
    e.on_control(again.clone(), NOW_MS, t0);
    let out = drain(&mut e);
    assert!(
        matches!(out[..], [Output::Event(CallEvent::Busy(_))]),
        "a live call keeps its place, the new one is told as missed"
    );
    e.on_control(again.clone(), NOW_MS, t0);
    assert!(drain(&mut e).is_empty(), "told once");

    e.set_media_lost(true);
    e.on_control(again, NOW_MS, t0);
    let out = drain(&mut e);
    assert_eq!(ended(&out).unwrap().0, EndReason::MediaTimeout);
    assert_eq!(e.phase(), Some(Phase::Incoming));
}

#[test]
fn incoming_call_answered_then_peer_hangs_up() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.on_control(
        ctl(CallControl::Request(Box::new(incoming_call()))),
        NOW_MS,
        t0,
    );
    let out = drain(&mut e);
    assert_eq!(
        signals(&out),
        [&OutgoingSignal::RingRing {
            caller_id: PEER.into(),
            call_id: CALL_ID
        }]
    );
    assert!(matches!(out[1], Output::Event(CallEvent::Incoming(_))));
    assert_eq!(e.phase(), Some(Phase::Incoming));

    // A second call while this one rings does not ring; it is told as missed.
    let mut other = incoming_call();
    other.call_id += 1;
    e.on_control(ctl(CallControl::Request(Box::new(other))), NOW_MS, t0);
    assert!(matches!(
        drain(&mut e)[..],
        [Output::Event(CallEvent::Busy(_))]
    ));

    e.answer(t0).unwrap();
    let out = drain(&mut e);
    let m = media(&out);
    let MediaCommand::Negotiate(p) = m[0] else {
        panic!()
    };
    assert_eq!(p.role, Role::Callee);
    assert_eq!(p.servers, [relay_server(4200)]);
    assert_eq!((p.local_uid, p.peer_uid), (CALLEE_UID, CALLER_UID));
    assert_eq!(p.kind, CallKind::Video);
    assert!(signals(&out).is_empty(), "402 waits for the relay");

    e.on_relay_prepared(
        Some(PreparedRelay {
            server: relay_server(4200),
            public_addr: None,
        }),
        t0,
    );
    let out = drain(&mut e);
    let OutgoingSignal::Answer {
        status,
        session,
        rtp_address,
        extend_data,
        ..
    } = signals(&out)[0]
    else {
        panic!()
    };
    assert_eq!(*status, AnswerStatus::Accept);
    assert_eq!(session, SESS);
    assert_eq!(rtp_address, "203.0.113.7:4200");
    let ext = ExtendData::parse(Some(&Value::String(extend_data.clone().unwrap())));
    assert_eq!(ext.other["select2side"], 1);
    assert_eq!(ext.kind, CallKind::Video);
    assert_eq!(media(&out), [&MediaCommand::Start { rtp_ser_ip: None }]);
    assert_eq!(e.phase(), Some(Phase::Connected));

    e.on_control(
        ctl(CallControl::Ended {
            call_id: Some(CALL_ID),
            reason: PeerEnd::EndCall,
        }),
        NOW_MS,
        t0 + Duration::from_secs(10),
    );
    let out = drain(&mut e);
    assert_eq!(log_status(&out), Some(EndStatus::Connected));
    assert_eq!(ended(&out), Some((EndReason::Peer(PeerEnd::EndCall), 10)));
    let OutgoingSignal::LogEndCall { caller, .. } = signals(&out)[0] else {
        panic!()
    };
    assert!(!caller);
}

#[test]
fn incoming_call_rejected() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.on_control(
        ctl(CallControl::Request(Box::new(incoming_call()))),
        NOW_MS,
        t0,
    );
    drain(&mut e);
    e.hangup(t0).unwrap(); // hanging up a ringing call declines it
    let out = drain(&mut e);
    let OutgoingSignal::Answer {
        status,
        codec,
        extend_data,
        rtp_address,
        ..
    } = signals(&out)[0]
    else {
        panic!()
    };
    assert_eq!(*status, AnswerStatus::Decline);
    assert_eq!(codec, "[]\n");
    assert_eq!(extend_data.as_deref(), Some("{}\n"));
    assert!(rtp_address.is_empty());
    assert_eq!(log_status(&out), Some(EndStatus::Declined));
    assert_eq!(ended(&out), Some((EndReason::Rejected, 0)));
    assert!(media(&out).is_empty());
}

#[test]
fn incoming_call_handled_elsewhere_and_redelivered() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.on_control(
        ctl(CallControl::Request(Box::new(incoming_call()))),
        NOW_MS,
        t0,
    );
    drain(&mut e);
    // Our other device answered.
    e.on_control(
        ctl(CallControl::Answer {
            call_id: Some(CALL_ID),
            status: AnswerStatus::Accept,
            rtp_ser_ip: None,
        }),
        NOW_MS,
        t0,
    );
    let out = drain(&mut e);
    assert!(
        signals(&out).is_empty(),
        "no signals for a call we never took"
    );
    assert_eq!(ended(&out), Some((EndReason::HandledElsewhere, 0)));

    // The same request again (polling) within the minute: ignored.
    e.on_control(
        ctl(CallControl::Request(Box::new(incoming_call()))),
        NOW_MS,
        t0 + Duration::from_secs(30),
    );
    assert!(drain(&mut e).is_empty());
    // After the minute it would ring again.
    e.on_control(
        ctl(CallControl::Request(Box::new(incoming_call()))),
        NOW_MS,
        t0 + Duration::from_secs(61),
    );
    assert_eq!(e.phase(), Some(Phase::Incoming));

    // A cancel that overtook its request: the request is then ignored.
    let mut e = CallEngine::new(CallConfig::default());
    e.on_control(
        ctl(CallControl::Ended {
            call_id: Some(CALL_ID),
            reason: PeerEnd::Cancel,
        }),
        NOW_MS,
        t0,
    );
    e.on_control(
        ctl(CallControl::Request(Box::new(incoming_call()))),
        NOW_MS,
        t0,
    );
    assert!(drain(&mut e).is_empty());
}

#[test]
fn stale_controls_are_dropped() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    let c = VoipControl {
        ts_ms: Some(NOW_MS - 60_001),
        control: CallControl::Request(Box::new(incoming_call())),
    };
    e.on_control(c, NOW_MS, t0);
    assert!(drain(&mut e).is_empty());
    assert_eq!(e.phase(), None);
}

#[derive(Default)]
struct Recorder {
    signals: Vec<OutgoingSignal>,
    media: Vec<MediaCommand>,
    events: Vec<CallEvent>,
}

impl CallIo for Recorder {
    fn send_signal(&mut self, signal: OutgoingSignal) {
        self.signals.push(signal);
    }
    fn media(&mut self, command: MediaCommand) {
        self.media.push(command);
    }
    fn event(&mut self, event: CallEvent) {
        self.events.push(event);
    }
}

#[test]
fn drain_into_call_io() {
    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Voice, CALL_ID, Instant::now())
        .unwrap();
    let mut io = Recorder::default();
    e.drain(&mut io);
    assert_eq!(io.signals.len(), 1);
    assert!(io.media.is_empty());
    assert!(matches!(
        io.events[..],
        [CallEvent::Phase {
            phase: Phase::Calling,
            ..
        }]
    ));
    assert!(e.poll_output().is_none());
}

// ---- relay media session ----

const RELAY: &str = "203.0.113.7:4200";

fn relay_addr() -> SocketAddr {
    RELAY.parse().unwrap()
}

fn params(role: Role, servers: Vec<RelayServer>) -> MediaParams {
    let (local_uid, peer_uid) = match role {
        Role::Caller => (CALLER_UID, CALLEE_UID),
        Role::Callee => (CALLEE_UID, CALLER_UID),
    };
    MediaParams {
        role,
        call_id: CALL_ID,
        kind: CallKind::Voice,
        local_uid,
        peer_uid,
        sess_id: SESS.into(),
        alt_sess_ids: vec![],
        servers,
        zrtc_config: Value::Null,
        peer_p2p: vec![],
        muted: false,
    }
}

fn transmits(s: &mut RelaySession) -> Vec<Transmit> {
    std::iter::from_fn(|| s.poll_transmit()).collect()
}

fn events(s: &mut RelaySession) -> Vec<RelayEvent> {
    std::iter::from_fn(|| s.poll_event()).collect()
}

/// A relay's answer to `InitZRTP`: `[res, callId, token, u16 len, "ip|port"]`.
fn init_reply(cmd: u16, res: u32, token: u32, public: &str) -> Vec<u8> {
    let mut b = ControlHeader {
        msg_type: msg_type::SERVER_REPLY,
        ..ControlHeader::new(cmd)
    }
    .build()
    .to_vec();
    b.extend_from_slice(&res.to_le_bytes());
    b.extend_from_slice(&CALL_ID.to_le_bytes());
    b.extend_from_slice(&token.to_le_bytes());
    b.extend_from_slice(&u16::try_from(public.len()).unwrap().to_le_bytes());
    b.extend_from_slice(public.as_bytes());
    b
}

fn server_end_call() -> Vec<u8> {
    let mut b = ControlHeader {
        msg_type: msg_type::SERVER_REPLY,
        ..ControlHeader::new(command::END_CALL)
    }
    .build()
    .to_vec();
    b.extend_from_slice(&CALL_ID.to_le_bytes());
    b
}

#[test]
fn relay_probes_picks_fastest_and_retries() {
    let t0 = Instant::now();
    let servers = vec![relay_server(4200), relay_server(4201), relay_server(4202)];
    let mut s = RelaySession::new(
        &params(Role::Caller, servers),
        RelayConfig::default(),
        100,
        7,
    )
    .unwrap();
    s.prepare(t0);
    let tx = transmits(&mut s);
    assert_eq!(tx.len(), 3);
    let Some(Packet::Control(cp)) = zrtp::unwrap_packet(&tx[0].data) else {
        panic!()
    };
    assert_eq!(cp.header.cmd, command::INIT_CALL_CALLER);
    assert_eq!(cp.header.uid, CALLER_UID);
    assert_eq!(
        cp.body,
        ControlBody::InitRequest {
            call_id: CALL_ID,
            peer_uid: CALLEE_UID,
            sess_id: SESS.as_bytes(),
            extra: None
        }
    );

    // Server 4201 answers first, 4200 refuses; 4202 is silent.
    let a1: SocketAddr = "203.0.113.7:4201".parse().unwrap();
    s.handle_datagram(
        a1,
        &init_reply(command::INIT_CALL_CALLER, 0, 0xabcd, "198.51.100.9|50000"),
        t0 + Duration::from_millis(30),
    );
    s.handle_datagram(
        relay_addr(),
        &init_reply(command::INIT_CALL_CALLER, 5, 0, ""),
        t0 + Duration::from_millis(31),
    );
    // A stranger's packet is ignored.
    s.handle_datagram(
        "192.0.2.1:9".parse().unwrap(),
        &init_reply(command::INIT_CALL_CALLER, 0, 1, ""),
        t0,
    );
    assert!(events(&mut s).is_empty());
    assert_eq!(s.poll_timeout(), Some(t0 + Duration::from_millis(630)));
    s.handle_timeout(t0 + Duration::from_millis(630));
    let ev = events(&mut s);
    assert_eq!(
        ev,
        [RelayEvent::Prepared(Some(PreparedRelay {
            server: relay_server(4201),
            public_addr: Some("198.51.100.9|50000".into()),
        }))]
    );
    // Ring ping to the server that gave a token, 6 s later.
    let t6 = t0 + Duration::from_millis(6630);
    assert_eq!(s.poll_timeout(), Some(t6));
    s.handle_timeout(t6);
    let tx = transmits(&mut s);
    assert_eq!(tx.len(), 1);
    assert_eq!(tx[0].to, a1);
    let Some(Packet::Control(cp)) = zrtp::unwrap_packet(&tx[0].data) else {
        panic!()
    };
    assert_eq!((cp.header.cmd, cp.header.token), (command::PING, 0xabcd));

    // Nobody answers at all: three sends, then Prepared(None).
    let mut s = RelaySession::new(
        &params(Role::Caller, vec![relay_server(4200)]),
        RelayConfig::default(),
        0,
        0,
    )
    .unwrap();
    s.prepare(t0);
    let mut sends = transmits(&mut s).len();
    let mut t = t0;
    while let Some(next) = s.poll_timeout() {
        t = next;
        s.handle_timeout(t);
        sends += transmits(&mut s).len();
    }
    assert_eq!(sends, 3);
    assert_eq!(t, t0 + Duration::from_secs(3));
    assert_eq!(events(&mut s), [RelayEvent::Prepared(None)]);
}

#[test]
fn relay_needs_a_key_and_an_ip_server() {
    let mut p = params(Role::Caller, vec![relay_server(4200)]);
    p.sess_id = "short".into();
    assert!(RelaySession::new(&p, RelayConfig::default(), 0, 0).is_err());
    let p = params(
        Role::Caller,
        vec![RelayServer {
            rtp_addr: "relay.example:4200".into(),
            ..RelayServer::default()
        }],
    );
    assert!(RelaySession::new(&p, RelayConfig::default(), 0, 0).is_err());
}

/// A relay for two sessions: answers `InitZRTP` and forwards audio type 3 from
/// one side to the other as type 4.
struct FakeRelay {
    caller_token: u32,
    callee_token: u32,
    forwarded: usize,
}

impl FakeRelay {
    /// Returns the datagrams for (caller, callee).
    fn handle(&mut self, data: &[u8]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let mut to_caller = vec![];
        let mut to_callee = vec![];
        match zrtp::unwrap_packet(data) {
            Some(Packet::Control(cp)) if cp.header.cmd == command::INIT_CALL_CALLER => {
                to_caller.push(init_reply(
                    cp.header.cmd,
                    0,
                    self.caller_token,
                    "198.51.100.9|50000",
                ));
            }
            Some(Packet::Control(cp)) if cp.header.cmd == command::INIT_CALL_CALLEE => {
                to_callee.push(init_reply(
                    cp.header.cmd,
                    0,
                    self.callee_token,
                    "198.51.100.10|50001",
                ));
            }
            Some(Packet::Media {
                msg_type: msg_type::AUDIO_RTP,
                token: Some(token),
                payload,
            }) => {
                let mut down = vec![msg_type::AUDIO_RTP_DOWN];
                down.extend_from_slice(payload);
                self.forwarded += 1;
                if token == self.caller_token {
                    to_callee.push(down);
                } else {
                    to_caller.push(down);
                }
            }
            _ => {}
        }
        (to_caller, to_callee)
    }
}

#[test]
fn end_to_end_caller_and_callee_through_a_fake_relay() {
    let t0 = Instant::now();
    let mut relay = FakeRelay {
        caller_token: 0x1111,
        callee_token: 0x2222,
        forwarded: 0,
    };

    // Signalling, as the server would relay it.
    let mut caller = CallEngine::new(CallConfig::default());
    let mut callee = CallEngine::new(CallConfig::default());
    caller.dial(peer(), CallKind::Voice, CALL_ID, t0).unwrap();
    drain(&mut caller);
    caller.on_response(
        SignalCommand::RequestCall,
        &json!({"status": 0, "servers": [relay_server(4200).to_server_entry()],
                "sessId": SESS, "fromId": CALLER_UID, "toId": CALLEE_UID}),
        t0,
    );
    let out = drain(&mut caller);
    let MediaCommand::Negotiate(p) = media(&out)[0].clone() else {
        panic!()
    };
    let mut a = RelaySession::new(&p, no_rtcp(), 65_534, 1000).unwrap();
    a.prepare(t0);
    for t in transmits(&mut a) {
        assert_eq!(t.to, relay_addr());
        for d in relay.handle(&t.data).0 {
            a.handle_datagram(relay_addr(), &d, t0);
        }
    }
    let Some(RelayEvent::Prepared(prepared)) = a.poll_event() else {
        panic!()
    };
    caller.on_relay_prepared(prepared, t0);
    let out = drain(&mut caller);
    let OutgoingSignal::Request {
        rtp_address,
        rtcp_address,
        session,
        extend_data,
        call_id,
        ..
    } = signals(&out)[0].clone()
    else {
        panic!()
    };

    // The server turns 416 into the callee's `request` control.
    let request = IncomingCall {
        call_id,
        caller_id: ME.into(),
        caller_uid: CALLER_UID,
        callee_uid: CALLEE_UID,
        params_sess_id: session.clone(),
        session,
        server: RelayServer {
            rtp_addr: rtp_address,
            rtcp_addr: rtcp_address,
            ..RelayServer::default()
        },
        caller_name: "Me".into(),
        avatar: String::new(),
        extend_data: ExtendData::parse(extend_data.map(Value::String).as_ref()),
        zrtc_config: Value::Null,
    };
    callee.on_control(ctl(CallControl::Request(Box::new(request))), NOW_MS, t0);
    let out = drain(&mut callee);
    assert!(matches!(signals(&out)[0], OutgoingSignal::RingRing { .. }));
    caller.on_control(
        ctl(CallControl::RingRing {
            call_id: Some(CALL_ID),
        }),
        NOW_MS,
        t0,
    );
    drain(&mut caller);

    callee.answer(t0).unwrap();
    let out = drain(&mut callee);
    let MediaCommand::Negotiate(p) = media(&out)[0].clone() else {
        panic!()
    };
    let mut b = RelaySession::new(&p, no_rtcp(), 7, 2000).unwrap();
    b.prepare(t0);
    for t in transmits(&mut b) {
        for d in relay.handle(&t.data).1 {
            b.handle_datagram(relay_addr(), &d, t0);
        }
    }
    let Some(RelayEvent::Prepared(prepared)) = b.poll_event() else {
        panic!()
    };
    callee.on_relay_prepared(prepared, t0);
    let out = drain(&mut callee);
    let OutgoingSignal::Answer { rtp_address, .. } = signals(&out)[0].clone() else {
        panic!()
    };
    assert_eq!(media(&out), [&MediaCommand::Start { rtp_ser_ip: None }]);
    b.start(None, t0);

    caller.on_control(
        ctl(CallControl::Answer {
            call_id: Some(CALL_ID),
            status: AnswerStatus::Accept,
            rtp_ser_ip: Some(rtp_address.clone()),
        }),
        NOW_MS,
        t0,
    );
    let out = drain(&mut caller);
    let MediaCommand::Start { rtp_ser_ip } = media(&out)[0] else {
        panic!()
    };
    a.start(rtp_ser_ip.as_deref(), t0);
    // start pings the kept relay at once.
    let pings = transmits(&mut a);
    assert_eq!(pings.len(), 1);
    transmits(&mut b);

    // Audio both ways, across the caller's sequence wrap (65534 -> 1).
    let frames: Vec<Vec<u8>> = (0u8..4).map(|i| vec![0xf8, i, i, i]).collect();
    for f in &frames {
        a.send_audio(f).unwrap();
        b.send_audio(&f[1..]).unwrap();
    }
    let mut got_b = vec![];
    for t in transmits(&mut a) {
        for d in relay.handle(&t.data).1 {
            b.handle_datagram(relay_addr(), &d, t0);
        }
    }
    for e in events(&mut b) {
        if let RelayEvent::Audio(p) = e {
            assert_eq!(p.ssrc, CALLER_UID);
            got_b.push((p.index, p.payload));
        }
    }
    assert_eq!(
        got_b,
        [
            (65_534, frames[0].clone()),
            (65_535, frames[1].clone()),
            (65_536, frames[2].clone()),
            (65_537, frames[3].clone()),
        ]
    );
    let mut got_a = 0;
    for t in transmits(&mut b) {
        for d in relay.handle(&t.data).0 {
            // Duplicates are dropped.
            a.handle_datagram(relay_addr(), &d, t0);
            a.handle_datagram(relay_addr(), &d, t0);
        }
    }
    for e in events(&mut a) {
        if let RelayEvent::Audio(p) = e {
            assert_eq!(p.ssrc, CALLEE_UID);
            assert_eq!(p.payload, frames[got_a][1..]);
            got_a += 1;
        }
    }
    assert_eq!(got_a, 4);
    assert_eq!(relay.forwarded, 8);
    assert_eq!(a.stats().tx, 4);
    assert_eq!(a.stats().rx, 4);

    // A tampered packet fails SRTP authentication.
    a.send_audio(&[1, 2, 3]).unwrap();
    let mut t = transmits(&mut a).pop().unwrap();
    let last = t.data.len() - 1;
    t.data[last] ^= 1;
    for d in relay.handle(&t.data).1 {
        b.handle_datagram(relay_addr(), &d, t0);
    }
    assert_eq!(b.stats().rx_bad, 1);

    // Timers: ReqForward sub 8 at 200 ms, status every second, ping every 6 s.
    a.handle_timeout(t0 + Duration::from_millis(200));
    let tx = transmits(&mut a);
    let Some(Packet::Control(cp)) = zrtp::unwrap_packet(&tx[0].data) else {
        panic!()
    };
    assert_eq!(
        (cp.header.cmd, cp.header.sub_cmd),
        (command::REQ_FORWARD, 8)
    );
    assert_eq!(cp.header.token, 0x1111);
    a.handle_timeout(t0 + Duration::from_secs(1));
    let tx = transmits(&mut a);
    let Some(Packet::Control(cp)) = zrtp::unwrap_packet(&tx[0].data) else {
        panic!()
    };
    assert_eq!(
        (cp.header.cmd, cp.header.sub_cmd),
        (command::REQ_FORWARD, 10)
    );
    // rx/s = 4 frames received in this second
    assert_eq!(&cp.data[16..20], &4u32.to_le_bytes());

    // The relay ends the call: the engine logs a connected call.
    a.handle_datagram(relay_addr(), &server_end_call(), t0);
    let ev = events(&mut a);
    assert_eq!(ev, [RelayEvent::Media(MediaEvent::ServerEnded)]);
    caller.on_media_event(MediaEvent::ServerEnded, t0 + Duration::from_secs(5));
    let out = drain(&mut caller);
    assert_eq!(log_status(&out), Some(EndStatus::Connected));
    assert_eq!(ended(&out), Some((EndReason::ServerEnded, 5)));
    a.stop();
    let tx = transmits(&mut a);
    assert_eq!(tx.len(), 1);
    let Some(Packet::Control(cp)) = zrtp::unwrap_packet(&tx[0].data) else {
        panic!()
    };
    assert_eq!(cp.body, ControlBody::EndCall { call_id: CALL_ID });
    assert!(a.send_audio(&[1]).is_err());
}

/// The audio-flow tests check every packet; RTCP feedback is covered in `tests/video.rs`.
fn no_rtcp() -> RelayConfig {
    RelayConfig {
        rtcp: false,
        ..RelayConfig::default()
    }
}

#[test]
fn relay_media_timeout_and_early_audio() {
    let t0 = Instant::now();
    let mut relay = FakeRelay {
        caller_token: 1,
        callee_token: 2,
        forwarded: 0,
    };
    let mut a = RelaySession::new(
        &params(Role::Caller, vec![relay_server(4200)]),
        RelayConfig::default(),
        0,
        0,
    )
    .unwrap();
    let mut b = RelaySession::new(
        &params(Role::Callee, vec![relay_server(4200)]),
        RelayConfig::default(),
        0,
        0,
    )
    .unwrap();
    for s in [&mut a, &mut b] {
        s.prepare(t0);
        for t in transmits(s) {
            let (x, y) = relay.handle(&t.data);
            for d in x.into_iter().chain(y) {
                s.handle_datagram(relay_addr(), &d, t0);
            }
        }
        assert!(matches!(
            s.poll_event(),
            Some(RelayEvent::Prepared(Some(_)))
        ));
    }
    // The callee is up and sends before the caller saw the answer.
    b.start(None, t0);
    transmits(&mut b);
    for _ in 0..50 {
        b.send_audio(&[0xf8]).unwrap();
    }
    for t in transmits(&mut b) {
        for d in relay.handle(&t.data).0 {
            a.handle_datagram(relay_addr(), &d, t0);
        }
    }
    let media_events: Vec<_> = events(&mut a)
        .into_iter()
        .filter_map(|e| match e {
            RelayEvent::Media(m) => Some(m),
            _ => None,
        })
        .collect();
    assert_eq!(
        media_events,
        [MediaEvent::FirstPeerAudio, MediaEvent::PeerAudioStream]
    );

    // 20 s of silence after start: Timeout, once.
    a.start(None, t0);
    let deadline = t0 + Duration::from_secs(90);
    let mut t = t0;
    while let Some(next) = a.poll_timeout() {
        if next > deadline {
            break;
        }
        t = next;
        a.handle_timeout(t);
    }
    assert_eq!(t, deadline);
    assert_eq!(events(&mut a), [RelayEvent::Media(MediaEvent::Timeout)]);
    a.handle_timeout(deadline + Duration::from_secs(5));
    assert!(events(&mut a).is_empty());
}

#[test]
fn camera_signals_for_video_calls() {
    let t0 = Instant::now();
    let mut e = CallEngine::new(CallConfig::default());
    e.dial(peer(), CallKind::Video, CALL_ID, t0).unwrap();
    e.on_response(SignalCommand::RequestCall, &response_401(), t0);
    drain(&mut e);
    e.on_control(
        ctl(CallControl::Answer {
            call_id: Some(CALL_ID),
            status: AnswerStatus::Accept,
            rtp_ser_ip: None,
        }),
        NOW_MS,
        t0,
    );
    let out = drain(&mut e);
    assert!(signals(&out).iter().any(|s| matches!(
        s,
        OutgoingSignal::Conf {
            cam_on: Toggle::Set(true),
            mic_muted: Toggle::Keep,
            ..
        }
    )));
    e.set_camera(false);
    assert!(matches!(
        signals(&drain(&mut e))[0],
        OutgoingSignal::Conf {
            cam_on: Toggle::Set(false),
            ..
        }
    ));
}

#[test]
fn hold_and_resume() {
    let t0 = Instant::now();
    let mut e = ringing(t0);
    // Only a connected call can be held.
    assert!(!e.set_held(true));
    e.on_control(
        ctl(CallControl::Answer {
            call_id: Some(CALL_ID),
            status: AnswerStatus::Accept,
            rtp_ser_ip: None,
        }),
        NOW_MS,
        t0,
    );
    drain(&mut e);
    assert!(e.set_held(true));
    let out = drain(&mut e);
    let sent = signals(&out);
    assert_eq!(sent[0].command(), SignalCommand::HoldRequest);
    assert!(sent[0].http_params("imei").starts_with(r#"{"toId":"#));
    assert!(matches!(
        sent[1],
        OutgoingSignal::Conf {
            mic_muted: Toggle::Set(true),
            ..
        }
    ));
    assert_eq!(media(&out), [&MediaCommand::Hold(true)]);
    // Muting while held changes nothing for the peer.
    e.set_muted(false);
    assert!(signals(&drain(&mut e)).is_empty());
    // The peer holds too; we stay silent until both resumed.
    let hold = |on| {
        ctl(CallControl::PeerMedia {
            call_id: Some(CALL_ID),
            change: PeerMedia::Hold { on },
        })
    };
    e.on_control(hold(true), NOW_MS, t0);
    drain(&mut e);
    assert!(e.set_held(false));
    let out = drain(&mut e);
    assert_eq!(signals(&out)[0].command(), SignalCommand::UnholdRequest);
    assert_eq!(media(&out), [&MediaCommand::Hold(true)]);
    e.on_control(hold(false), NOW_MS, t0);
    assert_eq!(media(&drain(&mut e)), [&MediaCommand::Hold(false)]);
}
