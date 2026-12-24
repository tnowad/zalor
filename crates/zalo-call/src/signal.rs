//! Typed 1-1 call signalling (`docs/re/calls.md`).
//!
//! Zalo signals a call over two channels, and this module types both:
//!
//! - **Requests** ([`OutgoingSignal`]): HTTP `GET`s to the `voice_call` service,
//!   `/api/voicecall/*`, with an AES `params` blob like every other session
//!   call. In the official desktop client the call engine names them by a
//!   "signal" number ([`SignalCommand`]: 401, 416, 402, ...), and the web
//!   bundle's `sendSignal` turns each into one HTTP call. The HTTP answer goes
//!   back to the engine as `recvSignal` with the same number; the one that
//!   matters is [`RequestCallResponse`] (401: relay servers and session).
//! - **Controls** ([`VoipControl`]): pushed by the server in the realtime
//!   `controls[]` list with `content.act_type == "voip"`: the incoming call
//!   (`request`), `ring_ring`, `answer`, the peer ending, and media toggles.
//!
//! Nothing here does I/O or encryption. [`OutgoingSignal::http_params`] gives
//! the plaintext JSON of `params`; the app encrypts and sends it with its
//! session, and feeds controls in from its realtime connection.

mod outgoing;
pub use outgoing::*;
mod incoming;
pub use incoming::*;

use std::net::SocketAddr;

use serde_json::{Map, Value, json};

use crate::json::{self, jsoncpp};

/// The `codec` the native engine announces: Opus 16 kHz mono, 20 ms, PT 112.
pub const CODEC_OPUS: &str =
    "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]\n";
/// The `codec` of `requestcall` and of a declining answer.
pub const CODEC_NONE: &str = "[]\n";
/// `extendData` of a declining answer.
pub const EXTEND_DATA_NONE: &str = "{}\n";
/// The web bundle drops controls whose `data.ts` is older than this.
pub const CONTROL_MAX_AGE_MS: i64 = 60_000;

/// Errors from parsing signalling messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignalError {
    #[error("not JSON: {0}")]
    Json(String),
    #[error("expected a JSON object")]
    NotAnObject,
    #[error("missing or invalid field `{0}`")]
    Field(&'static str),
    #[error("control act_type is {0:?}, not \"voip\"")]
    NotVoip(String),
    #[error("unknown signal command {0}")]
    UnknownCommand(u16),
}

/// The engine's signal numbers for 1-1 calls, with the HTTP call each maps to
/// (the web bundle's `sendSignal` switch; verified).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SignalCommand {
    /// 401 `/api/voicecall/requestcall`: ask for relay servers and a session.
    RequestCall,
    /// 416 `/api/voicecall/request`: ring the callee, naming our relay.
    Request,
    /// 407 `/api/voicecall/ringring`: the callee says it is ringing.
    RingRing,
    /// 402 `/api/voicecall/answer`: the callee answers (status 0) or declines (3).
    Answer,
    /// 408 `/api/voicecall/answerack`: the caller acknowledges the answer.
    AnswerAck,
    /// 405 `/api/voicecall/cancel`: the caller gives up before an answer.
    Cancel,
    /// 409 `/api/voicecall/endcall`: either side hangs up a connected call.
    EndCall,
    /// 406 `/api/voicecall/logendcall`: the call record (status, duration, stats).
    LogEndCall,
    /// 411 `/api/voicecall/holdreq`.
    HoldRequest,
    /// 412 `/api/voicecall/holdresp`.
    HoldResponse,
    /// 413 `/api/voicecall/unholdreq`.
    UnholdRequest,
    /// 414 `/api/voicecall/unholdresp`.
    UnholdResponse,
    /// 12006 `/api/voicecall/conf`: camera / microphone state.
    Conf,
    /// 12064 `/api/voicecall/requestsharescreen`.
    ShareScreen,
}

impl SignalCommand {
    pub const ALL: [Self; 14] = [
        Self::RequestCall,
        Self::Request,
        Self::RingRing,
        Self::Answer,
        Self::AnswerAck,
        Self::Cancel,
        Self::EndCall,
        Self::LogEndCall,
        Self::HoldRequest,
        Self::HoldResponse,
        Self::UnholdRequest,
        Self::UnholdResponse,
        Self::Conf,
        Self::ShareScreen,
    ];

