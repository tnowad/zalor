//! Group calls: signalling shapes (`zalo_call::group`), the state machine and member list
//! (`zalo_call::group_call`) and the SFU media session (`zalo_call::group_media`), against a
//! fake server and a fake SFU. No sockets.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zalo_call::group::{
    GroupCallSetting, GroupCommand, GroupControl, GroupInfo, GroupInvite, GroupRequestCallResponse,
    GroupSignal, MemberInfo, MemberStateWire, ping_error, share_screen_id,
};
use zalo_call::group_call::{
    GroupCallConfig, GroupCallEngine, GroupCard, GroupEndReason, GroupEvent, GroupMediaCommand,
    GroupMediaParams, GroupOutput, GroupPhase, Invitee, MemberState,
};
use zalo_call::group_media::{
    GroupMediaConfig, GroupMediaEvent, GroupSession, group_video_plan, pcm_level, rtp_audio_level,
    strip_svc,
};
use zalo_call::rtp::GroupAudioRtpHeader;
use zalo_call::signal::{CallControl, CallKind, RelayServer, VoipControl};
use zalo_call::srtp;
use zalo_call::zrtp::{self, ControlHeader, msg_type};

const SFU: &str = "203.0.113.9:3000";
const KEY: &str = "0123456789abcdef0123456789abcd";

fn server() -> RelayServer {
    RelayServer {
        rtp_addr: SFU.into(),
        rtcp_addr: SFU.into(),
        rtp_ipv6: String::new(),
        rtcp_ipv6: String::new(),
    }
}

fn info() -> GroupInfo {
    GroupInfo {
        group_id: "5551234567890".into(),
        name: "Team".into(),
        avatar: "https://a/x.jpg".into(),
        max_users: 8,
    }
}

fn setting(key: &str) -> GroupCallSetting {
    GroupCallSetting {
        servers: vec![server()],
        session: "S".repeat(40),
        zrtc_config: json!({
            "srtpKey": key,
            "groupcall": {
                "temporalNum": 1,
                "codec": 60,
                "spatialLayers": [
                    {"factorNum": 3, "factorDen": 8, "bitrateKbps": 100, "fps": 12},
                    {"factorNum": 1, "factorDen": 2, "bitrateKbps": 300, "fps": 12},
                    {"factorNum": 3, "factorDen": 4, "bitrateKbps": 700, "fps": 15}
                ]
            },
            "maxWidth": 1280, "maxHeight": 720
        }),
    }
}

fn invite(call_id: u32) -> GroupInvite {
    GroupInvite {
        call_id,
        host_call: 111_111_111,
        group_id: "77".into(),
        receiver_uid: 222_222_222,
        kind: CallKind::Video,
        setting: setting(KEY),
        members: vec![
            MemberInfo {
                uid: 111_111_111,
                name: "Host".into(),
                avatar: String::new(),
                in_call: true,
                muted: false,
                camera_on: true,
            },
            MemberInfo {
                uid: 333_333_333,
                name: "Third".into(),
                avatar: String::new(),
                in_call: false,
                muted: false,
                camera_on: false,
            },
        ],
        ping_interval_ms: Some(9000),
        group_name: "Team".into(),
        group_avatar: String::new(),
        inviter_name: "Host".into(),
    }
}

fn wire(call_id: u32) -> MemberStateWire {
    MemberStateWire {
        call_id,
        host_call: 9,
        user_id: 10,
        call_state: 3,
        muted: true,
        camera_on: false,
    }
}

// ---- signalling shapes -----------------------------------------------------------------------

#[test]
fn commands_map_to_the_bundle_paths() {
    for c in GroupCommand::ALL {
        assert_eq!(GroupCommand::from_code(c.code()).unwrap(), c);
        assert_eq!(c.api_id(), u32::from(c.code()));
        assert!(c.path().starts_with("/api/voicecall/group/"), "{c:?}");
    }
    assert_eq!(
        GroupCommand::RequestCall.path(),
        "/api/voicecall/group/requestcall"
    );
    assert_eq!(GroupCommand::Ping.code(), 12097);
    assert_eq!(
        GroupCommand::ShareScreen.path(),
        "/api/voicecall/group/sharescreen"
    );
}

#[test]
fn request_call_shape() {
    let s = GroupSignal::RequestCall {
        call_id: 1_500_000_000,
        info: info(),
        invitees: vec!["100".into(), "200".into()],
    };
    assert_eq!(
        s.http_params(),
        concat!(
            r#"{"groupId":"5551234567890","callId":1500000000,"typeRequest":1,"#,
            r#""data":"{\"extraData\":\"\",\"groupAvatar\":\"https://a/x.jpg\",\"groupId\":\"5551234567890\",\"groupName\":\"Team\",\"maxUsers\":8,\"noiseId\":\"[\\\"100\\\",\\\"200\\\"]\\n\"}\n","#,
            r#""partners":"[\"100\",\"200\"]\n"}"#
        )
    );
}

