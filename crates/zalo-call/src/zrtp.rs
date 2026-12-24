//! `ZRTPPacket`, the framing of Zalo's call relay and P2P path; port of
//! `native-engine/zrtp-packet.js` (taken from `ZaloCall`'s
//! `zrtc::ZRTPPacket::_buildPacketInternal` / `initZRTPPacket*` and checked
//! byte for byte against packets the real engine sent).
//!
//! - Media (`MsgType` 3/5/7/13/15): 1 byte type + u32 LE server token + payload.
//!   Server-to-client media (4, 14) has the type byte only.
//! - Control (`MsgType` 1, client to server) and reply (`MsgType` 2):
//!   `0 type | 1 magic | 2 u32 0 | 6 u32 seq | 10 u32 local UID |
//!   14 u32 server token | 18 u16 cmd | 20 u8 subCmd | 21.. payload`,
//!   all little-endian.
//! - P2P (`MsgType` 0x7f), 9-byte header:
//!   `7f | 00 | role | u32 LE callId | kind | 00`.
//!
//! This framing has no checksum: the JS computes no CRC32 anywhere.
//!
//! Strings (`sessId`, `extra`) are length-prefixed with a u16 LE
//! ("u16str"). The JS threw a `RangeError` when one exceeded 65535 bytes;
//! here that is [`ZrtpError::StringTooLong`].

/// `MsgType` values (`MSG_TYPES`).
pub mod msg_type {
    pub const CONTROL: u8 = 0x01;
    /// Server answer to a control request (`InitZRTP`, cmd 32).
    pub const SERVER_REPLY: u8 = 0x02;
    /// Client to server, 5-byte header + RTP PT 112.
    pub const AUDIO_RTP: u8 = 0x03;
    /// Server to client audio, 1-byte header.
    pub const AUDIO_RTP_DOWN: u8 = 0x04;
    /// Named FEC in `ZaloCall`; captures show plain audio RTCP.
    pub const AUDIO_FEC: u8 = 0x05;
    pub const AUDIO_RTCP: u8 = 0x07;
    pub const VIDEO_RTP: u8 = 0x0d;
    /// Server to client video, 1-byte header.
    pub const VIDEO_DOWN: u8 = 0x0e;
    /// Named FEC in `ZaloCall`; captures show plain video RTCP.
    pub const VIDEO_FEC: u8 = 0x0f;
    pub const P2P_EXT: u8 = 0x7f;
}

/// Control commands (`COMMANDS`).
pub mod command {
    pub const PING: u16 = 2;
    pub const END_CALL: u16 = 3;
    /// Server RTT probe before `InitZRTP` (payload: decimal seq).
    pub const ECHO: u16 = 5;
    pub const INIT_CALL_CALLER: u16 = 11;
    pub const INIT_CALL_CALLEE: u16 = 12;
    pub const CHANGE_ADDRESS: u16 = 14;
    /// Relayed to the peer via the server.
    pub const REQ_FORWARD: u16 = 32;
    /// Group: server to client.
    pub const GROUP_MESSAGE: u16 = 33;
    /// Group: server to client, u32 UIDs in the room.
    pub const ROOM_UPDATED: u16 = 50;
    pub const INIT_ZAVI_PING: u16 = 0x33;
}

/// P2P kinds (byte 7 of the P2P header).
pub mod p2p_kind {
    pub const BIND: u8 = 1;
    pub const BIND_PEER: u8 = 2;
    pub const BIND_ANSWER: u8 = 3;
    pub const KEEPALIVE: u8 = 4;
    pub const SIGNAL: u8 = 5;
    pub const AUDIO: u8 = 6;
    pub const AUDIO_RTCP: u8 = 7;
    pub const VIDEO: u8 = 8;
    pub const VIDEO_RTCP: u8 = 9;
}