    /// The engine's signal number.
    pub fn code(self) -> u16 {
        match self {
            Self::RequestCall => 401,
            Self::Answer => 402,
            Self::Cancel => 405,
            Self::LogEndCall => 406,
            Self::RingRing => 407,
            Self::AnswerAck => 408,
            Self::EndCall => 409,
            Self::HoldRequest => 411,
            Self::HoldResponse => 412,
            Self::UnholdRequest => 413,
            Self::UnholdResponse => 414,
            Self::Request => 416,
            Self::Conf => 12006,
            Self::ShareScreen => 12064,
        }
    }

    pub fn from_code(code: u16) -> Result<Self, SignalError> {
        Self::ALL
            .into_iter()
            .find(|c| c.code() == code)
            .ok_or(SignalError::UnknownCommand(code))
    }

    /// The API id the bundle registers the path under (`VOICE_CALL` table).
    pub fn api_id(self) -> u32 {
        match self {
            Self::RequestCall => 11300,
            Self::Request => 11301,
            Self::RingRing => 11302,
            Self::Answer => 11303,
            Self::AnswerAck => 11304,
            Self::Cancel => 11305,
            Self::EndCall => 11306,
            Self::HoldRequest => 11307,
            Self::HoldResponse => 11308,
            Self::UnholdRequest => 11309,
            Self::UnholdResponse => 11310,
            Self::LogEndCall => 11311,
            Self::Conf => 12006,
            Self::ShareScreen => 12064,
        }
    }

    /// The path on the `voice_call` service domain.
    pub fn path(self) -> &'static str {
        match self {
            Self::RequestCall => "/api/voicecall/requestcall",
            Self::Request => "/api/voicecall/request",
            Self::RingRing => "/api/voicecall/ringring",
            Self::Answer => "/api/voicecall/answer",
            Self::AnswerAck => "/api/voicecall/answerack",
            Self::Cancel => "/api/voicecall/cancel",
            Self::EndCall => "/api/voicecall/endcall",
            Self::HoldRequest => "/api/voicecall/holdreq",
            Self::HoldResponse => "/api/voicecall/holdresp",
            Self::UnholdRequest => "/api/voicecall/unholdreq",
            Self::UnholdResponse => "/api/voicecall/unholdresp",
            Self::LogEndCall => "/api/voicecall/logendcall",
            Self::Conf => "/api/voicecall/conf",
            Self::ShareScreen => "/api/voicecall/requestsharescreen",
        }
    }
}

/// Voice or video. `makeCall` and `requestcall` say 1 / 3 (`type`,
/// `typeRequest`); `extendData` and `cancel` say 0 / 1 (`callType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CallKind {
    #[default]
    Voice,
    Video,
}

impl CallKind {
    /// `typeRequest` of `requestcall`: 1 voice, 3 video.
    pub fn request_type(self) -> i64 {
        match self {
            Self::Voice => 1,
            Self::Video => 3,
        }
    }

    /// `callType`: 0 voice, 1 video.
    pub fn call_type(self) -> i64 {
        match self {
            Self::Voice => 0,
            Self::Video => 1,
        }
    }

    pub fn from_request_type(t: i64) -> Self {
        if t == 3 { Self::Video } else { Self::Voice }
    }

    pub fn from_call_type(t: i64) -> Self {
        if t == 1 { Self::Video } else { Self::Voice }
    }
}

/// `status` of `answer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerStatus {
    /// 0: picked up.
    Accept,
    /// 3: declined (also what a declining phone sends in its `answer` control).
    Decline,
    /// Anything else: the engine treats it as "unreachable".
    Other(i64),
}

impl AnswerStatus {
    pub fn code(self) -> i64 {
        match self {
            Self::Accept => 0,
            Self::Decline => 3,
            Self::Other(n) => n,
        }
    }

    pub fn from_code(n: i64) -> Self {
        match n {
            0 => Self::Accept,
            3 => Self::Decline,
            n => Self::Other(n),
        }
    }
}

/// `status` of `logendcall`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndStatus {
    /// 50: the call was connected.
    Connected,
    /// 103: ended before it connected (caller cancelled, no answer, failure).
    NotConnected,
    /// 160: the callee declined.
    Declined,
    Other(i64),
}

impl EndStatus {
    pub fn code(self) -> i64 {
        match self {
            Self::Connected => 50,
            Self::NotConnected => 103,
            Self::Declined => 160,
            Self::Other(n) => n,
        }
    }