#[test]
fn request_answer_and_end_shapes() {
    let req = GroupSignal::Request {
        call_id: 5,
        kind: CallKind::Voice,
        info: info(),
        host_call: 9,
        session: "sess".into(),
        server: server(),
        invitees: vec!["100".into()],
    };
    let v: Value = serde_json::from_str(&req.http_params()).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    let mut want = vec![
        "callId", "callType", "data", "session", "partners", "groupId",
    ];
    want.sort_unstable();
    let mut got = keys.clone();
    got.sort_unstable();
    assert_eq!(got, want);
    assert!(
        req.http_params()
            .starts_with(r#"{"callId":5,"callType":0,"data":"#)
    );
    let data: Value = serde_json::from_str(v["data"].as_str().unwrap()).unwrap();
    assert_eq!(data["rtpAddress"], SFU);
    let inner: Value = serde_json::from_str(data["data"].as_str().unwrap()).unwrap();
    assert_eq!(inner["hostCall"], 9);
    assert_eq!(inner["noiseId"], json!(["100"]));

    let ans = GroupSignal::Answer {
        call_id: 5,
        kind: CallKind::Video,
        host_call: 9,
        group_id: 77,
        status: 0,
    };
    assert_eq!(
        ans.http_params(),
        r#"{"callId":5,"hostCall":9,"data":"{\"callType\":1,\"codec\":\"\",\"extendData\":\"\",\"groupId\":77,\"status\":0}\n"}"#
    );
    let end = GroupSignal::EndCall {
        call_id: 5,
        kind: CallKind::Voice,
        host_call: 9,
        group_id: 0,
        duration_s: 61,
        status: 0,
    };
    assert_eq!(
        end.http_params(),
        r#"{"callId":5,"hostCall":9,"data":"{\"callType\":0,\"duration\":61,\"extraData\":\"\",\"groupId\":0,\"status\":0}\n"}"#
    );
    let ring = GroupSignal::RingRing {
        call_id: 5,
        host_call: 9,
    };
    assert_eq!(
        ring.http_params(),
        r#"{"callId":5,"hostCall":9,"data":"{\"callType\":1,\"extraData\":\"\",\"status\":1}\n"}"#
    );
    let fin = GroupSignal::Finish {
        call_id: 5,
        kind: CallKind::Video,
        host_call: 9,
        duration_s: 3,
        status: 50,
        join_time_ms: 1_700_000_000_000,
        rx_packets: 10,
        tx_packets: 20,
    };
    assert_eq!(
        fin.http_params(),
        r#"{"callId":5,"callType":1,"data":"{\"Codec\":[\"opus/16000/1\",\"20\"],\"RxTotalPkt\":10,\"TxTotalPkt\":20,\"sysInfo\":\"zalor\"}","duration":3,"hostCall":9,"status":50,"joinTime":1700000000000}"#
    );
}

#[test]
fn state_signals_use_lower_case_keys_and_inverse_video_state() {
    assert_eq!(
        GroupSignal::Ping(wire(5)).http_params(),
        r#"{"callId":5,"hostCall":9,"userId":10,"callstate":3,"audiostate":1,"videostate":1}"#
    );
    let mut w = wire(5);
    w.muted = false;
    w.camera_on = true;
    assert_eq!(
        GroupSignal::Broadcast(w).http_params(),
        r#"{"callId":5,"hostCall":9,"userId":10,"callstate":3,"audiostate":0,"videostate":0}"#
    );
    assert_eq!(GroupSignal::Broadcast(w).command(), GroupCommand::Broadcast);
}

#[test]
fn screen_share_and_join_shapes() {
    let s = GroupSignal::ShareScreen {
        state: wire(5),
        sharing: true,
        share_screen_id: 0,
    };
    assert_eq!(
        s.http_params(),
        r#"{"userId":10,"callId":5,"hostCall":9,"status":1,"audiostate":1,"videostate":1,"data":"{\"shareScreenId\":0}\n"}"#
    );
    let j = GroupSignal::Join {
        state: wire(5),
        user: "10".into(),
        status: 1,
        src_join_call: 0,
        data: String::new(),
    };
    assert_eq!(
        j.http_params(),
        r#"{"userId":10,"callId":5,"hostCall":9,"status":1,"srcJoinCall":0,"audiostate":1,"videostate":1,"data":""}"#
    );
    assert_eq!(
        share_screen_id(&json!({"params": "{\"shareScreenId\":444}"})),
        444
    );
    assert_eq!(ping_error(&json!({"data": "{\"error\":-3}"})), -3);
}

#[test]
fn request_call_response_reads_nested_settings_and_pairs_invitees() {
    let data = json!({
        "status": 0,
        "data": json!({
            "hostCall": 111,
            "callId": 1_500_000_001u32,
            "groupId": 42,
            "interval": 9,
            "callSetting": setting(KEY).to_value().to_string(),
            "toId": "[222,333]",
            "noise": ["200", "100"],
        }).to_string(),
    });
    let r = GroupRequestCallResponse::parse(&data);
    assert!(r.is_ok());
    assert_eq!(r.host_call, 111);
    assert_eq!(r.call_id, Some(1_500_000_001));
    assert_eq!(r.group_id, Some(42));
    assert_eq!(r.ping_interval_ms, Some(9000));
    assert_eq!(r.setting.servers, vec![server()]);
    assert_eq!(r.setting.srtp_key(), KEY);
    assert_eq!(r.to_ids, vec![222, 333]);
    let pairs = r.invitee_map(&["100".into(), "200".into()]);
    assert_eq!(pairs, vec![(222, "200".into()), (333, "100".into())]);
    let bad = GroupRequestCallResponse::parse(&json!({"status": 1, "msg": "no"}));
    assert!(!bad.is_ok());
}

#[test]
fn group_controls_round_trip() {
    let inv = invite(1_600_000_000);
    let ctl = GroupControl::Request(Box::new(inv.clone()));
    let (act, data) = ctl.to_act_data();
    assert_eq!(act, "group_request");
    let back = GroupControl::parse(&act, &data).unwrap();
    assert_eq!(back, ctl);
    // The receiver itself is not a member.
    let mut with_me = data.clone();
    with_me["partnerInfo"]
        .as_array_mut()
        .unwrap()
        .push(json!({"userId": 222_222_222, "name": "me", "callState": 3}));
    let GroupControl::Request(parsed) = GroupControl::parse(&act, &with_me).unwrap() else {
        panic!()
    };
    assert_eq!(parsed.members.len(), 2);
    for c in [
        GroupControl::Answer {
            call_id: Some(1),
            who: 5,
            status: 0,
        },
        GroupControl::Broadcast {
            call_id: Some(1),
            who: 5,
            in_call: true,
            muted: true,
            camera_on: false,
        },
        GroupControl::Cancel {
            call_id: None,
            who: 5,
        },
    ] {
        let (a, d) = c.to_act_data();
        assert_eq!(GroupControl::parse(&a, &d).unwrap(), c);
    }
    // The 1-1 parser hands group controls on untouched.
    let v = VoipControl::parse("group_answer", &json!({"id": 1, "userId": 5})).unwrap();
    assert!(matches!(v.control, CallControl::Group { .. }));
}

// ---- the state machine ----------------------------------------------------------------------

fn drain(e: &mut GroupCallEngine) -> Vec<GroupOutput> {
    std::iter::from_fn(|| e.poll_output()).collect()
}

fn signals(out: &[GroupOutput]) -> Vec<GroupCommand> {
    out.iter()
        .filter_map(|o| match o {
            GroupOutput::Signal(s) => Some(s.command()),
            _ => None,
        })
        .collect()
}

fn last_members(out: &[GroupOutput]) -> Option<Vec<(Option<u32>, String, MemberState)>> {
    out.iter().rev().find_map(|o| match o {
        GroupOutput::Event(GroupEvent::Members { members, .. }) => Some(
            members
                .iter()
                .map(|m| (m.uid, m.name.clone(), m.state))
                .collect(),
        ),
        _ => None,
    })
}

fn ended(out: &[GroupOutput]) -> Option<GroupEndReason> {
    out.iter().find_map(|o| match o {
        GroupOutput::Event(GroupEvent::Ended { reason, .. }) => Some(reason.clone()),
        _ => None,
    })
}

fn invitees() -> Vec<Invitee> {
    vec![
        Invitee {
            zalo_id: "100".into(),
            name: "An".into(),
            avatar: String::new(),
        },
        Invitee {
            zalo_id: "200".into(),
            name: "Binh".into(),
            avatar: String::new(),
        },
    ]
}

#[test]
#[allow(clippy::too_many_lines)] // one call from start to end
fn outgoing_call_rings_connects_and_tracks_members() {
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.dial(info(), invitees(), CallKind::Video, 1_500_000_000, t0)
        .unwrap();
    let out = drain(&mut e);
    assert_eq!(signals(&out), vec![GroupCommand::RequestCall]);
    assert_eq!(e.phase(), Some(GroupPhase::Calling));
    assert_eq!(
        last_members(&out).unwrap(),
        vec![
            (None, "An".into(), MemberState::Calling),
            (None, "Binh".into(), MemberState::Calling)
        ]
    );
    // The server's answer: SFU, session, our UID; toId/noise pair the invitees.
    let answer = json!({"data": json!({
        "hostCall": 111, "callSetting": setting(KEY).to_value().to_string(),
        "toId": [222, 333], "noise": ["100", "200"], "interval": 9
    }).to_string()});
    e.on_response(GroupCommand::RequestCall, &answer, t0);
    let out = drain(&mut e);
    assert!(matches!(
        &out[..],
        [
            GroupOutput::Event(GroupEvent::Members { .. }),
            GroupOutput::Media(GroupMediaCommand::Negotiate(p)),
            GroupOutput::Media(GroupMediaCommand::Prepare)
        ] if p.local_uid == 111 && p.host && p.camera_on
    ));
    assert_eq!(
        last_members(&out).unwrap(),
        vec![
            (Some(222), "An".into(), MemberState::Calling),
            (Some(333), "Binh".into(), MemberState::Calling)
        ]
    );
    e.on_prepared(Some(server()), t0);
    let out = drain(&mut e);
    assert_eq!(
        signals(&out),
        vec![GroupCommand::Request, GroupCommand::Broadcast]
    );
    assert!(out.contains(&GroupOutput::Media(GroupMediaCommand::Start)));
    // Zalo rings them; one answers.
    e.on_control(
        GroupControl::RingRing {
            call_id: Some(1_500_000_000),
            who: 222,
        },
        false,
        t0,
    );
    assert_eq!(e.phase(), Some(GroupPhase::Ringing));
    e.on_control(
        GroupControl::Answer {
            call_id: Some(1_500_000_000),
            who: 222,
            status: 0,
        },
        false,
        t0,
    );
    let out = drain(&mut e);
    assert_eq!(e.phase(), Some(GroupPhase::Connected));
    // Our state again for the newcomer, and once more 2 s later.
    assert!(signals(&out).contains(&GroupCommand::Broadcast));
    e.handle_timeout(t0 + Duration::from_secs(2));
    assert_eq!(signals(&drain(&mut e)), vec![GroupCommand::Broadcast]);
    // The ping every `interval`.
    e.handle_timeout(t0 + Duration::from_secs(9));
    assert_eq!(signals(&drain(&mut e)), vec![GroupCommand::Ping]);
    // Mute and camera go out as broadcasts and media commands.
    e.set_muted(true);
    e.set_camera(false);
    let out = drain(&mut e);
    assert!(out.contains(&GroupOutput::Media(GroupMediaCommand::Mute(true))));
    assert!(out.contains(&GroupOutput::Media(GroupMediaCommand::Camera(false))));
    assert_eq!(
        signals(&out),
        vec![GroupCommand::Broadcast, GroupCommand::Broadcast]
    );
    // A broadcast of the other member; then the SFU's room list drops 222.
    e.on_control(
        GroupControl::Broadcast {
            call_id: Some(1_500_000_000),
            who: 333,
            in_call: true,
            muted: true,
            camera_on: true,
        },
        false,
        t0,
    );
    e.on_roster(&[333], t0);
    let out = drain(&mut e);
    assert_eq!(
        last_members(&out).unwrap(),
        vec![
            (Some(222), "An".into(), MemberState::Left),
            (Some(333), "Binh".into(), MemberState::InCall)
        ]
    );
    let m = e.members();
    assert!(m[1].muted && m[1].camera_on);
    // The last one leaves: we leave too, with 12438 + 12446.
    e.on_member_left(333, t0 + Duration::from_secs(30));
    let out = drain(&mut e);
    assert_eq!(
        signals(&out),
        vec![GroupCommand::EndCall, GroupCommand::Finish]
    );
    assert_eq!(ended(&out), Some(GroupEndReason::Alone));
    assert!(out.contains(&GroupOutput::Media(GroupMediaCommand::Stop)));
    assert!(!e.is_active());
}

#[test]
fn nobody_answers_and_the_call_is_cancelled() {
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.dial(info(), invitees(), CallKind::Voice, 7, t0).unwrap();
    let answer = json!({"hostCall": 111, "callSetting": setting("").to_value(), "status": 0});
    e.on_response(GroupCommand::RequestCall, &answer, t0);
    e.on_prepared(Some(server()), t0);
    drain(&mut e);
    e.handle_timeout(t0 + Duration::from_mins(1));
    let out = drain(&mut e);
    assert_eq!(signals(&out), vec![GroupCommand::Cancel]);
    assert_eq!(ended(&out), Some(GroupEndReason::NoAnswer));
}

#[test]
fn refused_request_ends_without_media() {
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.dial(info(), invitees(), CallKind::Voice, 7, t0).unwrap();
    drain(&mut e);
    e.on_response(
        GroupCommand::RequestCall,
        &json!({"status": -1, "msg": "x"}),
        t0,
    );
    let out = drain(&mut e);
    assert!(signals(&out).is_empty());
    assert!(matches!(
        ended(&out),
        Some(GroupEndReason::RequestFailed { status: -1, .. })
    ));
}

#[test]
fn incoming_answer_decline_and_join_later() {
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    let inv = invite(1_600_000_000);
    e.on_control(GroupControl::Request(Box::new(inv.clone())), false, t0);
    let out = drain(&mut e);
    assert_eq!(signals(&out), vec![GroupCommand::RingRing]);
    assert!(matches!(
        &out[1],
        GroupOutput::Event(GroupEvent::Incoming(_))
    ));
    assert_eq!(e.phase(), Some(GroupPhase::Incoming));
    assert_eq!(
        last_members(&out).unwrap(),
        vec![
            (Some(111_111_111), "Host".into(), MemberState::InCall),
            (Some(333_333_333), "Third".into(), MemberState::Ringing)
        ]
    );
    // Decline: 12436 status 3, and the call stays joinable.
    e.reject(t0).unwrap();
    let out = drain(&mut e);
    let GroupOutput::Signal(GroupSignal::Answer { status: 3, .. }) = &out[0] else {
        panic!("{out:?}")
    };
    assert_eq!(ended(&out), Some(GroupEndReason::Declined));
    assert!(out.iter().any(
        |o| matches!(o, GroupOutput::Event(GroupEvent::Ongoing(i)) if i.call_id == inv.call_id)
    ));
    assert_eq!(e.ongoing().len(), 1);
    // Join later: the accept path.
    e.join(inv.call_id, false, t0 + Duration::from_secs(5))
        .unwrap();
    let out = drain(&mut e);
    assert!(
        out.iter()
            .any(|o| matches!(o, GroupOutput::Event(GroupEvent::OngoingGone { .. })))
    );
    assert!(out.iter().any(|o| matches!(o, GroupOutput::Media(GroupMediaCommand::Negotiate(p)) if !p.host && p.local_uid == 222_222_222 && !p.camera_on)));
    assert_eq!(e.phase(), Some(GroupPhase::Connecting));
    e.on_prepared(Some(server()), t0 + Duration::from_secs(5));
    let out = drain(&mut e);
    assert_eq!(
        signals(&out),
        vec![GroupCommand::Answer, GroupCommand::Broadcast]
    );
    let GroupOutput::Signal(GroupSignal::Answer { status: 0, .. }) = out
        .iter()
        .find(|o| matches!(o, GroupOutput::Signal(GroupSignal::Answer { .. })))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(e.phase(), Some(GroupPhase::Connected));
    // The host kicks us (the SFU's cmd 3 about our UID).
    e.on_removed(true, t0 + Duration::from_secs(9));
    let out = drain(&mut e);
    assert_eq!(ended(&out), Some(GroupEndReason::Removed { kicked: true }));
    assert!(signals(&out).is_empty());
}

#[test]
fn incoming_call_taken_elsewhere_or_cancelled() {
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.on_control(GroupControl::Request(Box::new(invite(5))), false, t0);
    drain(&mut e);
    e.on_control(
        GroupControl::Answer {
            call_id: Some(5),
            who: 222_222_222,
            status: 0,
        },
        false,
        t0,
    );
    let out = drain(&mut e);
    assert_eq!(ended(&out), Some(GroupEndReason::HandledElsewhere));
    assert!(e.ongoing().is_empty());

    e.on_control(GroupControl::Request(Box::new(invite(6))), false, t0);
    drain(&mut e);
    e.on_control(
        GroupControl::Cancel {
            call_id: Some(6),
            who: 111_111_111,
        },
        false,
        t0,
    );
    let out = drain(&mut e);
    assert_eq!(ended(&out), Some(GroupEndReason::Missed));
    assert!(e.ongoing().is_empty(), "a cancelled call cannot be joined");
}

#[test]
fn busy_offers_the_call_and_it_expires() {
    let t0 = Instant::now();
    let cfg = GroupCallConfig::default();
    let mut e = GroupCallEngine::new(cfg);
    e.on_control(GroupControl::Request(Box::new(invite(8))), true, t0);
    let out = drain(&mut e);
    assert!(signals(&out).is_empty(), "no ringing while in a 1-1 call");
    assert!(matches!(
        &out[..],
        [GroupOutput::Event(GroupEvent::Ongoing(_))]
    ));
    assert!(!e.is_active());
    // News of the call keeps it alive; silence expires it.
    e.on_control(
        GroupControl::Broadcast {
            call_id: Some(8),
            who: 1,
            in_call: true,
            muted: false,
            camera_on: false,
        },
        false,
        t0 + Duration::from_mins(5),
    );
    e.handle_timeout(t0 + cfg.ongoing_ttl);
    assert_eq!(e.ongoing().len(), 1);
    e.handle_timeout(t0 + Duration::from_mins(5) + cfg.ongoing_ttl);
    let out = drain(&mut e);
    assert!(matches!(
        &out[..],
        [GroupOutput::Event(GroupEvent::OngoingGone { call_id: 8 })]
    ));
}

#[test]
fn unknown_uids_replace_invitees_and_ping_errors_need_idle_media() {
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.dial(info(), invitees()[..1].to_vec(), CallKind::Voice, 7, t0)
        .unwrap();
    e.on_response(
        GroupCommand::RequestCall,
        &json!({"hostCall": 111, "callSetting": setting("").to_value()}),
        t0,
    );
    e.on_prepared(Some(server()), t0);
    drain(&mut e);
    // A single invitee: the first UID that shows up is them.
    e.on_member_audio(444, t0);
    let out = drain(&mut e);
    assert_eq!(
        last_members(&out).unwrap(),
        vec![(Some(444), "An".into(), MemberState::InCall)]
    );
    // A ping error while media flows is ignored; after 10 s of silence it ends the call.
    e.note_media(t0);
    e.on_response(
        GroupCommand::Ping,
        &json!({"error": -1}),
        t0 + Duration::from_secs(1),
    );
    assert!(e.is_active());
    e.on_response(
        GroupCommand::Ping,
        &json!({"error": -1}),
        t0 + Duration::from_secs(11),
    );
    let out = drain(&mut e);
    assert_eq!(ended(&out), Some(GroupEndReason::PingFailed));
    assert_eq!(
        signals(&out),
        vec![GroupCommand::EndCall, GroupCommand::Finish]
    );
}

#[test]
fn invite_more_members() {
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.on_control(GroupControl::Request(Box::new(invite(9))), false, t0);
    e.answer(true, t0).unwrap();
    e.on_prepared(Some(server()), t0);
    drain(&mut e);
    e.invite(
        vec![Invitee {
            zalo_id: "900".into(),
            name: "New".into(),
            avatar: String::new(),
        }],
        t0,
    )
    .unwrap();
    let out = drain(&mut e);
    let GroupOutput::Signal(s @ GroupSignal::AddUser { .. }) = &out[0] else {
        panic!("{out:?}")
    };
    let v: Value = serde_json::from_str(&s.http_params()).unwrap();
    assert_eq!(v["partners"], "[\"900\"]\n");
    assert_eq!(v["hostCall"], 111_111_111);
    assert_eq!(
        last_members(&out).unwrap().last().unwrap(),
        &(None, "New".into(), MemberState::Calling)
    );
    // Someone already being rung is not rung twice.
    e.invite(
        vec![Invitee {
            zalo_id: "900".into(),
            name: "New".into(),
            avatar: String::new(),
        }],
        t0,
    )
    .unwrap();
    assert!(drain(&mut e).is_empty());
}

// ---- media session --------------------------------------------------------------------------

fn sfu_addr() -> SocketAddr {
    SFU.parse().unwrap()
}

fn params(key: &str) -> GroupMediaParams {
    GroupMediaParams {
        call_id: 5,
        host_call: 111,
        local_uid: 222,
        host: false,
        kind: CallKind::Video,
        setting: setting(key),
        muted: false,
        camera_on: true,
    }
}

fn reply(cmd: u16, sub: u8, uid: u32, data: &[u8]) -> Vec<u8> {
    let mut h = ControlHeader::new(cmd);
    h.msg_type = msg_type::SERVER_REPLY;
    h.uid = uid;
    h.sub_cmd = sub;
    let mut b = h.build().to_vec();
    b.extend_from_slice(data);
    b
}

fn init_reply(res: u32, token: u32) -> Vec<u8> {
    let mut d = res.to_le_bytes().to_vec();
    if res == 0 {
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&token.to_le_bytes());
    }
    reply(zrtp::command::INIT_CALL_CALLEE, 4, 222, &d)
}

