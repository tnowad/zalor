//! The screen share of a group call (`docs/re/calls.md` §9.8, §10.5 "Screen"): 12044 in the
//! engine and the share peer's session, against a fake server and a fake SFU. No sockets.
//!
//! What 12044's answer and the share peer's packets look like on the wire is inferred, not
//! captured; these tests pin down what zalor does with them.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde_json::json;
use zalo_call::group::{GroupCallSetting, GroupCommand, GroupControl, GroupInfo, GroupSignal};
use zalo_call::group_call::{
    GroupCallConfig, GroupCallEngine, GroupEvent, GroupMediaCommand, GroupMediaParams, GroupOutput,
    Invitee,
};
use zalo_call::group_media::{GroupMediaConfig, GroupSession};
use zalo_call::group_share::{ShareEvent, ShareSession};
use zalo_call::rtcp::{build_fir, build_pli};
use zalo_call::signal::{CallKind, RelayServer};
use zalo_call::zrtp::{self, ControlHeader, msg_type};

const SFU: &str = "203.0.113.9:3000";
const KEY: &str = "0123456789abcdef0123456789abcd";
const SHARE_ID: u32 = 777_000;

fn server() -> RelayServer {
    RelayServer {
        rtp_addr: SFU.into(),
        rtcp_addr: SFU.into(),
        rtp_ipv6: String::new(),
        rtcp_ipv6: String::new(),
    }
}

fn sfu_addr() -> SocketAddr {
    SFU.parse().unwrap()
}

fn setting(key: &str) -> GroupCallSetting {
    GroupCallSetting {
        servers: vec![server()],
        session: "S".repeat(40),
        zrtc_config: json!({"srtpKey": key}),
    }
}

// ---- the engine -----------------------------------------------------------------------------

fn drain(e: &mut GroupCallEngine) -> Vec<GroupOutput> {
    std::iter::from_fn(|| e.poll_output()).collect()
}

fn shares(out: &[GroupOutput]) -> Vec<(bool, u32)> {
    out.iter()
        .filter_map(|o| match o {
            GroupOutput::Signal(GroupSignal::ShareScreen {
                sharing,
                share_screen_id,
                ..
            }) => Some((*sharing, *share_screen_id)),
            _ => None,
        })
        .collect()
}

fn connected(t0: Instant) -> GroupCallEngine {
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    e.dial(
        GroupInfo {
            group_id: "5551234567890".into(),
            name: "Team".into(),
            avatar: String::new(),
            max_users: 8,
        },
        vec![Invitee {
            zalo_id: "100".into(),
            name: "An".into(),
            avatar: String::new(),
        }],
        CallKind::Video,
        1_500_000_000,
        t0,
    )
    .unwrap();
    let answer = json!({"data": json!({
        "hostCall": 111, "callSetting": setting(KEY).to_value().to_string(),
        "toId": [222], "noise": ["100"], "interval": 9
    }).to_string()});
    e.on_response(GroupCommand::RequestCall, &answer, t0);
    e.on_prepared(Some(server()), t0);
    e.on_control(
        GroupControl::Answer {
            call_id: Some(1_500_000_000),
            who: 222,
            status: 0,
        },
        false,
        t0,
    );
    drain(&mut e);
    e
}

fn answer(id: u32) -> serde_json::Value {
    json!({"data": json!({"shareScreenId": id}).to_string()})
}

#[test]
fn sharing_sends_12044_and_the_answer_names_the_share_peer() {
    let t0 = Instant::now();
    let mut e = connected(t0);
    assert!(e.set_sharing(true));
    let out = drain(&mut e);
    assert_eq!(shares(&out), vec![(true, 0)]);
    // Asking twice changes nothing.
    assert!(!e.set_sharing(true));
    assert!(drain(&mut e).is_empty());
    assert_eq!(e.share_peer(), None);

    e.on_response(GroupCommand::ShareScreen, &answer(SHARE_ID), t0);
    let out = drain(&mut e);
    assert_eq!(
        out,
        vec![GroupOutput::Media(GroupMediaCommand::ShareStart {
            share_screen_id: SHARE_ID
        })]
    );
    assert_eq!(e.share_peer(), Some(SHARE_ID));

    // Stopping names the share UID, and the share peer closes.
    assert!(e.set_sharing(false));
    let out = drain(&mut e);
    assert_eq!(shares(&out), vec![(false, SHARE_ID)]);
    assert!(out.contains(&GroupOutput::Media(GroupMediaCommand::ShareStop)));
    assert_eq!(e.share_peer(), None);
    assert!(!e.set_sharing(false));
}

