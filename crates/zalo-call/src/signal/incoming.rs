//! What arrives for a call: the ring, peer state and controls.

use super::{AnswerStatus, CONTROL_MAX_AGE_MS, CallKind, ExtendData, RelayServer, SignalError};
use crate::json::{self};
use serde_json::{Map, Value, json};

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

    pub(super) fn parse(d: &Map<String, Value>) -> Result<Self, SignalError> {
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

    pub(super) fn to_data(&self) -> Value {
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

pub(super) fn id_data(call_id: Option<u32>) -> Value {
    match call_id {
        Some(id) => json!({ "callId": id }),
        None => json!({}),
    }
}
