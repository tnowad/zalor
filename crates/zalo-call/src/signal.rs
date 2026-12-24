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

use std::net::SocketAddr;

use serde_json::{Map, Value, json};

use crate::json::{self, Ordered, jsoncpp};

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

/// One signalling request to the server.
///
/// Field names follow the web bundle's API wrappers. Ids: `*_id` strings are
/// Zalo user ids (18-19 digits); `call_id` is the caller's random id, which
/// must stay below 2^31 (the server answers 114 "invalid parameters" above).
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OutgoingSignal {
    /// 401: `{calleeId, callId, codec, typeRequest, imei}`.
    RequestCall {
        callee_id: String,
        call_id: u32,
        codec: String,
        kind: CallKind,
    },
    /// 416: `{calleeId, rtcpAddress, rtpAddress, codec, session, callId, imei}`,
    /// plus `extendData` and `subCommand: 3` when there is extend data.
    Request {
        callee_id: String,
        call_id: u32,
        rtp_address: String,
        rtcp_address: String,
        codec: String,
        session: String,
        extend_data: Option<String>,
    },
    /// 407: `{callerId, callId, status: 0, imei}`.
    RingRing { caller_id: String, call_id: u32 },
    /// 402: `{callerId, callId, status, codec, rtcpAddress, rtpAddress,
    /// session_id}`, plus `extendData` and `subCommand: 3`. No `imei`.
    Answer {
        caller_id: String,
        call_id: u32,
        status: AnswerStatus,
        codec: String,
        rtp_address: String,
        rtcp_address: String,
        session: String,
        extend_data: Option<String>,
    },
    /// 408: `{calleeId, callId, status: 0, imei}`.
    AnswerAck { callee_id: String, call_id: u32 },
    /// 405: `{callerId: <peer>, callId, callType, status: 0, imei}`. The key is
    /// `callerId` even though the caller sends it with the callee's id.
    Cancel {
        to_id: String,
        call_id: u32,
        kind: CallKind,
    },
    /// 409: `{uidTo, callId, status: 3, imei}`.
    EndCall { to_id: String, call_id: u32 },
    /// 406: `{call_id, partner_id, status, logdata, duration, role, imei}`.
    LogEndCall {
        call_id: u32,
        partner_id: String,
        status: EndStatus,
        /// JSON text with the media statistics (see [`log_data`]).
        log_data: String,
        duration_s: u32,
        /// `role`: true for the caller.
        caller: bool,
    },
    /// 12006: `{calleeId, callId, isOnCam, isOnMic, data}`. `isOnMic` 1 shows
    /// our microphone as *muted* on the phone.
    Conf {
        callee_id: String,
        call_id: u32,
        cam_on: Toggle,
        mic_muted: Toggle,
        data: String,
    },
    /// 411 `holdreq` / 413 `unholdreq`: the bundle's wrappers send `{toId}` only.
    Hold {
        to_id: String,
        call_id: u32,
        on: bool,
    },
    /// 12064: `{uidTo, callId, status}`.
    ShareScreen {
        uid_to: String,
        call_id: u32,
        sharing: bool,
    },
}

zalo_redact::redacted_debug!(
    enum OutgoingSignal {
        RequestCall,
        Request,
        RingRing,
        Answer,
        AnswerAck,
        Cancel,
        EndCall,
        LogEndCall,
        Conf,
        Hold,
        ShareScreen,
    }
);

/// `logdata` of [`OutgoingSignal::LogEndCall`], as the native engine fills it.
pub fn log_data(rx_packets: u64, tx_packets: u64) -> String {
    // JSON.stringify order of the engine's object literal.
    Ordered::new()
        .put("Codec", json!(["opus/16000/1", "20"]))
        .put("NewZRTC", 1)
        .put("RxTotalPkt", rx_packets)
        .put("SrtpMode", 1)
        .put("TxTotalPkt", tx_packets)
        .put("sysInfo", "zalor")
        .to_json()
}