pub const MAGIC_BYTE: u8 = 0x7e;
/// Magic that ping, change-address, `ReqForward` and group control packets use.
pub const MAGIC_ONE: u8 = 0x01;
pub const CONTROL_HEADER_LEN: usize = 21;
pub const MEDIA_HEADER_LEN: usize = 5;
pub const P2P_HEADER_LEN: usize = 9;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ZrtpError {
    #[error("u16-prefixed field of {0} bytes exceeds 65535")]
    StringTooLong(usize),
}

/// Media types that carry a 4-byte token (and the two down types, which do not).
pub fn is_media_type(t: u8) -> bool {
    matches!(t, 0x03 | 0x04 | 0x05 | 0x07 | 0x0d | 0x0e | 0x0f)
}

/// `wrapMediaPacket`: type, u32 LE token, payload.
pub fn wrap_media_packet(msg_type: u8, token: u32, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(MEDIA_HEADER_LEN + payload.len());
    b.push(msg_type);
    b.extend_from_slice(&token.to_le_bytes());
    b.extend_from_slice(payload);
    b
}

/// The 21-byte control header (`buildControlHeader`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ControlHeader {
    pub msg_type: u8,
    pub magic: u8,
    pub field02: u32,
    pub seq: u32,
    pub uid: u32,
    pub token: u32,
    pub cmd: u16,
    pub sub_cmd: u8,
}

zalo_redact::redacted_debug!(struct ControlHeader { msg_type, magic, field02, seq, uid, cmd, sub_cmd });

impl ControlHeader {
    /// The JS defaults: `MsgType` 1, magic 0x7e, everything else 0.
    pub fn new(cmd: u16) -> Self {
        Self {
            msg_type: msg_type::CONTROL,
            magic: MAGIC_BYTE,
            field02: 0,
            seq: 0,
            uid: 0,
            token: 0,
            cmd,
            sub_cmd: 0,
        }
    }

    pub fn build(&self) -> [u8; CONTROL_HEADER_LEN] {
        let mut b = [0u8; CONTROL_HEADER_LEN];
        b[0] = self.msg_type;
        b[1] = self.magic;
        b[2..6].copy_from_slice(&self.field02.to_le_bytes());
        b[6..10].copy_from_slice(&self.seq.to_le_bytes());
        b[10..14].copy_from_slice(&self.uid.to_le_bytes());
        b[14..18].copy_from_slice(&self.token.to_le_bytes());
        b[18..20].copy_from_slice(&self.cmd.to_le_bytes());
        b[20] = self.sub_cmd;
        b
    }

    fn read(buf: &[u8]) -> Self {
        Self {
            msg_type: buf[0],
            magic: buf[1],
            field02: le32(buf, 2),
            seq: le32(buf, 6),
            uid: le32(buf, 10),
            token: le32(buf, 14),
            cmd: le16(buf, 18),
            sub_cmd: buf[20],
        }
    }
}

fn control(magic: u8, seq: u32, uid: u32, token: u32, cmd: u16, sub_cmd: u8) -> Vec<u8> {
    ControlHeader {
        magic,
        seq,
        uid,
        token,
        sub_cmd,
        ..ControlHeader::new(cmd)
    }
    .build()
    .to_vec()
}

fn push_u16str(out: &mut Vec<u8>, data: &[u8]) -> Result<(), ZrtpError> {
    let n = u16::try_from(data.len()).map_err(|_| ZrtpError::StringTooLong(data.len()))?;
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(data);
    Ok(())
}

fn push_u32(out: &mut Vec<u8>, n: u32) {
    out.extend_from_slice(&n.to_le_bytes());
}

/// Caller or callee of a 1-1 call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Caller,
    Callee,
}

impl Role {
    fn byte(self) -> u8 {
        match self {
            Role::Caller => 0,
            Role::Callee => 1,
        }
    }
}

