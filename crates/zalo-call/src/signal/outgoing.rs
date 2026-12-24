//! The signals a client sends over HTTP.

use super::{AnswerStatus, CallKind, EndStatus, SignalCommand, SignalError, Toggle};
use crate::json::{self, Ordered};
use serde_json::{Value, json};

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