impl OutgoingSignal {
    pub fn command(&self) -> SignalCommand {
        match self {
            Self::RequestCall { .. } => SignalCommand::RequestCall,
            Self::Request { .. } => SignalCommand::Request,
            Self::RingRing { .. } => SignalCommand::RingRing,
            Self::Answer { .. } => SignalCommand::Answer,
            Self::AnswerAck { .. } => SignalCommand::AnswerAck,
            Self::Cancel { .. } => SignalCommand::Cancel,
            Self::EndCall { .. } => SignalCommand::EndCall,
            Self::LogEndCall { .. } => SignalCommand::LogEndCall,
            Self::Conf { .. } => SignalCommand::Conf,
            Self::ShareScreen { .. } => SignalCommand::ShareScreen,
            Self::Hold { on: true, .. } => SignalCommand::HoldRequest,
            Self::Hold { on: false, .. } => SignalCommand::UnholdRequest,
        }
    }

    pub fn call_id(&self) -> u32 {
        match self {
            Self::RequestCall { call_id, .. }
            | Self::Request { call_id, .. }
            | Self::RingRing { call_id, .. }
            | Self::Answer { call_id, .. }
            | Self::AnswerAck { call_id, .. }
            | Self::Cancel { call_id, .. }
            | Self::EndCall { call_id, .. }
            | Self::LogEndCall { call_id, .. }
            | Self::Conf { call_id, .. }
            | Self::ShareScreen { call_id, .. }
            | Self::Hold { call_id, .. } => *call_id,
        }
    }

    /// The plaintext of the HTTP `params`, in the bundle's key order. `imei`
    /// is the client id (`getZaloClientID`); the calls that do not send one
    /// ignore it.
    #[allow(clippy::too_many_lines)] // one flat arm per request
    pub fn http_params(&self, imei: &str) -> String {
        match self {
            Self::RequestCall {
                callee_id,
                call_id,
                codec,
                kind,
            } => Ordered::new()
                .put("calleeId", callee_id.as_str())
                .put("callId", *call_id)
                .put("codec", codec.as_str())
                .put("typeRequest", kind.request_type())
                .put("imei", imei),
            Self::Request {
                callee_id,
                call_id,
                rtp_address,
                rtcp_address,
                codec,
                session,
                extend_data,
            } => {
                let ext = extend_data.as_deref().filter(|e| !e.is_empty());
                Ordered::new()
                    .put("calleeId", callee_id.as_str())
                    .put("rtcpAddress", rtcp_address.as_str())
                    .put("rtpAddress", rtp_address.as_str())
                    .put("codec", codec.as_str())
                    .put("session", session.as_str())
                    .put("callId", *call_id)
                    .put("imei", imei)
                    .put_if(ext.is_some(), "extendData", ext.unwrap_or_default())
                    .put_if(ext.is_some(), "subCommand", 3)
            }
            Self::RingRing { caller_id, call_id } => Ordered::new()
                .put("callerId", caller_id.as_str())
                .put("callId", *call_id)
                .put("status", 0)
                .put("imei", imei),
            Self::Answer {
                caller_id,
                call_id,
                status,
                codec,
                rtp_address,
                rtcp_address,
                session,
                extend_data,
            } => {
                let ext = extend_data.as_deref().filter(|e| !e.is_empty());
                Ordered::new()
                    .put("callerId", caller_id.as_str())
                    .put("callId", *call_id)
                    .put("status", status.code())
                    .put("codec", codec.as_str())
                    .put("rtcpAddress", rtcp_address.as_str())
                    .put("rtpAddress", rtp_address.as_str())
                    .put("session_id", session.as_str())
                    .put_if(ext.is_some(), "extendData", ext.unwrap_or_default())
                    .put_if(ext.is_some(), "subCommand", 3)
            }
            Self::AnswerAck { callee_id, call_id } => Ordered::new()
                .put("calleeId", callee_id.as_str())
                .put("callId", *call_id)
                .put("status", 0)
                .put("imei", imei),
            Self::Cancel {
                to_id,
                call_id,
                kind,
            } => Ordered::new()
                .put("callerId", to_id.as_str())
                .put("callId", *call_id)
                .put("callType", kind.call_type())
                .put("status", 0)
                .put("imei", imei),
            Self::EndCall { to_id, call_id } => Ordered::new()
                .put("uidTo", to_id.as_str())
                .put("callId", *call_id)
                .put("status", 3)
                .put("imei", imei),
            Self::LogEndCall {
                call_id,
                partner_id,
                status,
                log_data,
                duration_s,
                caller,
            } => Ordered::new()
                .put("call_id", *call_id)
                .put("partner_id", partner_id.as_str())
                .put("status", status.code())
                .put("logdata", log_data.as_str())
                .put("duration", *duration_s)
                .put("role", *caller)
                .put("imei", imei),
            Self::Conf {
                callee_id,
                call_id,
                cam_on,
                mic_muted,
                data,
            } => Ordered::new()
                .put("calleeId", callee_id.as_str())
                .put("callId", *call_id)
                .put("isOnCam", cam_on.code())
                .put("isOnMic", mic_muted.code())
                .put("data", data.as_str()),
            Self::Hold { to_id, .. } => Ordered::new().put("toId", to_id.as_str()),
            Self::ShareScreen {
                uid_to,
                call_id,
                sharing,
            } => Ordered::new()
                .put("uidTo", uid_to.as_str())
                .put("callId", *call_id)
                .put("status", i64::from(*sharing)),
        }
        .to_json()
    }