fn events(s: &mut GroupSession) -> Vec<GroupMediaEvent> {
    std::iter::from_fn(|| s.poll_event()).collect()
}

fn transmits(s: &mut GroupSession) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| s.poll_transmit())
        .map(|t| t.data)
        .collect()
}

fn started(key: &str, t0: Instant) -> GroupSession {
    let mut s = GroupSession::new(&params(key), GroupMediaConfig::default(), 100, 1000).unwrap();
    s.set_wall_clock(t0, 1.7e12);
    s.prepare(t0);
    transmits(&mut s);
    s.handle_datagram(sfu_addr(), &init_reply(0, 0xabcd), t0);
    assert_eq!(
        events(&mut s),
        vec![GroupMediaEvent::Prepared(Some(server()))]
    );
    s.start(t0);
    s
}

#[test]
fn init_tries_the_next_layout_after_a_refusal() {
    let t0 = Instant::now();
    let mut s = GroupSession::new(&params(KEY), GroupMediaConfig::default(), 1, 1).unwrap();
    s.prepare(t0);
    let first = transmits(&mut s);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0][20], 4, "layout 'zero' is sub 4");
    s.handle_datagram(sfu_addr(), &init_reply(7, 0), t0);
    let second = transmits(&mut s);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0][20], 6, "layout 'sub6' next");
    // A stranger's packet is ignored.
    s.handle_datagram("198.51.100.1:3000".parse().unwrap(), &init_reply(0, 1), t0);
    assert!(events(&mut s).is_empty());
    s.handle_datagram(sfu_addr(), &init_reply(0, 77), t0);
    assert_eq!(
        events(&mut s),
        vec![GroupMediaEvent::Prepared(Some(server()))]
    );
    s.start(t0);
    let out = transmits(&mut s);
    // ZaviPing (cmd 0x33) with our token, and the layer table (cmd 32 sub 12).
    assert_eq!(
        u16::from_le_bytes([out[0][18], out[0][19]]),
        zrtp::command::INIT_ZAVI_PING
    );
    assert_eq!(
        u32::from_le_bytes([out[0][14], out[0][15], out[0][16], out[0][17]]),
        77
    );
    assert!(out.iter().any(|p| p[18] == 32 && p[20] == 12));
}