/// `RequestInitZRTP` of a 1-1 call (`buildInitZrtpPacket`): cmd 11 caller / 12
/// callee, payload u32 callId, u32 peer UID, u16str sessId, and u16str extra
/// when non-empty. `sub_cmd` is 2 on the wire for both roles.
pub fn build_init_zrtp_packet(
    role: Role,
    uid: u32,
    peer_uid: u32,
    call_id: u32,
    sess_id: &[u8],
    extra: &[u8],
    sub_cmd: u8,
) -> Result<Vec<u8>, ZrtpError> {
    let cmd = match role {
        Role::Caller => command::INIT_CALL_CALLER,
        Role::Callee => command::INIT_CALL_CALLEE,
    };
    let mut b = control(MAGIC_BYTE, 0, uid, 0, cmd, sub_cmd);
    push_u32(&mut b, call_id);
    push_u32(&mut b, peer_uid);
    push_u16str(&mut b, sess_id)?;
    if !extra.is_empty() {
        push_u16str(&mut b, extra)?;
    }
    Ok(b)
}

/// The group extra bytes: `[0, 5, video on, 1 (InitZRTP only)]`.
pub fn group_extra(video_on: bool, init_zrtp: bool) -> Vec<u8> {
    let mut b = vec![0, 5, u8::from(video_on)];
    if init_zrtp {
        b.push(1);
    }
    b
}

/// Candidate payload layouts of the group `InitZRTP` (`GROUP_INIT_LAYOUTS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupInitLayout {
    /// u32 0, u32 0, session, extra (subCmd 4).
    Zero,
    /// subCmd 6: u32 callId, u8 isHost, u8 5, u8 0, session, extra.
    Sub6,
    /// u32 callId, u32 0, session, extra (subCmd 4).
    CallId,
    /// u32 callId, u32 hostCall, session, extra (subCmd 4).
    CallIdHost,
}

impl GroupInitLayout {
    pub const ALL: [Self; 4] = [Self::Zero, Self::Sub6, Self::CallId, Self::CallIdHost];
}

/// Group (SFU) `InitZRTP` (`buildGroupInitZrtpPacket`): cmd 11 host / 12 others.
pub fn build_group_init_zrtp_packet(
    host: bool,
    uid: u32,
    sess_id: &[u8],
    video_on: bool,
    call_id: u32,
    host_call: u32,
    layout: GroupInitLayout,
) -> Result<Vec<u8>, ZrtpError> {
    let cmd = if host {
        command::INIT_CALL_CALLER
    } else {
        command::INIT_CALL_CALLEE
    };
    let sub = if layout == GroupInitLayout::Sub6 {
        0x06
    } else {
        0x04
    };
    let mut b = control(MAGIC_BYTE, 0, uid, 0, cmd, sub);
    let extra = group_extra(video_on, true);
    if layout == GroupInitLayout::Sub6 {
        push_u32(&mut b, call_id);
        b.extend_from_slice(&[u8::from(host), 5, 0]);
    } else {
        push_u32(
            &mut b,
            if layout == GroupInitLayout::Zero {
                0
            } else {
                call_id
            },
        );
        push_u32(
            &mut b,
            if layout == GroupInitLayout::CallIdHost {
                host_call
            } else {
                0
            },
        );
    }
    push_u16str(&mut b, sess_id)?;
    push_u16str(&mut b, &extra)?;
    Ok(b)
}

/// Screen-share peer `InitZRTP` (`buildShareInitZrtpPacket`): cmd 12, subCmd 4,
/// extra `[0, 0xff, 1, 0]`.
pub fn build_share_init_zrtp_packet(uid: u32, sess_id: &[u8]) -> Result<Vec<u8>, ZrtpError> {
    let mut b = control(MAGIC_BYTE, 0, uid, 0, command::INIT_CALL_CALLEE, 0x04);
    push_u32(&mut b, 0);
    push_u32(&mut b, 0);
    push_u16str(&mut b, sess_id)?;
    push_u16str(&mut b, &[0, 0xff, 1, 0])?;
    Ok(b)
}

/// Screen-share `ZaviPing` (`buildShareZaviPingPacket`): no extra.
pub fn build_share_zavi_ping_packet(
    uid: u32,
    token: u32,
    sess_id: &[u8],
) -> Result<Vec<u8>, ZrtpError> {
    let mut b = control(MAGIC_BYTE, 0, uid, token, command::INIT_ZAVI_PING, 0x01);
    push_u32(&mut b, 0);
    push_u32(&mut b, 0);
    push_u16str(&mut b, sess_id)?;
    Ok(b)
}