    /// Parse the plaintext of `params` back (a fake server, logs, tests).
    pub fn parse_http_params(command: SignalCommand, params: &str) -> Result<Self, SignalError> {
        let v: Value =
            serde_json::from_str(params).map_err(|e| SignalError::Json(e.to_string()))?;
        let m = v.as_object().ok_or(SignalError::NotAnObject)?;
        let s = |k: &'static str| json::string(m.get(k)).ok_or(SignalError::Field(k));
        let s_or_empty = |k: &'static str| json::string_or_empty(m.get(k));
        let id = |k: &'static str| json::uint32(m.get(k)).ok_or(SignalError::Field(k));
        let int = |k: &'static str| json::int(m.get(k)).ok_or(SignalError::Field(k));
        let ext = || json::string(m.get("extendData"));
        Ok(match command {
            SignalCommand::RequestCall => Self::RequestCall {
                callee_id: s("calleeId")?,
                call_id: id("callId")?,
                codec: s_or_empty("codec"),
                kind: CallKind::from_request_type(int("typeRequest")?),
            },
            SignalCommand::Request => Self::Request {
                callee_id: s("calleeId")?,
                call_id: id("callId")?,
                rtp_address: s_or_empty("rtpAddress"),
                rtcp_address: s_or_empty("rtcpAddress"),
                codec: s_or_empty("codec"),
                session: s_or_empty("session"),
                extend_data: ext(),
            },
            SignalCommand::RingRing => Self::RingRing {
                caller_id: s("callerId")?,
                call_id: id("callId")?,
            },
            SignalCommand::Answer => Self::Answer {
                caller_id: s("callerId")?,
                call_id: id("callId")?,
                status: AnswerStatus::from_code(int("status")?),
                codec: s_or_empty("codec"),
                rtp_address: s_or_empty("rtpAddress"),
                rtcp_address: s_or_empty("rtcpAddress"),
                session: s_or_empty("session_id"),
                extend_data: ext(),
            },
            SignalCommand::AnswerAck => Self::AnswerAck {
                callee_id: s("calleeId")?,
                call_id: id("callId")?,
            },
            SignalCommand::Cancel => Self::Cancel {
                to_id: s("callerId")?,
                call_id: id("callId")?,
                kind: CallKind::from_call_type(int("callType")?),
            },
            SignalCommand::EndCall => Self::EndCall {
                to_id: s("uidTo")?,
                call_id: id("callId")?,
            },
            SignalCommand::LogEndCall => Self::LogEndCall {
                call_id: id("call_id")?,
                partner_id: s("partner_id")?,
                status: EndStatus::from_code(int("status")?),
                log_data: s_or_empty("logdata"),
                duration_s: json::uint32(m.get("duration"))
                    .ok_or(SignalError::Field("duration"))?,
                caller: int("role")? != 0,
            },
            SignalCommand::Conf => Self::Conf {
                callee_id: s("calleeId")?,
                call_id: id("callId")?,
                cam_on: Toggle::from_code(int("isOnCam")?),
                mic_muted: Toggle::from_code(int("isOnMic")?),
                data: s_or_empty("data"),
            },
            SignalCommand::ShareScreen => Self::ShareScreen {
                uid_to: s("uidTo")?,
                call_id: id("callId")?,
                sharing: int("status")? != 0,
            },
            SignalCommand::HoldRequest | SignalCommand::UnholdRequest => Self::Hold {
                to_id: s("toId")?,
                call_id: 0,
                on: command == SignalCommand::HoldRequest,
            },
            SignalCommand::HoldResponse | SignalCommand::UnholdResponse => {
                return Err(SignalError::UnknownCommand(command.code()));
            }
        })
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

/// An incoming 1-1 call (control `request`).
#[derive(Clone, PartialEq)]
pub struct IncomingCall {
    pub call_id: u32,
    /// `uidN`: the caller's Zalo id.
    pub caller_id: String,
    /// `uidFrom`: the caller's media UID.
    pub caller_uid: u32,
    /// `uidTo`: our media UID.
    pub callee_uid: u32,
    /// `session`, or `params.sessId`.
    pub session: String,
    /// `params.sessId` as sent (empty when absent). Normally the same as
    /// [`Self::session`]; when it differs, the media session also tries it as
    /// the SRTP key (`docs/re/calls.md` §4.3).
    pub params_sess_id: String,
    /// The caller's relay (`rtpAddress` / `rtcpAddress`, IPv6 from
    /// `extendData.serverAddr[0]`). The callee uses the caller's server.
    pub server: RelayServer,
    /// `params.Dname`.
    pub caller_name: String,
    pub avatar: String,
    pub extend_data: ExtendData,
    pub zrtc_config: Value,
}

zalo_redact::redacted_debug!(struct IncomingCall { call_id, caller_uid, callee_uid });

impl IncomingCall {
    pub fn kind(&self) -> CallKind {
        self.extend_data.kind
    }

    fn parse(d: &Map<String, Value>) -> Result<Self, SignalError> {
        let params = json::maybe_json(d.get("params"));
        let extend_data = ExtendData::parse(params.get("extendData"));
        let first = extend_data.server_addr.first().cloned().unwrap_or_default();
        Ok(Self {
            call_id: json::uint32(d.get("callId")).ok_or(SignalError::Field("callId"))?,
            caller_id: json::string(d.get("uidN")).ok_or(SignalError::Field("uidN"))?,
            caller_uid: json::uint32(d.get("uidFrom")).unwrap_or(0),
            callee_uid: json::uint32(d.get("uidTo")).unwrap_or(0),
            session: json::string(d.get("session"))
                .or_else(|| json::string(params.get("sessId")))
                .unwrap_or_default(),
            params_sess_id: json::string_or_empty(params.get("sessId")),
            server: RelayServer {
                rtp_addr: json::string(d.get("rtpAddress")).unwrap_or(first.rtp_addr),
                rtcp_addr: json::string(d.get("rtcpAddress")).unwrap_or(first.rtcp_addr),
                rtp_ipv6: first.rtp_ipv6,
                rtcp_ipv6: first.rtcp_ipv6,
            },
            caller_name: json::string_or_empty(params.get("Dname")),
            avatar: json::string_or_empty(params.get("avatar")),
            extend_data,
            zrtc_config: params.get("zrtc_config").cloned().unwrap_or(Value::Null),
        })
    }

    fn to_data(&self) -> Value {
        let params = json!({
            "Dname": self.caller_name,
            "avatar": self.avatar,
            "extendData": self.extend_data.to_jsoncpp(),
            "sessId": if self.params_sess_id.is_empty() { &self.session } else { &self.params_sess_id },
            "zrtc_config": self.zrtc_config,
        });
        json!({
            "callId": self.call_id,
            "uidN": self.caller_id,
            "uidFrom": self.caller_uid,
            "uidTo": self.callee_uid,
            "session": self.session,
            "rtpAddress": self.server.rtp_addr,
            "rtcpAddress": self.server.rtcp_addr,
            "params": params.to_string(),
        })
    }
}

/// Why the peer ended the call (control `act`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerEnd {
    EndCall,
    Cancel,
    Reject,
    Busy,
}

impl PeerEnd {
    pub fn act(self) -> &'static str {
        match self {
            Self::EndCall => "end_call",
            Self::Cancel => "cancel",
            Self::Reject => "reject",
            Self::Busy => "busy",
        }
    }
}