    pub fn from_code(n: i64) -> Self {
        match n {
            50 => Self::Connected,
            103 => Self::NotConnected,
            160 => Self::Declined,
            n => Self::Other(n),
        }
    }
}

/// A `-1` / `0` / `1` field of `conf`: leave as is, or set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    Keep,
    Set(bool),
}

impl Toggle {
    pub fn code(self) -> i64 {
        match self {
            Self::Keep => -1,
            Self::Set(false) => 0,
            Self::Set(true) => 1,
        }
    }

    pub fn from_code(n: i64) -> Self {
        match n {
            0 => Self::Set(false),
            1 => Self::Set(true),
            _ => Self::Keep,
        }
    }
}

/// A relay (ZRTP) server as the signalling names it: `rtpaddr` / `rtcpaddr`
/// in `requestcall`'s `servers[]`, `rtp` / `rtcp` in `extendData.serverAddr[]`,
/// `rtpAddress` / `rtcpAddress` in the incoming `request`. Addresses are
/// `"ip:port"` (UDP; port 4200 in captures).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct RelayServer {
    pub rtp_addr: String,
    pub rtcp_addr: String,
    pub rtp_ipv6: String,
    pub rtcp_ipv6: String,
}

zalo_redact::redacted_debug!(
    struct RelayServer {}
);

impl RelayServer {
    pub(crate) fn from_map(m: &Map<String, Value>) -> Self {
        let pick = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| json::string(m.get(*k)))
                .unwrap_or_default()
        };
        Self {
            rtp_addr: pick(&["rtpaddr", "rtp", "rtpAddress"]),
            rtcp_addr: pick(&["rtcpaddr", "rtcp", "rtcpAddress"]),
            rtp_ipv6: pick(&["rtpIPv6"]),
            rtcp_ipv6: pick(&["rtcpIPv6"]),
        }
    }

    /// The IPv4 RTP address, when it is an `ip:port` literal.
    pub fn rtp_socket_addr(&self) -> Option<SocketAddr> {
        parse_host_port(&self.rtp_addr)
    }

    /// The `servers[]` entry form.
    pub fn to_server_entry(&self) -> Value {
        json!({
            "rtpaddr": self.rtp_addr,
            "rtcpaddr": self.rtcp_addr,
            "rtpIPv6": self.rtp_ipv6,
            "rtcpIPv6": self.rtcp_ipv6,
        })
    }
}

/// `"ip:port"` or `"[v6]:port"`, IP literals only (no DNS).
pub fn parse_host_port(s: &str) -> Option<SocketAddr> {
    s.trim().parse().ok()
}

/// The answer to 401 `requestcall` (`recvSignal 401` data): the relay servers
/// to try, the session (whose first 30 bytes are the SRTP master key and salt)
/// and the media UIDs.
#[derive(Clone, PartialEq)]
pub struct RequestCallResponse {
    /// `status`; non-zero (or no servers) means the call cannot be made.
    pub status: i64,
    pub msg: String,
    pub servers: Vec<RelayServer>,
    pub sess_id: String,
    /// `fromId`: our media UID (9 digits; not the Zalo id).
    pub from_uid: u32,
    /// `toId`: the callee's media UID.
    pub to_uid: u32,
    /// `zrtc_config`: media tuning (`srtpMode`, `minAudioDelayMs`, ...), kept raw.
    pub zrtc_config: Value,
}

zalo_redact::redacted_debug!(struct RequestCallResponse { status, from_uid, to_uid });

impl RequestCallResponse {
    pub fn parse(data: &Value) -> Result<Self, SignalError> {
        let m = data.as_object().ok_or(SignalError::NotAnObject)?;
        let servers = m
            .get("servers")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_object)
                    .map(RelayServer::from_map)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            status: json::int(m.get("status")).unwrap_or(0),
            msg: json::string_or_empty(m.get("msg")),
            servers,
            sess_id: json::string_or_empty(m.get("sessId")),
            from_uid: json::uint32(m.get("fromId")).unwrap_or(0),
            to_uid: json::uint32(m.get("toId")).unwrap_or(0),
            zrtc_config: m.get("zrtc_config").cloned().unwrap_or(Value::Null),
        })
    }

    /// Usable: status 0 and at least one server.
    pub fn is_ok(&self) -> bool {
        self.status == 0 && !self.servers.is_empty()
    }

    pub fn to_value(&self) -> Value {
        json!({
            "status": self.status,
            "msg": self.msg,
            "servers": self.servers.iter().map(RelayServer::to_server_entry).collect::<Vec<_>>(),
            "sessId": self.sess_id,
            "fromId": self.from_uid,
            "toId": self.to_uid,
            "zrtc_config": self.zrtc_config,
        })
    }
}