/// Group `ZaviPing` (`buildZaviPingPacket`): cmd 0x33 subCmd 1, extra `[0, 5, video on]`.
pub fn build_zavi_ping_packet(
    uid: u32,
    token: u32,
    sess_id: &[u8],
    video_on: bool,
) -> Result<Vec<u8>, ZrtpError> {
    let mut b = control(MAGIC_BYTE, 0, uid, token, command::INIT_ZAVI_PING, 0x01);
    push_u32(&mut b, 0);
    push_u32(&mut b, 0);
    push_u16str(&mut b, sess_id)?;
    push_u16str(&mut b, &group_extra(video_on, false))?;
    Ok(b)
}

/// `CMD_ZAVI_ROOM_UPDATED` body: u32 LE UIDs. `None` unless a multiple of 4 bytes.
pub fn parse_room_updated(data: &[u8]) -> Option<Vec<u32>> {
    if !data.len().is_multiple_of(4) {
        return None;
    }
    Some(
        data.as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

/// Ping, cmd 2 subCmd 1, magic 1 (`buildPingPacket`).
pub fn build_ping_packet(uid: u32, token: u32, sess_id: &[u8]) -> Result<Vec<u8>, ZrtpError> {
    let mut b = control(MAGIC_ONE, 0, uid, token, command::PING, 0x01);
    push_u16str(&mut b, sess_id)?;
    Ok(b)
}

/// `ChangeAddress`, cmd 14 subCmd 1, magic 1 (`buildChangeAddressPacket`).
pub fn build_change_address_packet(
    uid: u32,
    token: u32,
    seq: u32,
    sess_id: &[u8],
) -> Result<Vec<u8>, ZrtpError> {
    let mut b = control(MAGIC_ONE, seq, uid, token, command::CHANGE_ADDRESS, 0x01);
    push_u16str(&mut b, sess_id)?;
    Ok(b)
}

/// `EndCall`, cmd 3, payload u32 callId (`buildEndCallPacket`).
pub fn build_end_call_packet(uid: u32, token: u32, call_id: u32) -> Vec<u8> {
    let mut b = control(MAGIC_BYTE, 0, uid, token, command::END_CALL, 0);
    push_u32(&mut b, call_id);
    b
}

/// `ReqForward`, cmd 32, magic 1, raw payload (`buildReqForwardPacket`).
pub fn build_req_forward_packet(
    uid: u32,
    token: u32,
    seq: u32,
    sub_cmd: u8,
    payload: &[u8],
) -> Vec<u8> {
    let mut b = control(MAGIC_ONE, seq, uid, token, command::REQ_FORWARD, sub_cmd);
    b.extend_from_slice(payload);
    b
}

/// `ReqForward` sub 10 status payload: six u32 LE `[20, a, 1, 1, rx/s, b5]`.
pub fn req_forward_status(rx_per_second: u32, a: u32, b5: u32) -> [u8; 24] {
    let mut b = [0u8; 24];
    for (i, v) in [20, a, 1, 1, rx_per_second, b5].into_iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    b
}

/// One entry of a `VidQual` request: partner UID and wanted quality id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VidQualEntry {
    pub uid: u32,
    pub quality_id: u8,
}

/// `ReqForward` sub 13: ask the SFU for each member's layer
/// (`buildGroupVidQualReq`). Body u16str of `count u8 + (u32 uid, u8 id)*`.
/// The count byte keeps the low 8 bits of the length, as in the JS.
pub fn build_group_vid_qual_req(
    uid: u32,
    token: u32,
    seq: u32,
    entries: &[VidQualEntry],
) -> Result<Vec<u8>, ZrtpError> {
    let mut body = Vec::with_capacity(1 + entries.len() * 5);
    body.push(entries.len() as u8);
    for e in entries {
        body.extend_from_slice(&e.uid.to_le_bytes());
        body.push(e.quality_id);
    }
    let mut b = control(MAGIC_ONE, seq, uid, token, command::REQ_FORWARD, 0x0d);
    push_u16str(&mut b, &body)?;
    Ok(b)
}

/// One layer row of a `VidQual` config: id, bitrate (kbps), width, height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VidQualLayer {
    pub id: u8,
    pub a: u32,
    pub b: u16,
    pub c: u16,
}