/// A peer media toggle (`onoff_camera`, `mute_audio`, `share_screen`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerMedia {
    /// `onoff_camera`: `params.type` 1 on, 0 off.
    Camera { on: bool },
    /// `mute_audio`: `params.type` 1 muted.
    Mic { muted: bool },
    /// The peer put the call on hold. The control's name on the PC session was not seen.
    Hold { on: bool },
    /// `share_screen`: assumed 1 sharing (not captured).
    Screen { sharing: bool },
}

/// One `voip` control.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum CallControl {
    /// `request`: someone calls us.
    Request(Box<IncomingCall>),
    /// `ring_ring`: the callee's device rings.
    RingRing {
        call_id: Option<u32>,
    },
    /// `answer`: the callee picked up (`status` 0) or declined (3). Also
    /// arrives when *our own account* answered on another device.
    Answer {
        call_id: Option<u32>,
        status: AnswerStatus,
        /// `params.rtpSerIp`: the relay the callee chose.
        rtp_ser_ip: Option<String>,
    },
    /// `answer_ack`.
    AnswerAck {
        call_id: Option<u32>,
    },
    /// `end_call` / `cancel` / `reject` / `busy`.
    Ended {
        call_id: Option<u32>,
        reason: PeerEnd,
    },
    PeerMedia {
        call_id: Option<u32>,
        change: PeerMedia,
    },
    /// `group_*`: group calls, not modelled.
    Group {
        act: String,
        data: Value,
    },
    Other {
        act: String,
        data: Value,
    },
}

