//! Parse / serialize tests of the typed signalling (`zalo_call::signal`).
//!
//! The expected `params` strings follow the key order of the web bundle's
//! `/api/voicecall/*` wrappers (docs/re/calls.md §2.2).

use serde_json::{Value, json};
use zalo_call::signal::{
    AnswerStatus, CODEC_NONE, CODEC_OPUS, CallControl, CallKind, EndStatus, ExtendData,
    IncomingCall, OutgoingSignal, P2pCandidate, PeerEnd, PeerMedia, RelayServer,
    RequestCallResponse, SignalCommand, SignalError, Toggle, VoipControl, log_data,
};

const IMEI: &str = "imei-1";

fn server() -> RelayServer {
    RelayServer {
        rtp_addr: "203.0.113.7:4200".into(),
        rtcp_addr: "203.0.113.7:4200".into(),
        rtp_ipv6: String::new(),
        rtcp_ipv6: String::new(),
    }
}

fn all_signals() -> Vec<OutgoingSignal> {
    vec![
        OutgoingSignal::RequestCall {
            callee_id: "1234567890123456789".into(),
            call_id: 1_834_000_001,
            codec: CODEC_NONE.into(),
            kind: CallKind::Video,
        },
        OutgoingSignal::Request {
            callee_id: "1234567890123456789".into(),
            call_id: 1_834_000_001,
            rtp_address: "203.0.113.7:4200".into(),
            rtcp_address: "203.0.113.7:4200".into(),
            codec: CODEC_OPUS.into(),
            session: "s".repeat(40),
            extend_data: Some(ExtendData::native(CallKind::Voice, &server(), vec![]).to_jsoncpp()),
        },
        OutgoingSignal::Request {
            callee_id: "1".into(),
            call_id: 7,
            rtp_address: String::new(),
            rtcp_address: String::new(),
            codec: String::new(),
            session: String::new(),
            extend_data: None,
        },
        OutgoingSignal::RingRing {
            caller_id: "42".into(),
            call_id: 1_000_000_123,
        },
        OutgoingSignal::Answer {
            caller_id: "42".into(),
            call_id: 1_000_000_123,
            status: AnswerStatus::Accept,
            codec: CODEC_OPUS.into(),
            rtp_address: "203.0.113.7:4200".into(),
            rtcp_address: "203.0.113.7:4200".into(),
            session: "sess".into(),
            extend_data: Some("{}\n".into()),
        },
        OutgoingSignal::Answer {
            caller_id: "42".into(),
            call_id: 1,
            status: AnswerStatus::Other(9),
            codec: String::new(),
            rtp_address: String::new(),
            rtcp_address: String::new(),
            session: String::new(),
            extend_data: None,
        },
        OutgoingSignal::AnswerAck {
            callee_id: "43".into(),
            call_id: 5,
        },
        OutgoingSignal::Cancel {
            to_id: "43".into(),
            call_id: 5,
            kind: CallKind::Video,
        },
        OutgoingSignal::EndCall {
            to_id: "43".into(),
            call_id: 5,
        },
        OutgoingSignal::LogEndCall {
            call_id: 5,
            partner_id: "43".into(),
            status: EndStatus::Connected,
            log_data: log_data(10, 12),
            duration_s: 31,
            caller: true,
        },
        OutgoingSignal::LogEndCall {
            call_id: 5,
            partner_id: "43".into(),
            status: EndStatus::Other(7),
            log_data: String::new(),
            duration_s: 0,
            caller: false,
        },
        OutgoingSignal::Conf {
            callee_id: "43".into(),
            call_id: 5,
            cam_on: Toggle::Keep,
            mic_muted: Toggle::Set(true),
            data: String::new(),
        },
        OutgoingSignal::ShareScreen {
            uid_to: "43".into(),
            call_id: 5,
            sharing: true,
        },
    ]
}