/// `ReqForward` sub 12: our layers (`buildGroupVidQualConfig`). Body u16str of
/// `count u8 + (u8 id, u32 a, u16 b, u16 c)*`.
pub fn build_group_vid_qual_config(
    uid: u32,
    token: u32,
    seq: u32,
    layers: &[VidQualLayer],
) -> Result<Vec<u8>, ZrtpError> {
    let mut body = Vec::with_capacity(1 + layers.len() * 9);
    body.push(layers.len() as u8);
    for l in layers {
        body.push(l.id);
        body.extend_from_slice(&l.a.to_le_bytes());
        body.extend_from_slice(&l.b.to_le_bytes());
        body.extend_from_slice(&l.c.to_le_bytes());
    }
    let mut b = control(MAGIC_ONE, seq, uid, token, command::REQ_FORWARD, 0x0c);
    push_u16str(&mut b, &body)?;
    Ok(b)
}

/// cmd 33, no body: sub 14 `MultiSync`, sub 15 reference clock (`buildGroupSyncPacket`).
pub fn build_group_sync_packet(uid: u32, token: u32, seq: u32, sub_cmd: u8) -> Vec<u8> {
    control(MAGIC_ONE, seq, uid, token, command::GROUP_MESSAGE, sub_cmd)
}

/// The 9-byte P2P header: `7f | 00 | role | u32 LE callId | kind | 00`.
pub fn p2p_header(role: Role, call_id: u32, kind: u8) -> [u8; P2P_HEADER_LEN] {
    let mut h = [0u8; P2P_HEADER_LEN];
    h[0] = msg_type::P2P_EXT;
    h[2] = role.byte();
    h[3..7].copy_from_slice(&call_id.to_le_bytes());
    h[7] = kind;
    h
}

fn p2p(role: Role, call_id: u32, kind: u8, body: &[u8]) -> Vec<u8> {
    let mut b = p2p_header(role, call_id, kind).to_vec();
    b.extend_from_slice(body);
    b
}

/// Kind 5 signal: u8 subCmd (1 start / 2 stop), u32 LE seq.
pub fn build_p2p_signal(role: Role, call_id: u32, sub_cmd: u8, seq: u32) -> Vec<u8> {
    let mut body = [0u8; 5];
    body[0] = sub_cmd;
    body[1..5].copy_from_slice(&seq.to_le_bytes());
    p2p(role, call_id, p2p_kind::SIGNAL, &body)
}

/// Kind 1 binding: u16 LE seq, u32 BE candidate index.
pub fn build_p2p_bind(role: Role, call_id: u32, seq: u16, index: u32) -> Vec<u8> {
    let mut body = [0u8; 6];
    body[0..2].copy_from_slice(&seq.to_le_bytes());
    body[2..6].copy_from_slice(&index.to_be_bytes());
    p2p(role, call_id, p2p_kind::BIND, &body)
}

/// Kind 3, the answer to the peer's kind 2 `request`: its seq and index
/// (bytes 9..15, shorter if the request is), u32 LE length, and `peer_addr`
/// (`"ip|port"` as Latin-1 bytes).
pub fn build_p2p_bind_answer(
    role: Role,
    call_id: u32,
    request: &[u8],
    peer_addr: &[u8],
) -> Vec<u8> {
    let mut b = p2p_header(role, call_id, p2p_kind::BIND_ANSWER).to_vec();
    let start = request.len().min(9);
    let end = request.len().min(15);
    b.extend_from_slice(&request[start..end]);
    b.extend_from_slice(&(peer_addr.len() as u32).to_le_bytes());
    b.extend_from_slice(peer_addr);
    b
}