#[test]
fn no_answer_gives_up_after_the_retries() {
    let t0 = Instant::now();
    let mut s = GroupSession::new(&params(KEY), GroupMediaConfig::default(), 1, 1).unwrap();
    s.prepare(t0);
    let mut t = t0;
    for _ in 0..5 {
        t += Duration::from_secs(1);
        s.handle_timeout(t);
    }
    assert_eq!(transmits(&mut s).len(), 3);
    assert_eq!(events(&mut s), vec![GroupMediaEvent::Prepared(None)]);
}

fn member_audio(key: Option<&srtp::SessionKeys>, ssrc: u32, seq: u16, level: i32) -> Vec<u8> {
    let h = GroupAudioRtpHeader {
        seq,
        ts: u32::from(seq) * 320,
        ssrc,
        marker: false,
        pt: 112,
        capture_ms: 0.0,
        level,
    }
    .build();
    let opus = [0xf8, 0xff, 0xfe, seq as u8];
    let rtp = match key {
        Some(k) => srtp::protect_rtp(&h, &opus, k, seq, ssrc, 0, false).unwrap(),
        None => [&h[..], &opus].concat(),
    };
    [&[msg_type::AUDIO_RTP_DOWN][..], &rtp].concat()
}

#[test]
fn members_audio_is_decrypted_per_ssrc_and_speaking_is_detected() {
    let t0 = Instant::now();
    let mut s = started(KEY, t0);
    let keys = srtp::session_keys(srtp::master_from_sess_id(KEY.as_bytes()).unwrap()).unwrap();
    let mut ev = Vec::new();
    for i in 0..6u16 {
        let at = t0 + Duration::from_millis(20 * u64::from(i));
        s.handle_datagram(sfu_addr(), &member_audio(Some(&keys), 333, 500 + i, 40), at);
        s.handle_datagram(sfu_addr(), &member_audio(Some(&keys), 444, 9 + i, 127), at);
        ev.extend(events(&mut s));
    }
    // Our own packets coming back, and a wrong key, are dropped.
    s.handle_datagram(sfu_addr(), &member_audio(Some(&keys), 222, 1, 40), t0);
    s.handle_datagram(sfu_addr(), &member_audio(None, 555, 1, 40), t0);
    assert!(events(&mut s).is_empty());
    assert!(ev.contains(&GroupMediaEvent::MemberAudio(333)));
    assert!(ev.contains(&GroupMediaEvent::MemberAudio(444)));
    assert!(ev.contains(&GroupMediaEvent::Speaking { uid: 333, on: true }));
    assert!(
        !ev.iter()
            .any(|e| matches!(e, GroupMediaEvent::Speaking { uid: 444, .. }))
    );
    let audio: Vec<(u32, u32, Vec<u8>)> = ev
        .iter()
        .filter_map(|e| match e {
            GroupMediaEvent::Audio {
                ssrc,
                index,
                payload,
            } => Some((*ssrc, *index, payload.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(audio.len(), 12);
    assert_eq!(audio[0], (333, 500, vec![0xf8, 0xff, 0xfe, 0xf4]));
    // Speaking stops 600 ms after the last loud packet.
    let later = t0 + Duration::from_millis(800);
    s.handle_datagram(sfu_addr(), &member_audio(Some(&keys), 333, 520, 127), later);
    assert!(events(&mut s).contains(&GroupMediaEvent::Speaking {
        uid: 333,
        on: false
    }));
    assert_eq!(s.stats().members_heard, 2);
}

#[test]
fn plain_rtp_when_there_is_no_srtp_key_and_room_updates() {
    let t0 = Instant::now();
    let mut s = started("", t0);
    assert!(s.is_plain());
    transmits(&mut s);
    s.handle_datagram(sfu_addr(), &member_audio(None, 333, 1, 30), t0);
    assert!(
        events(&mut s)
            .iter()
            .any(|e| matches!(e, GroupMediaEvent::Audio { ssrc: 333, .. }))
    );
    // Our audio goes out plain, with the level and capture-time extensions.
    s.send_audio(&[1, 2, 3], 33, t0);
    let out = transmits(&mut s);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0][0], msg_type::AUDIO_RTP);
    let rtp = &out[0][5..];
    assert_eq!(rtp_audio_level(rtp), Some(33));
    assert_eq!(&rtp[rtp.len() - 3..], &[1, 2, 3]);
    // Room list (cmd 50) and someone leaving (cmd 3).
    let uids: Vec<u8> = [222u32, 333, 444]
        .iter()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    s.handle_datagram(
        sfu_addr(),
        &reply(zrtp::command::ROOM_UPDATED, 0, 222, &uids),
        t0,
    );
    s.handle_datagram(
        sfu_addr(),
        &reply(zrtp::command::END_CALL, 0, 444, &5u32.to_le_bytes()),
        t0,
    );
    s.handle_datagram(
        sfu_addr(),
        &reply(zrtp::command::END_CALL, 2, 222, &5u32.to_le_bytes()),
        t0,
    );
    assert_eq!(
        events(&mut s),
        vec![
            GroupMediaEvent::Roster(vec![333, 444]),
            GroupMediaEvent::MemberLeft(444),
            GroupMediaEvent::Removed { kicked: true }
        ]
    );
}

#[test]
fn our_video_is_paced_and_members_video_is_requested() {
    let t0 = Instant::now();
    let mut s = started(KEY, t0);
    transmits(&mut s);
    let frame: Vec<u8> = [&[0u8, 0, 0, 1, 0x65][..], &vec![7u8; 20_000]].concat();
    let n = s.send_video_frame(&frame, true, t0);
    assert!(n > 8);
    assert_eq!(transmits(&mut s).len(), 8, "the first burst only");
    s.handle_timeout(t0 + Duration::from_millis(1));
    let rest = transmits(&mut s);
    assert!(!rest.is_empty() && rest.iter().all(|p| p[0] == msg_type::VIDEO_RTP));
    // A member's video packet: decrypted, handed on, and its layer requested.
    let keys = srtp::session_keys(srtp::master_from_sess_id(KEY.as_bytes()).unwrap()).unwrap();
    let mut h = [0u8; 12];
    h[0] = 0x80;
    h[1] = 0x80 | 0x62;
    h[2..4].copy_from_slice(&7u16.to_be_bytes());
    h[8..12].copy_from_slice(&333u32.to_be_bytes());
    let rtp = srtp::protect_rtp(&h, &[0, 0, 0, 1, 0x67, 1], &keys, 7, 333, 0, false).unwrap();
    s.handle_datagram(
        sfu_addr(),
        &[&[msg_type::VIDEO_DOWN][..], &rtp].concat(),
        t0,
    );
    let ev = events(&mut s);
    assert!(
        matches!(&ev[..], [GroupMediaEvent::Video(p)] if p.ssrc == 333 && p.marker && p.pt == 98)
    );
    let out = transmits(&mut s);
    assert!(
        out.iter().any(|p| p[18] == 32 && p[20] == 13),
        "VidQual request"
    );
    // The camera off: nothing is sent.
    s.set_camera(false);
    assert_eq!(s.send_video_frame(&frame, false, t0), 0);
    // Stop says EndCall once.
    s.stop();
    let out = transmits(&mut s);
    assert_eq!(out.len(), 1);
    assert_eq!(
        u16::from_le_bytes([out[0][18], out[0][19]]),
        zrtp::command::END_CALL
    );
}

#[test]
fn only_the_pictures_on_screen_are_asked_for_and_the_departed_are_forgotten() {
    let t0 = Instant::now();
    let mut s = started(KEY, t0);
    transmits(&mut s);
    // `(uid, quality)` of the last `VidQual` request sent.
    let asked = |s: &mut GroupSession| {
        transmits(s)
            .iter()
            .rfind(|p| p[18] == 32 && p[20] == 13)
            .map(|p| vid_qual(p))
    };
    s.set_view(&[(333, 160), (222, 1280), (444, 160)], t0);
    let sent = asked(&mut s).expect("asked");
    assert_eq!(uids(&sent), [333, 222, 444], "the speaker first");
    assert_ne!(sent[0].1, sent[1].1, "by size");
    s.set_view(&[(222, 1280)], t0);
    assert_eq!(uids(&asked(&mut s).unwrap()), [222]);
    s.set_view(&[(222, 1280)], t0);
    assert_eq!(asked(&mut s), None, "nothing changed");
    s.set_view(&[(333, 640), (222, 640)], t0);
    transmits(&mut s);
    s.set_weak(true, t0);
    let weak = asked(&mut s).unwrap();
    assert_eq!(uids(&weak), [333], "only the speaker on a hopeless link");
    // People come and go: nothing of the departed is kept, and there is a limit.
    for uid in 1000..1600 {
        s.handle_datagram(sfu_addr(), &video_from(uid), t0);
    }
    assert!(s.tracked() <= zalo_call::group_media::MAX_MEMBERS);
    for uid in 1000..1600 {
        s.handle_datagram(
            sfu_addr(),
            &reply(zrtp::command::END_CALL, 0, uid, &5u32.to_le_bytes()),
            t0,
        );
    }
    assert!(s.tracked() <= 2, "{}", s.tracked());
}

/// The entries of a `VidQual` request: the u16 string at its end, `count, (uid, id)*`.
fn vid_qual(p: &[u8]) -> Vec<(u32, u8)> {
    (0..=64)
        .find_map(|n: usize| {
            let at = p.len().checked_sub(1 + 5 * n)?;
            let len = u16::from_le_bytes([p[at - 2], p[at - 1]]);
            (usize::from(len) == 1 + 5 * n && usize::from(p[at]) == n).then(|| {
                p[at + 1..]
                    .chunks(5)
                    .map(|e| (u32::from_le_bytes([e[0], e[1], e[2], e[3]]), e[4]))
                    .collect()
            })
        })
        .expect("a VidQual body")
}

fn uids(entries: &[(u32, u8)]) -> Vec<u32> {
    entries.iter().map(|e| e.0).collect()
}

fn video_from(uid: u32) -> Vec<u8> {
    let keys = srtp::session_keys(srtp::master_from_sess_id(KEY.as_bytes()).unwrap()).unwrap();
    let mut h = [0u8; 12];
    h[0] = 0x80;
    h[1] = 0x80 | 0x62;
    h[2..4].copy_from_slice(&7u16.to_be_bytes());
    h[8..12].copy_from_slice(&uid.to_be_bytes());
    let rtp = srtp::protect_rtp(&h, &[0, 0, 0, 1, 0x67, 1], &keys, 7, uid, 0, false).unwrap();
    [&[msg_type::VIDEO_DOWN][..], &rtp].concat()
}

#[test]
fn video_plan_and_helpers() {
    let plan = group_video_plan(&setting(KEY).zrtc_config).unwrap();
    assert_eq!(plan.rows.len(), 3);
    assert_eq!((plan.encode().width, plan.encode().height), (640, 360));
    assert_eq!(plan.encode().kbps, 300);
    assert_eq!(plan.send()[0].id, 0);
    assert_eq!(plan.quality_for(0), 0);
    assert_eq!(plan.quality_for(400), 3);
    assert_eq!(plan.quality_for(2000), 6);
    assert!(group_video_plan(&json!({})).is_none());
    // SVC units are dropped.
    let au = [
        0, 0, 0, 1, 0x0e, 1, 0, 0, 0, 1, 0x65, 2, 0, 0, 0, 1, 0x14, 3,
    ];
    assert_eq!(strip_svc(&au), vec![0, 0, 0, 1, 0x65, 2]);
    assert_eq!(pcm_level(&[0; 320]), 127);
    assert!(pcm_level(&[16_000; 320]) < 10);
}

fn card(call_id: u32) -> GroupCard {
    GroupCard {
        call_id,
        host_call: 111_111_111,
        group_id: "77".into(),
        group_name: String::new(),
        kind: CallKind::Voice,
        me: "10".into(),
        data: r#"{"groupId":7}"#.into(),
    }
}

fn join_answer() -> Value {
    json!({
        "status": 0, "hostCall": 111_111_111, "userId": 222_222_222, "interval": 5000,
        "callSetting": setting(KEY).to_value(),
    })
}

#[test]
fn a_call_known_from_its_chat_card_is_joined_with_12043() {
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.offer_card(card(5), t0);
    assert!(
        drain(&mut e)
            .iter()
            .any(|o| matches!(o, GroupOutput::Event(GroupEvent::Ongoing(i)) if i.call_id == 5))
    );
    // Still offered long after a rung call would have expired.
    e.handle_timeout(t0 + Duration::from_mins(30));
    assert_eq!(e.ongoing().len(), 1);
    e.join(5, false, t0).unwrap();
    let out = drain(&mut e);
    let sent = out
        .iter()
        .find_map(|o| match o {
            GroupOutput::Signal(s @ GroupSignal::Join { .. }) => Some(s.http_params()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        sent,
        r#"{"userId":10,"callId":5,"hostCall":111111111,"status":0,"srcJoinCall":101,"audiostate":0,"videostate":1,"data":"{\"groupId\":7}"}"#
    );
    assert_eq!(e.phase(), Some(GroupPhase::Connecting));
    e.on_response(GroupCommand::Join, &join_answer(), t0);
    let out = drain(&mut e);
    assert!(out.iter().any(|o| matches!(o, GroupOutput::Media(GroupMediaCommand::Negotiate(p)) if !p.host && p.local_uid == 222_222_222)));
    // No 12436 for a call that never rang here.
    e.on_prepared(Some(server()), t0);
    assert_eq!(signals(&drain(&mut e)), vec![GroupCommand::Broadcast]);
    assert_eq!(e.phase(), Some(GroupPhase::Connected));
}

#[test]
fn a_refused_join_is_offered_again_unless_the_call_is_over() {
    let t0 = Instant::now();
    for (status, left) in [(1, 1), (3, 0)] {
        let mut e = GroupCallEngine::new(GroupCallConfig::default());
        e.offer_card(card(5), t0);
        e.join(5, false, t0).unwrap();
        drain(&mut e);
        e.on_response(
            GroupCommand::Join,
            &json!({"status": status, "msg": "no"}),
            t0,
        );
        assert!(matches!(
            ended(&drain(&mut e)),
            Some(GroupEndReason::RequestFailed { .. })
        ));
        assert_eq!(e.ongoing().len(), left, "status {status}");
    }
    // The chat saying the call is over removes the offer.
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.offer_card(card(5), t0);
    e.end_card(5);
    assert!(e.ongoing().is_empty());
}

/// A call of ours, ringing An (222) and Binh (333), with the media up.
fn ringing_two(t0: Instant) -> GroupCallEngine {
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.dial(info(), invitees(), CallKind::Voice, 1_500_000_000, t0)
        .unwrap();
    let answer = json!({
        "hostCall": 111, "callSetting": setting(KEY).to_value().to_string(),
        "toId": [222, 333], "noise": ["100", "200"]
    });
    e.on_response(GroupCommand::RequestCall, &answer, t0);
    e.on_prepared(Some(server()), t0);
    drain(&mut e);
    e
}

fn answer_control(who: u32, status: i64) -> GroupControl {
    GroupControl::Answer {
        call_id: Some(1_500_000_000),
        who,
        status,
    }
}

fn states(e: &GroupCallEngine) -> Vec<MemberState> {
    e.members().iter().map(|m| m.state).collect()
}

#[test]
fn answers_that_are_not_a_join_name_why() {
    use zalo_call::group_call::MemberOutcome as O;
    let t0 = Instant::now();
    let mut e = ringing_two(t0);
    e.on_control(answer_control(222, 1), false, t0);
    assert_eq!(
        states(&e),
        vec![MemberState::Failed(O::Busy), MemberState::Calling]
    );
    // A late state broadcast does not bring them back to ringing.
    e.on_control(
        GroupControl::Broadcast {
            call_id: Some(1_500_000_000),
            who: 222,
            in_call: false,
            muted: false,
            camera_on: false,
        },
        false,
        t0,
    );
    assert_eq!(states(&e)[0], MemberState::Failed(O::Busy));
    // The last one declines: nobody is left, the call is over.
    e.on_control(answer_control(333, 3), false, t0);
    let out = drain(&mut e);
    assert_eq!(ended(&out), Some(GroupEndReason::NoAnswer));
    assert!(signals(&out).contains(&GroupCommand::Cancel));
}

#[test]
fn a_lost_connection_is_not_a_plain_leave() {
    use zalo_call::group_call::MemberOutcome as O;
    let t0 = Instant::now();
    let mut e = ringing_two(t0);
    e.on_control(answer_control(222, 0), false, t0);
    e.on_control(answer_control(333, 0), false, t0);
    e.on_control(
        GroupControl::EndCall {
            call_id: Some(1_500_000_000),
            who: 222,
            status: 1,
        },
        false,
        t0,
    );
    assert_eq!(
        states(&e),
        vec![MemberState::Failed(O::LostConnection), MemberState::InCall]
    );
}

#[test]
fn members_who_ring_too_long_get_an_outcome() {
    use zalo_call::group_call::MemberOutcome as O;
    let t0 = Instant::now();
    let mut e = ringing_two(t0);
    let at = t0 + Duration::from_secs(1);
    e.on_control(answer_control(222, 0), false, at);
    e.on_control(
        GroupControl::RingRing {
            call_id: Some(1_500_000_000),
            who: 333,
        },
        false,
        at,
    );
    drain(&mut e);
    e.handle_timeout(t0 + Duration::from_secs(59));
    assert_eq!(states(&e)[1], MemberState::Ringing);
    e.handle_timeout(t0 + Duration::from_secs(60));
    assert_eq!(states(&e)[1], MemberState::Failed(O::NoAnswer));
    assert_eq!(states(&e)[0], MemberState::InCall);
    // Ringing them again starts over.
    let mut again = invitees();
    again.remove(0);
    let later = t0 + Duration::from_secs(70);
    e.invite(again, later).unwrap();
    assert_eq!(states(&e)[1], MemberState::Calling);
    e.handle_timeout(later + Duration::from_secs(60));
    assert_eq!(states(&e)[1], MemberState::Failed(O::Unreachable));
}

#[test]
fn people_the_server_could_not_ring_are_named() {
    use zalo_call::group_call::MemberOutcome as O;
    let t0 = Instant::now();
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.dial(info(), invitees(), CallKind::Voice, 1_500_000_000, t0)
        .unwrap();
    let answer = json!({
        "hostCall": 111, "callSetting": setting(KEY).to_value().to_string(),
        "failedId": {"100": -101, "200": -102}
    });
    e.on_response(GroupCommand::RequestCall, &answer, t0);
    assert_eq!(
        states(&e),
        vec![
            MemberState::Failed(O::Blocked),
            MemberState::Failed(O::Unsupported)
        ]
    );
    drain(&mut e);
    // Nobody to ring: the call ends as soon as the media is up.
    e.on_prepared(Some(server()), t0);
    assert_eq!(ended(&drain(&mut e)), Some(GroupEndReason::NoAnswer));
}

#[test]
fn a_call_whose_media_does_not_follow_a_new_network_ends() {
    let t0 = Instant::now();
    let at = |s| t0 + Duration::from_secs(s);
    let moved = |follows: bool| {
        let mut e = ringing_two(t0);
        e.on_control(answer_control(222, 0), false, t0);
        e.note_media(at(1));
        e.network_moved(at(2));
        drain(&mut e);
        if follows {
            e.note_media(at(5));
        }
        e.handle_timeout(at(11));
        assert_eq!(ended(&drain(&mut e)), None, "too soon");
        e.handle_timeout(at(12));
        ended(&drain(&mut e))
    };
    assert_eq!(moved(false), Some(GroupEndReason::PingFailed));
    assert_eq!(moved(true), None);
    // Nothing was arriving before the change: nothing to wait for.
    let mut e = ringing_two(t0);
    e.on_control(answer_control(222, 0), false, t0);
    e.network_moved(at(2));
    drain(&mut e);
    e.handle_timeout(at(30));
    assert_eq!(ended(&drain(&mut e)), None);
}

#[test]
fn silence_alone_never_ends_a_group_call() {
    let t0 = Instant::now();
    let at = |s| t0 + Duration::from_secs(s);
    let mut e = ringing_two(t0);
    // A quiet spell with nobody in it, then somebody joins: they get the full time.
    e.on_control(answer_control(222, 0), false, at(200));
    drain(&mut e);
    assert_eq!(e.silent_for(at(230)), Some(Duration::from_secs(30)));
    e.handle_timeout(at(900));
    assert_eq!(ended(&drain(&mut e)), None);
    e.note_media(at(901));
    assert_eq!(e.silent_for(at(902)), Some(Duration::from_secs(1)));
}

#[test]
fn a_lost_call_with_others_in_it_is_offered_to_be_joined_again() {
    let t0 = Instant::now();
    let at = |s| t0 + Duration::from_secs(s);
    let offered = |out: &[GroupOutput]| {
        out.iter()
            .any(|o| matches!(o, GroupOutput::Event(GroupEvent::Ongoing(_))))
    };
    let lost = |muted: bool| {
        let mut e = ringing_two(t0);
        e.on_control(answer_control(222, 0), false, t0);
        e.on_control(
            GroupControl::Broadcast {
                call_id: Some(1_500_000_000),
                who: 222,
                in_call: true,
                muted,
                camera_on: false,
            },
            false,
            t0,
        );
        e.note_media(at(1));
        e.network_moved(at(2));
        drain(&mut e);
        e.handle_timeout(at(12));
        drain(&mut e)
    };
    let out = lost(false);
    assert_eq!(ended(&out), Some(GroupEndReason::PingFailed));
    assert!(offered(&out), "{out:?}");
    // With everybody muted, hearing nothing proves nothing.
    assert_eq!(ended(&lost(true)), None);
}

#[test]
fn a_refusal_code_that_was_not_read_gives_no_reason() {
    use zalo_call::group_call::MemberOutcome as O;
    assert_eq!(O::from_failed_code(-1000), O::Unreachable);
    assert_eq!(O::from_failed_code(-101), O::Blocked);
    assert_eq!(O::from_failed_code(-102), O::Unsupported);
    assert_eq!(O::from_failed_code(-7), O::NotJoined);
}