#[test]
fn an_answer_without_a_share_id_or_an_error_is_a_failure() {
    let t0 = Instant::now();
    let mut e = connected(t0);
    for bad in [
        json!({"data": "{\"shareScreenId\":0}\n"}),
        json!({}),
        json!({"status": -1, "msg": "boom"}),
    ] {
        assert!(e.set_sharing(true));
        drain(&mut e);
        e.on_response(GroupCommand::ShareScreen, &bad, t0);
        let out = drain(&mut e);
        assert!(
            matches!(
                &out[..],
                [GroupOutput::Event(GroupEvent::ShareFailed {
                    call_id: 1_500_000_000
                })]
            ),
            "{out:?}"
        );
        assert_eq!(e.share_peer(), None);
        // Nothing to stop: the engine is ready for another try.
        assert!(!e.set_sharing(false));
    }
}

#[test]
fn stopping_before_the_answer_stops_the_share_it_names() {
    let t0 = Instant::now();
    let mut e = connected(t0);
    assert!(e.set_sharing(true));
    drain(&mut e);
    assert!(e.set_sharing(false));
    assert!(drain(&mut e).is_empty(), "no id to stop yet");
    e.on_response(GroupCommand::ShareScreen, &answer(SHARE_ID), t0);
    let out = drain(&mut e);
    assert_eq!(shares(&out), vec![(false, SHARE_ID)]);
    assert!(
        !out.iter()
            .any(|o| matches!(o, GroupOutput::Media(GroupMediaCommand::ShareStart { .. })))
    );
    // Stop, then ask again before the answer: the answer starts the share.
    assert!(e.set_sharing(true));
    assert!(e.set_sharing(false));
    assert!(e.set_sharing(true));
    drain(&mut e);
    e.on_response(GroupCommand::ShareScreen, &answer(SHARE_ID), t0);
    assert_eq!(e.share_peer(), Some(SHARE_ID));
}

#[test]
fn leaving_a_call_stops_the_share_first() {
    let t0 = Instant::now();
    let mut e = connected(t0);
    assert!(e.set_sharing(true));
    e.on_response(GroupCommand::ShareScreen, &answer(SHARE_ID), t0);
    drain(&mut e);
    e.hangup(t0).unwrap();
    let out = drain(&mut e);
    let cmds: Vec<GroupCommand> = out
        .iter()
        .filter_map(|o| match o {
            GroupOutput::Signal(s) => Some(s.command()),
            _ => None,
        })
        .collect();
    assert_eq!(
        cmds,
        vec![
            GroupCommand::ShareScreen,
            GroupCommand::EndCall,
            GroupCommand::Finish
        ]
    );
    assert_eq!(shares(&out), vec![(false, SHARE_ID)]);
}

#[test]
fn sharing_needs_a_connected_call() {
    let mut e = GroupCallEngine::new(GroupCallConfig::default());
    assert!(!e.set_sharing(true));
    assert!(drain(&mut e).is_empty());
}

// ---- the share peer's session ---------------------------------------------------------------

fn params() -> GroupMediaParams {
    GroupMediaParams {
        call_id: 5,
        host_call: 111,
        local_uid: 222,
        host: false,
        kind: CallKind::Video,
        setting: setting(KEY),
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
    reply(zrtp::command::INIT_CALL_CALLEE, 4, SHARE_ID, &d)
}

fn main_session(t0: Instant) -> GroupSession {
    let mut s = GroupSession::new(&params(), GroupMediaConfig::default(), 100, 1000).unwrap();
    s.set_wall_clock(t0, 1.7e12);
    s.prepare(t0);
    while s.poll_transmit().is_some() {}
    s.handle_datagram(sfu_addr(), &init_reply(0, 0xabcd), t0);
    while s.poll_event().is_some() {}
    s.start(t0);
    s
}

fn transmits(s: &mut ShareSession) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| s.poll_transmit())
        .map(|t| t.data)
        .collect()
}