zalo_redact::redacted_debug!(
    enum CallControl {
        RingRing,
        Answer,
        AnswerAck,
        Ended,
        PeerMedia,
        Group,
        Other,
    },
    nested { Request }
);

/// A `voip` control with its timestamp.
#[derive(Debug, Clone, PartialEq)]
pub struct VoipControl {
    /// `data.ts` (ms since the epoch), when present.
    pub ts_ms: Option<i64>,
    pub control: CallControl,
}

impl VoipControl {
    /// Parse a `controls[i].content` object `{act_type, act, data}`. `data`
    /// may be JSON text (the bundle parses it when it starts with `{` / `[`).
    pub fn parse_content(content: &Value) -> Result<Self, SignalError> {
        let m = content.as_object().ok_or(SignalError::NotAnObject)?;
        let act_type = json::string_or_empty(m.get("act_type"));
        if act_type != "voip" {
            return Err(SignalError::NotVoip(act_type));
        }
        let act = json::string(m.get("act")).ok_or(SignalError::Field("act"))?;
        let data = match m.get("data") {
            Some(Value::String(s)) => {
                serde_json::from_str(s).map_err(|e| SignalError::Json(e.to_string()))?
            }
            Some(v) => v.clone(),
            None => Value::Object(Map::new()),
        };
        Self::parse(&act, &data)
    }