/// Kind 4 pong: the ping with our role at byte 2 and 2 at byte 9 (bytes past
/// the end of a short ping are not written, as with a JS `Buffer`).
pub fn build_p2p_pong(role: Role, ping: &[u8]) -> Vec<u8> {
    let mut out = ping.to_vec();
    if let Some(b) = out.get_mut(2) {
        *b = role.byte();
    }
    if let Some(b) = out.get_mut(9) {
        *b = 2;
    }
    out
}

/// Kind 6, SRTP audio.
pub fn wrap_p2p_audio(role: Role, call_id: u32, rtp: &[u8]) -> Vec<u8> {
    p2p(role, call_id, p2p_kind::AUDIO, rtp)
}

/// Kind 8, video.
pub fn wrap_p2p_video(role: Role, call_id: u32, rtp: &[u8]) -> Vec<u8> {
    p2p(role, call_id, p2p_kind::VIDEO, rtp)
}

/// Kind 7 (audio) or 9 (video): plain compound RTCP.
pub fn wrap_p2p_rtcp(role: Role, call_id: u32, video: bool, rtcp: &[u8]) -> Vec<u8> {
    p2p(
        role,
        call_id,
        if video {
            p2p_kind::VIDEO_RTCP
        } else {
            p2p_kind::AUDIO_RTCP
        },
        rtcp,
    )
}

/// Parsed body of a control packet, by command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlBody<'a> {
    /// Nothing the JS decodes (other commands, or too short).
    None,
    /// Server answer to `InitZRTP` (`MsgType` 2, cmd 11/12, at least 4 bytes).
    /// A refusal is the result alone.
    InitReply {
        res: u32,
        /// Present when `res == 0` and the body has at least 12 bytes.
        accepted: Option<InitAccept<'a>>,
    },
    /// `InitZRTP` request (cmd 11/12, at least 10 bytes).
    InitRequest {
        call_id: u32,
        peer_uid: u32,
        /// Clamped to the available bytes, like `Buffer.slice`.
        sess_id: &'a [u8],
        extra: Option<&'a [u8]>,
    },
    /// Ping (cmd 2, at least 2 bytes).
    Ping { sess_id: &'a [u8] },
    /// `EndCall` (cmd 3, at least 4 bytes).
    EndCall { call_id: u32 },
}

/// The accepted part of an `InitZRTP` reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitAccept<'a> {
    pub call_id: u32,
    /// The token for media headers.
    pub server_token: u32,
    /// Our address as the server sees it (`"ip|port"`, Latin-1); the group
    /// SFU's 12-byte answer has none.
    pub public_addr: Option<&'a [u8]>,
}

/// A control or reply packet.
#[derive(Clone, PartialEq, Eq)]
pub struct ControlPacket<'a> {
    pub header: ControlHeader,
    /// Everything after the 21-byte header.
    pub data: &'a [u8],
    pub body: ControlBody<'a>,
}

zalo_redact::redacted_debug!(
    struct ControlPacket<'a> {}
);