fn events(s: &mut ShareSession) -> Vec<ShareEvent> {
    std::iter::from_fn(|| s.poll_event()).collect()
}

fn sess() -> Vec<u8> {
    "S".repeat(40).into_bytes()
}

/// A share peer that the SFU accepted (token 0x77), started at `t0`.
fn up(t0: Instant) -> ShareSession {
    let main = main_session(t0);
    let mut sh = main.open_share(SHARE_ID, 10).unwrap();
    sh.set_wall_clock(t0, 1.7e12);
    sh.prepare(t0);
    transmits(&mut sh);
    sh.handle_datagram(sfu_addr(), &init_reply(0, 0x77), t0);
    assert_eq!(events(&mut sh), vec![ShareEvent::Prepared(true)]);
    sh.start(t0);
    sh
}

#[test]
fn the_share_peer_joins_with_its_own_init_and_pings() {
    let t0 = Instant::now();
    assert!(
        GroupSession::new(&params(), GroupMediaConfig::default(), 1, 1)
            .unwrap()
            .open_share(SHARE_ID, 1)
            .is_none(),
        "no share peer before the SFU took us"
    );
    let main = main_session(t0);
    assert!(main.open_share(0, 1).is_none(), "share UID 0 is no peer");
    let mut sh = main.open_share(SHARE_ID, 10).unwrap();
    assert_eq!((sh.share_id(), sh.server()), (SHARE_ID, &server()));
    sh.prepare(t0);
    let out = std::iter::from_fn(|| sh.poll_transmit()).collect::<Vec<_>>();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].to, sfu_addr());
    assert_eq!(
        out[0].data,
        zrtp::build_share_init_zrtp_packet(SHARE_ID, &sess()).unwrap()
    );
    assert!(out[0].data.ends_with(&[0, 0xff, 1, 0]));
    // Nothing goes out before the SFU answered.
    let frame = [&[0u8, 0, 0, 1, 0x65][..], &[7u8; 100]].concat();
    assert_eq!(sh.send_video_frame(&frame, true, t0), 0);
    // A stranger's answer is ignored; the SFU's gives the token.
    sh.handle_datagram("198.51.100.1:3000".parse().unwrap(), &init_reply(0, 1), t0);
    assert!(events(&mut sh).is_empty());
    sh.handle_datagram(sfu_addr(), &init_reply(0, 0x77), t0);
    assert_eq!(events(&mut sh), vec![ShareEvent::Prepared(true)]);
    assert!(!sh.is_started());
    sh.start(t0);
    assert!(sh.is_started());
    assert_eq!(
        transmits(&mut sh),
        vec![zrtp::build_share_zavi_ping_packet(SHARE_ID, 0x77, &sess()).unwrap()]
    );
    // The next ping 5 s later.
    assert_eq!(sh.poll_timeout(), Some(t0 + Duration::from_secs(5)));
    sh.handle_timeout(t0 + Duration::from_secs(5));
    assert_eq!(transmits(&mut sh).len(), 1);
}

#[test]
fn the_screen_goes_out_under_the_share_ssrc_and_stops_with_end_call() {
    let t0 = Instant::now();
    let mut sh = up(t0);
    transmits(&mut sh);
    let frame: Vec<u8> = [&[0u8, 0, 0, 1, 0x65][..], &vec![7u8; 20_000]].concat();
    let n = sh.send_video_frame(&frame, true, t0);
    assert!(n > 8);
    let first = transmits(&mut sh);
    assert_eq!(first.len(), 8, "the first burst only");
    sh.handle_timeout(t0 + Duration::from_millis(1));
    let rest = transmits(&mut sh);
    assert!(!rest.is_empty());
    for p in first.iter().chain(&rest) {
        let Some(zrtp::Packet::Media {
            msg_type: msg_type::VIDEO_RTP,
            token: Some(0x77),
            payload,
        }) = zrtp::unwrap_packet(p)
        else {
            panic!("not a video packet of the share peer")
        };
        assert_eq!(&payload[8..12], &SHARE_ID.to_be_bytes(), "SSRC");
        assert_eq!(payload[1] & 0x7f, 98, "a key frame");
    }
    assert_eq!(sh.stats().video_tx as usize, n);
    // A delta frame uses PT 97 and the next sequence number.
    let delta = [&[0u8, 0, 0, 1, 0x41][..], &[9u8; 100]].concat();
    sh.send_video_frame(&delta, false, t0 + Duration::from_millis(100));
    let out = transmits(&mut sh);
    let Some(zrtp::Packet::Media { payload, .. }) = zrtp::unwrap_packet(&out[0]) else {
        panic!()
    };
    assert_eq!(payload[1] & 0x7f, 97);
    // EndCall under the share UID, once.
    sh.stop();
    sh.stop();
    let out = transmits(&mut sh);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0], zrtp::build_end_call_packet(SHARE_ID, 0x77, 5));
    assert_eq!(sh.send_video_frame(&frame, true, t0), 0);
    assert!(!sh.is_started());
}