#[test]
fn http_params_use_the_bundle_key_order() {
    let s = all_signals();
    assert_eq!(
        s[0].http_params(IMEI),
        r#"{"calleeId":"1234567890123456789","callId":1834000001,"codec":"[]\n","typeRequest":3,"imei":"imei-1"}"#
    );
    let ext = ExtendData::native(CallKind::Voice, &server(), vec![]).to_jsoncpp();
    assert_eq!(
        s[1].http_params(IMEI),
        format!(
            r#"{{"calleeId":"1234567890123456789","rtcpAddress":"203.0.113.7:4200","rtpAddress":"203.0.113.7:4200","codec":{},"session":"{}","callId":1834000001,"imei":"imei-1","extendData":{},"subCommand":3}}"#,
            Value::from(CODEC_OPUS),
            "s".repeat(40),
            Value::from(ext)
        )
    );
    // No extend data: neither extendData nor subCommand.
    assert_eq!(
        s[2].http_params(IMEI),
        r#"{"calleeId":"1","rtcpAddress":"","rtpAddress":"","codec":"","session":"","callId":7,"imei":"imei-1"}"#
    );
    assert_eq!(
        s[3].http_params(IMEI),
        r#"{"callerId":"42","callId":1000000123,"status":0,"imei":"imei-1"}"#
    );
    // answer: session_id, and no imei.
    assert_eq!(
        s[4].http_params(IMEI),
        format!(
            r#"{{"callerId":"42","callId":1000000123,"status":0,"codec":{},"rtcpAddress":"203.0.113.7:4200","rtpAddress":"203.0.113.7:4200","session_id":"sess","extendData":"{{}}\n","subCommand":3}}"#,
            Value::from(CODEC_OPUS)
        )
    );
    assert_eq!(
        s[6].http_params(IMEI),
        r#"{"calleeId":"43","callId":5,"status":0,"imei":"imei-1"}"#
    );
    // cancel: the peer's id goes in callerId.
    assert_eq!(
        s[7].http_params(IMEI),
        r#"{"callerId":"43","callId":5,"callType":1,"status":0,"imei":"imei-1"}"#
    );
    assert_eq!(
        s[8].http_params(IMEI),
        r#"{"uidTo":"43","callId":5,"status":3,"imei":"imei-1"}"#
    );
    assert_eq!(
        s[9].http_params(IMEI),
        r#"{"call_id":5,"partner_id":"43","status":50,"logdata":"{\"Codec\":[\"opus/16000/1\",\"20\"],\"NewZRTC\":1,\"RxTotalPkt\":10,\"SrtpMode\":1,\"TxTotalPkt\":12,\"sysInfo\":\"zalor\"}","duration":31,"role":true,"imei":"imei-1"}"#
    );
    assert_eq!(
        s[11].http_params(IMEI),
        r#"{"calleeId":"43","callId":5,"isOnCam":-1,"isOnMic":1,"data":""}"#
    );
    assert_eq!(
        s[12].http_params(IMEI),
        r#"{"uidTo":"43","callId":5,"status":1}"#
    );
}

#[test]
fn http_params_round_trip() {
    for s in all_signals() {
        let text = s.http_params(IMEI);
        let back = OutgoingSignal::parse_http_params(s.command(), &text)
            .unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(back, s, "{text}");
        assert_eq!(back.call_id(), s.call_id());
    }
}