/// `unwrapPacket` result.
#[derive(Clone, PartialEq, Eq)]
pub enum Packet<'a> {
    /// Media. `token` is `None` for the server-to-client types 4 and 14,
    /// whose RTP follows the type byte directly.
    Media {
        msg_type: u8,
        token: Option<u32>,
        payload: &'a [u8],
    },
    /// A media type shorter than its 5-byte header.
    MediaTruncated { msg_type: u8, raw: &'a [u8] },
    /// `MsgType` 1 or 2 with a full header.
    Control(ControlPacket<'a>),
    /// `MsgType` 0x7f with a full header.
    P2p {
        b1: u8,
        b2: u8,
        field38: u32,
        /// The packet kind, byte 7 ([`p2p_kind`]). Dispatch on this, as the
        /// JS receive path does (`_onP2p`: `const kind = msg[7]`).
        kind: u8,
        /// The u16 LE at offset 7 (kind and the reserved byte 8), as
        /// `unwrapPacket` read it. Equal to `kind` only while byte 8 is 0,
        /// which is all the official client sends; a peer can set byte 8 to
        /// make `cmd` equal any control command number, so do not dispatch
        /// on it.
        cmd: u16,
        data: &'a [u8],
    },
    /// Anything else (also short control / P2P packets).
    Other { msg_type: u8, raw: &'a [u8] },
}

zalo_redact::redacted_debug!(
    enum Packet<'a> {
        Media,
        MediaTruncated,
        Control,
        P2p,
        Other,
    }
);

/// `unwrapPacket`. `None` only for an empty buffer.
pub fn unwrap_packet(buf: &[u8]) -> Option<Packet<'_>> {
    let &t = buf.first()?;
    if t == msg_type::AUDIO_RTP_DOWN || t == msg_type::VIDEO_DOWN {
        return Some(Packet::Media {
            msg_type: t,
            token: None,
            payload: &buf[1..],
        });
    }
    if is_media_type(t) {
        if buf.len() < MEDIA_HEADER_LEN {
            return Some(Packet::MediaTruncated {
                msg_type: t,
                raw: buf,
            });
        }
        return Some(Packet::Media {
            msg_type: t,
            token: Some(le32(buf, 1)),
            payload: &buf[5..],
        });
    }
    if (t == msg_type::CONTROL || t == msg_type::SERVER_REPLY) && buf.len() >= CONTROL_HEADER_LEN {
        let header = ControlHeader::read(buf);
        let data = &buf[CONTROL_HEADER_LEN..];
        let body = control_body(&header, data);
        return Some(Packet::Control(ControlPacket { header, data, body }));
    }
    if t == msg_type::P2P_EXT && buf.len() >= P2P_HEADER_LEN {
        return Some(Packet::P2p {
            b1: buf[1],
            b2: buf[2],
            field38: le32(buf, 3),
            kind: buf[7],
            cmd: le16(buf, 7),
            data: &buf[9..],
        });
    }
    Some(Packet::Other {
        msg_type: t,
        raw: buf,
    })
}

fn control_body<'a>(h: &ControlHeader, data: &'a [u8]) -> ControlBody<'a> {
    let init = h.cmd == command::INIT_CALL_CALLER || h.cmd == command::INIT_CALL_CALLEE;
    if init && h.msg_type == msg_type::SERVER_REPLY && data.len() >= 4 {
        let res = le32(data, 0);
        let accepted = (res == 0 && data.len() >= 12).then(|| InitAccept {
            call_id: le32(data, 4),
            server_token: le32(data, 8),
            public_addr: (data.len() >= 14).then(|| clamp(data, 14, usize::from(le16(data, 12)))),
        });
        ControlBody::InitReply { res, accepted }
    } else if init && data.len() >= 10 {
        let n1 = usize::from(le16(data, 8));
        let off = 10 + n1;
        ControlBody::InitRequest {
            call_id: le32(data, 0),
            peer_uid: le32(data, 4),
            sess_id: clamp(data, 10, n1),
            extra: (data.len() >= off + 2)
                .then(|| clamp(data, off + 2, usize::from(le16(data, off)))),
        }
    } else if h.cmd == command::PING && data.len() >= 2 {
        ControlBody::Ping {
            sess_id: clamp(data, 2, usize::from(le16(data, 0))),
        }
    } else if h.cmd == command::END_CALL && data.len() >= 4 {
        ControlBody::EndCall {
            call_id: le32(data, 0),
        }
    } else {
        ControlBody::None
    }
}

/// `data.slice(start, start + len)` with `Buffer.slice` clamping.
fn clamp(data: &[u8], start: usize, len: usize) -> &[u8] {
    let s = start.min(data.len());
    let e = start.saturating_add(len).min(data.len());
    &data[s..e]
}

/// Decode Latin-1 bytes (the JS `toString('latin1')` of addresses).
pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