    /// Parse from `act` and the `data` object.
    pub fn parse(act: &str, data: &Value) -> Result<Self, SignalError> {
        let empty = Map::new();
        let d = data.as_object().unwrap_or(&empty);
        let ts_ms = json::int(d.get("ts"));
        let call_id = json::uint32(d.get("callId")).or_else(|| json::uint32(d.get("id")));
        let params = json::maybe_json(d.get("params"));
        let control = match act {
            "request" => CallControl::Request(Box::new(IncomingCall::parse(d)?)),
            "ring_ring" => CallControl::RingRing { call_id },
            "answer" => CallControl::Answer {
                call_id,
                status: AnswerStatus::from_code(
                    json::int(d.get("status"))
                        .filter(|s| *s != 0)
                        .or_else(|| json::int(params.get("status")))
                        .unwrap_or(0),
                ),
                rtp_ser_ip: json::string(params.get("rtpSerIp")),
            },
            "answer_ack" => CallControl::AnswerAck { call_id },
            "end_call" | "cancel" | "reject" | "busy" => CallControl::Ended {
                call_id,
                reason: match act {
                    "end_call" => PeerEnd::EndCall,
                    "cancel" => PeerEnd::Cancel,
                    "reject" => PeerEnd::Reject,
                    _ => PeerEnd::Busy,
                },
            },
            "onoff_camera" | "mute_audio" | "share_screen" => {
                let t = json::int(params.get("type"))
                    .or_else(|| json::int(params.get("status")))
                    .unwrap_or(0);
                CallControl::PeerMedia {
                    call_id,
                    change: match act {
                        "onoff_camera" => PeerMedia::Camera { on: t != 0 },
                        "mute_audio" => PeerMedia::Mic { muted: t == 1 },
                        _ => PeerMedia::Screen { sharing: t == 1 },
                    },
                }
            }
            "holdreq" | "unholdreq" => CallControl::PeerMedia {
                call_id,
                change: PeerMedia::Hold {
                    on: !act.starts_with("un"),
                },
            },
            a if a.starts_with("group_") => CallControl::Group {
                act: a.to_owned(),
                data: data.clone(),
            },
            a => CallControl::Other {
                act: a.to_owned(),
                data: data.clone(),
            },
        };
        Ok(Self { ts_ms, control })
    }

    /// The `content` object (`data` as an object). For fakes and tests.
    /// `Group` / `Other` data is written as it was received (its `ts` too).
    pub fn to_content(&self) -> Value {
        let (act, mut data) = match &self.control {
            CallControl::Request(c) => ("request", c.to_data()),
            CallControl::RingRing { call_id } => ("ring_ring", id_data(*call_id)),
            CallControl::Answer {
                call_id,
                status,
                rtp_ser_ip,
            } => {
                let mut d = id_data(*call_id);
                d["status"] = json!(status.code());
                let mut p = json!({"status": status.code()});
                if let Some(ip) = rtp_ser_ip {
                    p["rtpSerIp"] = json!(ip);
                }
                d["params"] = json!(p.to_string());
                ("answer", d)
            }
            CallControl::AnswerAck { call_id } => ("answer_ack", id_data(*call_id)),
            CallControl::Ended { call_id, reason } => (reason.act(), id_data(*call_id)),
            CallControl::PeerMedia { call_id, change } => {
                let (act, t) = match change {
                    PeerMedia::Hold { on: true } => ("holdreq", true),
                    PeerMedia::Hold { on: false } => ("unholdreq", false),
                    PeerMedia::Camera { on } => ("onoff_camera", *on),
                    PeerMedia::Mic { muted } => ("mute_audio", *muted),
                    PeerMedia::Screen { sharing } => ("share_screen", *sharing),
                };
                let mut d = id_data(*call_id);
                d["params"] = json!(json!({"type": i64::from(t)}).to_string());
                (act, d)
            }
            CallControl::Group { act, data } | CallControl::Other { act, data } => {
                (act.as_str(), data.clone())
            }
        };
        let raw = matches!(
            self.control,
            CallControl::Group { .. } | CallControl::Other { .. }
        );
        if let (false, Some(ts), Some(m)) = (raw, self.ts_ms, data.as_object_mut()) {
            m.insert("ts".into(), json!(ts));
        }
        json!({"act_type": "voip", "act": act, "data": data})
    }

    /// The bundle's age check: a control with `ts` more than
    /// [`CONTROL_MAX_AGE_MS`] before `now_ms` is dropped.
    pub fn is_stale(&self, now_ms: i64) -> bool {
        self.ts_ms
            .is_some_and(|ts| now_ms.saturating_sub(ts) > CONTROL_MAX_AGE_MS)
    }
}

fn id_data(call_id: Option<u32>) -> Value {
    match call_id {
        Some(id) => json!({ "callId": id }),
        None => json!({}),
    }
}