#[test]
fn http_params_parse_errors() {
    assert!(matches!(
        OutgoingSignal::parse_http_params(SignalCommand::RingRing, "nope"),
        Err(SignalError::Json(_))
    ));
    assert_eq!(
        OutgoingSignal::parse_http_params(SignalCommand::RingRing, "[]"),
        Err(SignalError::NotAnObject)
    );
    assert_eq!(
        OutgoingSignal::parse_http_params(SignalCommand::RingRing, r#"{"callId":1}"#),
        Err(SignalError::Field("callerId"))
    );
    // Call ids above u32 are refused rather than truncated.
    assert_eq!(
        OutgoingSignal::parse_http_params(
            SignalCommand::EndCall,
            r#"{"uidTo":"1","callId":4294967296}"#
        ),
        Err(SignalError::Field("callId"))
    );
    // Ids as numbers and numeric strings are both accepted.
    assert_eq!(
        OutgoingSignal::parse_http_params(SignalCommand::EndCall, r#"{"uidTo":12,"callId":"9"}"#),
        Ok(OutgoingSignal::EndCall {
            to_id: "12".into(),
            call_id: 9
        })
    );
    // Hold requests name only the peer; the answers are never sent by us.
    assert_eq!(
        OutgoingSignal::parse_http_params(SignalCommand::HoldRequest, r#"{"toId":"1"}"#),
        Ok(OutgoingSignal::Hold {
            to_id: "1".into(),
            call_id: 0,
            on: true
        })
    );
    assert_eq!(
        OutgoingSignal::parse_http_params(SignalCommand::HoldResponse, "{}"),
        Err(SignalError::UnknownCommand(412))
    );
}

#[test]
fn command_table_matches_the_api_catalog() {
    let want = [
        (401, 11300, "/api/voicecall/requestcall"),
        (416, 11301, "/api/voicecall/request"),
        (407, 11302, "/api/voicecall/ringring"),
        (402, 11303, "/api/voicecall/answer"),
        (408, 11304, "/api/voicecall/answerack"),
        (405, 11305, "/api/voicecall/cancel"),
        (409, 11306, "/api/voicecall/endcall"),
        (411, 11307, "/api/voicecall/holdreq"),
        (412, 11308, "/api/voicecall/holdresp"),
        (413, 11309, "/api/voicecall/unholdreq"),
        (414, 11310, "/api/voicecall/unholdresp"),
        (406, 11311, "/api/voicecall/logendcall"),
        (12006, 12006, "/api/voicecall/conf"),
        (12064, 12064, "/api/voicecall/requestsharescreen"),
    ];
    assert_eq!(want.len(), SignalCommand::ALL.len());
    for (code, api, path) in want {
        let c = SignalCommand::from_code(code).unwrap();
        assert_eq!((c.code(), c.api_id(), c.path()), (code, api, path));
    }
    assert_eq!(
        SignalCommand::from_code(12433),
        Err(SignalError::UnknownCommand(12433))
    );
}

#[test]
fn request_call_response() {
    let data = json!({
        "status": 0,
        "servers": [
            {"rtpaddr": "203.0.113.7:4200", "rtcpaddr": "203.0.113.7:4200", "rtpIPv6": "", "rtcpIPv6": ""},
            {"rtpaddr": "198.51.100.2:4200", "rtcpaddr": "198.51.100.2:4200"},
            "junk"
        ],
        "sessId": "0123456789abcdefghijklmnopqrstuvwxyz",
        "fromId": "123456789",
        "toId": 987_654_321,
        "zrtc_config": {"srtpMode": 1, "minAudioDelayMs": 80}
    });
    let r = RequestCallResponse::parse(&data).unwrap();
    assert!(r.is_ok());
    assert_eq!(r.servers.len(), 2);
    assert_eq!(r.servers[0], server());
    assert_eq!(
        r.servers[1].rtp_socket_addr(),
        Some("198.51.100.2:4200".parse().unwrap())
    );
    assert_eq!((r.from_uid, r.to_uid), (123_456_789, 987_654_321));
    assert_eq!(r.zrtc_config["minAudioDelayMs"], 80);
    assert_eq!(RequestCallResponse::parse(&r.to_value()).unwrap(), r);

    let failed = RequestCallResponse::parse(&json!({"status": 114, "msg": "invalid"})).unwrap();
    assert!(!failed.is_ok());
    assert!(
        !RequestCallResponse::parse(&json!({"status": 0}))
            .unwrap()
            .is_ok()
    );
    assert_eq!(
        RequestCallResponse::parse(&json!([])),
        Err(SignalError::NotAnObject)
    );
}

#[test]
fn extend_data_native_is_sorted_jsoncpp() {
    let p2p = vec![P2pCandidate {
        ip: "198.51.100.9".into(),
        port: 50_000,
        kind: 1,
    }];
    let e = ExtendData::native(CallKind::Video, &server(), p2p);
    assert_eq!(
        e.to_jsoncpp(),
        concat!(
            r#"{"callType":1,"fecTP":0,"gccAudio":1,"gccEarlyCall":0,"gccMode":1,"gccSVLR":1,"maxFT":60,"newZrtc":1,"#,
            r#""p2p":[{"ip":"198.51.100.9","port":50000,"type":1}],"packetMode":2,"platform":2,"sP2P":0,"#,
            r#""serverAddr":[{"rtcp":"203.0.113.7:4200","rtcpIPv6":"","rtp":"203.0.113.7:4200","rtpIPv6":"","tpType":0}],"#,
            r#""spTcp":1,"srtcp":0,"srtpMode":1,"supportCallBusy":1,"supportHevcDecode":0,"tpType":0,"#,
            r#""video":{"codec":[{"name":"h264","payload":97}]}}"#,
            "\n"
        )
    );
    let back = ExtendData::parse(Some(&Value::String(e.to_jsoncpp())));
    assert_eq!(back, e);
    let callee = ExtendData::native_callee(CallKind::Voice, &server(), vec![]);
    assert_eq!(callee.other["numServers"], 0);
    assert_eq!(callee.other["select2side"], 1);
    assert_eq!(callee.other["supportCallBusy"], 0);
    // Garbage gives an empty voice extendData, not an error.
    assert_eq!(
        ExtendData::parse(Some(&json!("not json"))),
        ExtendData::default()
    );
}

fn incoming() -> IncomingCall {
    let mut ext = ExtendData::native(
        CallKind::Video,
        &RelayServer {
            rtp_ipv6: "[2001:db8::1]:4200".into(),
            ..server()
        },
        vec![],
    );
    ext.p2p.push(P2pCandidate {
        ip: "192.168.1.5".into(),
        port: 41_000,
        kind: 0,
    });
    IncomingCall {
        call_id: 1_900_000_000,
        caller_id: "1234567890123456789".into(),
        caller_uid: 111_222_333,
        callee_uid: 444_555_666,
        session: "S".repeat(48),
        params_sess_id: "S".repeat(48),
        server: RelayServer {
            rtp_ipv6: "[2001:db8::1]:4200".into(),
            ..server()
        },
        caller_name: "Nguyễn Văn A".into(),
        avatar: "https://example.invalid/a.jpg".into(),
        extend_data: ext,
        zrtc_config: json!({"srtpMode": 1}),
    }
}

#[test]
fn request_control_with_string_data_and_params() {
    let inc = incoming();
    let c = VoipControl {
        ts_ms: Some(1_765_000_000_000),
        control: CallControl::Request(Box::new(inc.clone())),
    };
    let mut content = c.to_content();
    // The server sends `data` as JSON text; the bundle parses it.
    let text = content["data"].to_string();
    content["data"] = Value::String(text);
    let back = VoipControl::parse_content(&content).unwrap();
    assert_eq!(back, c);
    let CallControl::Request(got) = back.control else {
        panic!()
    };
    assert_eq!(got.kind(), CallKind::Video);
    assert_eq!(got.server.rtp_ipv6, "[2001:db8::1]:4200");
    assert_eq!(got.extend_data.p2p.len(), 1);
}

#[test]
fn request_control_shape_of_the_engine() {
    // As the native engine reads it: ids as strings, session only in params,
    // the relay only in extendData.serverAddr.
    let params = json!({
        "Dname": "B",
        "sessId": "x".repeat(32),
        "extendData": "{\"callType\":0,\"serverAddr\":[{\"rtp\":\"203.0.113.7:4200\",\"rtcp\":\"203.0.113.7:4200\"}]}\n",
    });
    let content = json!({
        "act_type": "voip",
        "act": "request",
        "data": {"callId": "1900000001", "uidN": "99", "uidFrom": "123456789", "uidTo": 987_654_321,
                 "params": params.to_string()}
    });
    let c = VoipControl::parse_content(&content).unwrap();
    assert_eq!(c.ts_ms, None);
    let CallControl::Request(inc) = c.control else {
        panic!()
    };
    assert_eq!(inc.call_id, 1_900_000_001);
    assert_eq!(inc.caller_uid, 123_456_789);
    assert_eq!(inc.session, "x".repeat(32));
    assert_eq!(inc.server.rtp_addr, "203.0.113.7:4200");
    assert_eq!(inc.kind(), CallKind::Voice);
    assert_eq!(inc.caller_name, "B");

    let missing = json!({"act_type": "voip", "act": "request", "data": {"uidN": "1"}});
    assert_eq!(
        VoipControl::parse_content(&missing),
        Err(SignalError::Field("callId"))
    );
}

#[test]
fn other_controls_round_trip() {
    let controls = [
        CallControl::RingRing { call_id: Some(5) },
        CallControl::Answer {
            call_id: Some(5),
            status: AnswerStatus::Accept,
            rtp_ser_ip: Some("203.0.113.7:4200".into()),
        },
        CallControl::Answer {
            call_id: Some(5),
            status: AnswerStatus::Decline,
            rtp_ser_ip: None,
        },
        CallControl::AnswerAck { call_id: None },
        CallControl::Ended {
            call_id: Some(5),
            reason: PeerEnd::EndCall,
        },
        CallControl::Ended {
            call_id: Some(5),
            reason: PeerEnd::Cancel,
        },
        CallControl::Ended {
            call_id: None,
            reason: PeerEnd::Reject,
        },
        CallControl::Ended {
            call_id: Some(5),
            reason: PeerEnd::Busy,
        },
        CallControl::PeerMedia {
            call_id: Some(5),
            change: PeerMedia::Camera { on: false },
        },
        CallControl::PeerMedia {
            call_id: Some(5),
            change: PeerMedia::Mic { muted: true },
        },
        CallControl::PeerMedia {
            call_id: Some(5),
            change: PeerMedia::Screen { sharing: true },
        },
        CallControl::Group {
            act: "group_request".into(),
            data: json!({"id": 3, "ts": 1000}),
        },
        CallControl::Other {
            act: "hold".into(),
            data: json!({"x": 1, "ts": 1000}),
        },
    ];
    for control in controls {
        let c = VoipControl {
            ts_ms: Some(1000),
            control,
        };
        assert_eq!(VoipControl::parse_content(&c.to_content()).unwrap(), c);
    }
}

#[test]
fn answer_status_in_params_and_id_alias() {
    // status only in params, id instead of callId.
    let c = VoipControl::parse(
        "answer",
        &json!({"id": 8, "params": "{\"status\":3,\"rtpSerIp\":\"203.0.113.7:4200\"}"}),
    )
    .unwrap();
    assert_eq!(
        c.control,
        CallControl::Answer {
            call_id: Some(8),
            status: AnswerStatus::Decline,
            rtp_ser_ip: Some("203.0.113.7:4200".into()),
        }
    );
}

#[test]
fn non_voip_and_stale_controls() {
    assert_eq!(
        VoipControl::parse_content(&json!({"act_type": "file", "act": "x"})),
        Err(SignalError::NotVoip("file".into()))
    );
    assert!(matches!(
        VoipControl::parse_content(&json!({"act_type": "voip", "act": "answer", "data": "{oops"})),
        Err(SignalError::Json(_))
    ));
    let c = VoipControl::parse("ring_ring", &json!({"callId": 1, "ts": "1000"})).unwrap();
    assert!(!c.is_stale(61_000));
    assert!(c.is_stale(61_001));
    let no_ts = VoipControl::parse("ring_ring", &json!({})).unwrap();
    assert!(!no_ts.is_stale(i64::MAX));
}