/// A P2P candidate of `extendData.p2p[]`: `type` 0 a local address, 1 the
/// public address the relay saw.
#[derive(Clone, PartialEq, Eq)]
pub struct P2pCandidate {
    pub ip: String,
    pub port: u16,
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct P2pCandidate { port, kind });

/// `extendData`: the media capabilities each side sends in 416 / 402 and
/// receives in the `request` control. `JsonCpp` text on the wire.
#[derive(Clone, PartialEq, Default)]
pub struct ExtendData {
    pub kind: CallKind,
    pub server_addr: Vec<RelayServer>,
    pub p2p: Vec<P2pCandidate>,
    /// Every other key (`gccMode`, `srtpMode`, `sP2P`, ...), as sent.
    pub other: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct ExtendData {}
);

impl ExtendData {
    /// The keys and values the native engine sends (captured from `ZaloCall`):
    /// relay only, SRTP mode 1, H.264 PT 97.
    pub fn native(kind: CallKind, server: &RelayServer, p2p: Vec<P2pCandidate>) -> Self {
        let other = json!({
            "fecTP": 0, "gccAudio": 1, "gccEarlyCall": 0, "gccMode": 1, "gccSVLR": 1,
            "maxFT": 60, "newZrtc": 1, "packetMode": 2, "platform": 2, "sP2P": 0,
            "spTcp": 1, "srtcp": 0, "srtpMode": 1, "supportCallBusy": 1,
            "supportHevcDecode": 0, "tpType": 0,
            "video": {"codec": [{"name": "h264", "payload": 97}]},
        });
        let Value::Object(other) = other else {
            unreachable!()
        };
        Self {
            kind,
            server_addr: vec![server.clone()],
            p2p,
            other,
        }
    }

    /// The callee's variant (`402`): the engine adds `numServers 0`,
    /// `select2side 1` and `supportCallBusy 0`.
    pub fn native_callee(kind: CallKind, server: &RelayServer, p2p: Vec<P2pCandidate>) -> Self {
        let mut e = Self::native(kind, server, p2p);
        e.other.insert("numServers".into(), json!(0));
        e.other.insert("select2side".into(), json!(1));
        e.other.insert("supportCallBusy".into(), json!(0));
        e
    }

    pub fn parse(v: Option<&Value>) -> Self {
        let mut other = json::maybe_json(v);
        let kind = CallKind::from_call_type(json::int(other.get("callType")).unwrap_or(0));
        other.remove("callType");
        let server_addr = match other.remove("serverAddr") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_object)
                .map(RelayServer::from_map)
                .collect(),
            _ => Vec::new(),
        };
        let p2p = match other.remove("p2p") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|c| {
                    Some(P2pCandidate {
                        ip: json::string(c.get("ip"))?,
                        port: u16::try_from(json::int(c.get("port"))?).ok()?,
                        kind: json::int(c.get("type")).unwrap_or(0),
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        Self {
            kind,
            server_addr,
            p2p,
            other,
        }
    }

    pub fn to_value(&self) -> Value {
        let mut m = self.other.clone();
        m.insert("callType".into(), json!(self.kind.call_type()));
        m.insert(
            "serverAddr".into(),
            Value::Array(
                self.server_addr
                    .iter()
                    .map(|s| {
                        json!({"rtp": s.rtp_addr, "rtcp": s.rtcp_addr, "rtpIPv6": s.rtp_ipv6,
                               "rtcpIPv6": s.rtcp_ipv6, "tpType": 0})
                    })
                    .collect(),
            ),
        );
        m.insert(
            "p2p".into(),
            Value::Array(
                self.p2p
                    .iter()
                    .map(|c| json!({"ip": c.ip, "port": c.port, "type": c.kind}))
                    .collect(),
            ),
        );
        Value::Object(m)
    }

    /// `JsonCpp` text, as sent in `extendData`.
    pub fn to_jsoncpp(&self) -> String {
        jsoncpp(&self.to_value())
    }
}
