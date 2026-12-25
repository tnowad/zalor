//! A relay that exists only in the test: sessions connected to it through `InitZRTP`.

use std::net::SocketAddr;
use std::time::Instant;

use zalo_call::call::MediaParams;
use zalo_call::relay::{RelayConfig, RelayEvent, RelaySession};
use zalo_call::signal::{CallKind, RelayServer};
use zalo_call::zrtp::{self, ControlHeader, Packet, Role, command, msg_type};

const SESS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCD";
const CALL_ID: u32 = 1_234_567_890;

pub fn relay_addr() -> SocketAddr {
    "203.0.113.7:4200".parse().unwrap()
}

pub fn session(role: Role, local: u32, peer: u32) -> RelaySession {
    let p = MediaParams {
        role,
        call_id: CALL_ID,
        kind: CallKind::Voice,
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
    RelaySession::new(&p, RelayConfig::default(), 1000, 0).unwrap()
}

/// Answer `InitZRTP` with a token; `None` for anything else.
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

pub fn connect(s: &mut RelaySession, token: u32, now: Instant) {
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