#[test]
fn key_frame_requests_for_the_share_ssrc_are_reported() {
    let t0 = Instant::now();
    let mut sh = up(t0);
    transmits(&mut sh);
    let rtcp = |media: u32, pli: bool| {
        let body: Vec<u8> = if pli {
            build_pli(222, media).to_vec()
        } else {
            build_fir(222, media, 1).to_vec()
        };
        zrtp::wrap_media_packet(msg_type::VIDEO_FEC, 0x77, &body)
    };
    sh.handle_datagram(sfu_addr(), &rtcp(SHARE_ID, true), t0);
    sh.handle_datagram(sfu_addr(), &rtcp(SHARE_ID, false), t0);
    // A PLI for our camera is not the share's business.
    sh.handle_datagram(sfu_addr(), &rtcp(222, true), t0);
    assert_eq!(
        events(&mut sh),
        vec![ShareEvent::KeyFrameRequest, ShareEvent::KeyFrameRequest]
    );
}

#[test]
fn a_refused_or_silent_share_init_is_reported() {
    let t0 = Instant::now();
    let main = main_session(t0);
    let mut sh = main.open_share(SHARE_ID, 10).unwrap();
    sh.prepare(t0);
    transmits(&mut sh);
    sh.handle_datagram(sfu_addr(), &init_reply(7, 0), t0);
    assert_eq!(events(&mut sh), vec![ShareEvent::Prepared(false)]);

    // No answer at all: retried, then given up.
    let mut sh = main.open_share(SHARE_ID, 10).unwrap();
    sh.prepare(t0);
    let mut t = t0;
    for _ in 0..5 {
        t += Duration::from_secs(1);
        sh.handle_timeout(t);
    }
    assert_eq!(transmits(&mut sh).len(), 3, "three tries");
    assert_eq!(events(&mut sh), vec![ShareEvent::Prepared(false)]);
    // The camera session is not touched by any of this.
    assert!(!main.is_plain());
}

#[test]
fn plain_rtp_without_a_key() {
    let t0 = Instant::now();
    let mut p = params();
    p.setting = setting("");
    let mut main = GroupSession::new(&p, GroupMediaConfig::default(), 100, 1000).unwrap();
    main.prepare(t0);
    while main.poll_transmit().is_some() {}
    main.handle_datagram(sfu_addr(), &init_reply(0, 0xabcd), t0);
    main.start(t0);
    let mut sh = main.open_share(SHARE_ID, 10).unwrap();
    sh.set_wall_clock(t0, 1.7e12);
    sh.prepare(t0);
    transmits(&mut sh);
    sh.handle_datagram(sfu_addr(), &init_reply(0, 0x77), t0);
    sh.start(t0);
    transmits(&mut sh);
    let payload = [0u8, 0, 0, 1, 0x65, 1, 2, 3];
    sh.send_video_frame(&payload, true, t0);
    let out = transmits(&mut sh);
    let Some(zrtp::Packet::Media { payload: rtp, .. }) = zrtp::unwrap_packet(&out[0]) else {
        panic!()
    };
    assert!(
        rtp.ends_with(&[0x65, 1, 2, 3]),
        "the NAL goes out in the clear"
    );
}
