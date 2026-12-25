//! Typed group call signalling (`docs/re/calls.md` §10).
//!
//! Group calls use a signalling family of their own beside the 1-1 one of [`crate::signal`]:
//!
//! - **Requests** ([`GroupSignal`]): HTTP `GET`s to `/api/voicecall/group/*` on the `voice_call`
//!   domain. The engine's signal number *is* the API id here (12433, 12434, ...). The keys and
//!   their order are the web bundle's wrappers (`requestCallGroup`, `sendAnswerCallGroup`, ...);
//!   the values are what the macOS `ZaloCall` helper puts in them, as zcall-native reproduces them
//!   (`engine-core.js`, checked live against phones and Zalo for macOS). `JSON.stringify` drops
//!   keys the helper leaves undefined, so a key the wrapper names but the helper never fills is
//!   left out here too.
//! - **Controls** ([`GroupControl`]): realtime `voip` controls whose `act` starts with `group_`
//!   (`group_request`, `group_answer`, `group_ring_ring`, `group_end_call`, `group_cancel`,
//!   `group_broadcast`).
//!
//! Most structured values travel as `JsonCpp` text (keys sorted, no spaces, trailing newline) in a
//! `data` field, as the native helper writes them.
//!
//! Nothing here does I/O.

use serde_json::{Map, Value, json};

use crate::json::{self, Ordered, jsoncpp};
use crate::signal::{CallKind, RelayServer, SignalError};

/// The group signal numbers (each equals its API id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GroupCommand {
    /// 12433 `group/requestcall`: ask for an SFU, a session and our media UID.
    RequestCall,
    /// 12434 `group/request`: ring the invited members (caller only).
    Request,
    /// 12435 `group/adduser`: invite more members into a running call.
    AddUser,
    /// 12436 `group/answer`: accept (status 0) or decline (3) a `group_request`.
    Answer,
    /// 12437 `group/cancel`: the caller gives up before anyone answered.
    Cancel,
    /// 12438 `group/endcall`: we leave a connected call.
    EndCall,
    /// 12439 `group/ringring`: our device rings.
    RingRing,
    /// 12445 `group/state`.
    State,
    /// 12446 `group/finish`: the call record (stats, duration).
    Finish,
    /// 12447 `group/notify`.
    Notify,
    /// 12097 `group/ping`: periodic keep-alive with our state.
    Ping,
    /// 12098 `group/broadcast`: our state (mic, camera) to the others.
    Broadcast,
    /// 12043 `group/join`.
    Join,
    /// 12044 `group/sharescreen`: screen share on / off.
    ShareScreen,
}

impl GroupCommand {
    pub const ALL: [Self; 14] = [
        Self::RequestCall,
        Self::Request,
        Self::AddUser,
        Self::Answer,
        Self::Cancel,
        Self::EndCall,
        Self::RingRing,
        Self::State,
        Self::Finish,
        Self::Notify,
        Self::Ping,
        Self::Broadcast,
        Self::Join,
        Self::ShareScreen,
    ];

    /// The signal number, which is also the API id.
    pub fn code(self) -> u16 {
        match self {
            Self::RequestCall => 12433,
            Self::Request => 12434,
            Self::AddUser => 12435,
            Self::Answer => 12436,
            Self::Cancel => 12437,
            Self::EndCall => 12438,
            Self::RingRing => 12439,
            Self::State => 12445,
            Self::Finish => 12446,
            Self::Notify => 12447,
            Self::Ping => 12097,
            Self::Broadcast => 12098,
            Self::Join => 12043,
            Self::ShareScreen => 12044,
        }
    }

    pub fn api_id(self) -> u32 {
        u32::from(self.code())
    }

    pub fn from_code(code: u16) -> Result<Self, SignalError> {
        Self::ALL
            .into_iter()
            .find(|c| c.code() == code)
            .ok_or(SignalError::UnknownCommand(code))
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::RequestCall => "/api/voicecall/group/requestcall",
            Self::Request => "/api/voicecall/group/request",
            Self::AddUser => "/api/voicecall/group/adduser",
            Self::Answer => "/api/voicecall/group/answer",
            Self::Cancel => "/api/voicecall/group/cancel",
            Self::EndCall => "/api/voicecall/group/endcall",
            Self::RingRing => "/api/voicecall/group/ringring",
            Self::State => "/api/voicecall/group/state",
            Self::Finish => "/api/voicecall/group/finish",
            Self::Notify => "/api/voicecall/group/notify",
            Self::Ping => "/api/voicecall/group/ping",
            Self::Broadcast => "/api/voicecall/group/broadcast",
            Self::Join => "/api/voicecall/group/join",
            Self::ShareScreen => "/api/voicecall/group/sharescreen",
        }
    }
}

/// `callType` of a group call: 0 voice, 1 video.
pub fn call_type(kind: CallKind) -> i64 {
    kind.call_type()
}

/// Our state as 12097 / 12098 / 12043 / 12044 carry it. On the wire `audioState` 1 is muted and
/// `videoState` 1 is **camera off** (the inverse of "camera on").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemberStateWire {
    pub call_id: u32,
    pub host_call: u32,
    /// Our media UID.
    pub user_id: u32,
    /// 3 = in the call.
    pub call_state: i64,
    pub muted: bool,
    pub camera_on: bool,
}

impl MemberStateWire {
    pub fn audio_state(&self) -> i64 {
        i64::from(self.muted)
    }

    pub fn video_state(&self) -> i64 {
        i64::from(!self.camera_on)
    }
}

/// The call's display data that the caller hands the server (12433 / 12434 / 12435).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct GroupInfo {
    /// The Zalo group id (the conversation's id without its prefix).
    pub group_id: String,
    pub name: String,
    pub avatar: String,
    /// The bundle's `group_call_max_users` (8 when unknown).
    pub max_users: u32,
}

zalo_redact::redacted_debug!(struct GroupInfo { max_users });

/// The default `maxUsers`.
pub const DEFAULT_MAX_USERS: u32 = 8;

/// One group signal.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum GroupSignal {
    /// 12433. `invitees` are the Zalo ids of the members to ring.
    RequestCall {
        call_id: u32,
        info: GroupInfo,
        invitees: Vec<String>,
    },
    /// 12434, after the SFU accepted our `InitZRTP`. `server` is the SFU in use.
    Request {
        call_id: u32,
        kind: CallKind,
        info: GroupInfo,
        host_call: u32,
        session: String,
        server: RelayServer,
        invitees: Vec<String>,
    },
    /// 12435: invite `invitees` (Zalo ids) into the running call. The `data` value is
    /// inferred from 12434's (not seen).
    AddUser {
        call_id: u32,
        kind: CallKind,
        info: GroupInfo,
        host_call: u32,
        session: String,
        invitees: Vec<String>,
    },
    /// 12436: `status` 0 accept, 3 decline.
    Answer {
        call_id: u32,
        kind: CallKind,
        host_call: u32,
        /// The `groupId` of the `group_request` (a number).
        group_id: u32,
        status: i64,
    },
    /// 12437.
    Cancel {
        call_id: u32,
        kind: CallKind,
        host_call: u32,
        group_id: u32,
    },
    /// 12438.
    EndCall {
        call_id: u32,
        kind: CallKind,
        host_call: u32,
        group_id: u32,
        duration_s: u32,
        /// 0 normally (7 for the helper's reasons 19-23).
        status: i64,
    },
    /// 12439.
    RingRing { call_id: u32, host_call: u32 },
    /// 12445.
    State {
        call_id: u32,
        host_call: u32,
        kind: CallKind,
    },
    /// 12446. `status` 50 when we were connected.
    Finish {
        call_id: u32,
        kind: CallKind,
        host_call: u32,
        duration_s: u32,
        status: i64,
        /// When we joined, Unix milliseconds.
        join_time_ms: i64,
        rx_packets: u64,
        tx_packets: u64,
    },
    /// 12097.
    Ping(MemberStateWire),
    /// 12098.
    Broadcast(MemberStateWire),
    /// 12043: join a call from its chat card (`docs/re/calls.md` §10.8). The keys are the PC
    /// bundle's, the values those of Zalo Android's socket command 457.
    Join {
        state: MemberStateWire,
        /// Our own Zalo id (`userId`).
        user: String,
        status: i64,
        src_join_call: i64,
        data: String,
    },
    /// 12044. `share_screen_id` is 0 until the server's answer named one.
    ShareScreen {
        state: MemberStateWire,
        sharing: bool,
        share_screen_id: u32,
    },
}

zalo_redact::redacted_debug!(
    enum GroupSignal {
        RequestCall,
        Request,
        AddUser,
        Answer,
        Cancel,
        EndCall,
        RingRing,
        State,
        Finish,
        Ping,
        Broadcast,
        Join,
        ShareScreen,
    }
);

fn ids_jsoncpp(ids: &[String]) -> String {
    jsoncpp(&json!(ids))
}

impl GroupSignal {
    pub fn command(&self) -> GroupCommand {
        match self {
            Self::RequestCall { .. } => GroupCommand::RequestCall,
            Self::Request { .. } => GroupCommand::Request,
            Self::AddUser { .. } => GroupCommand::AddUser,
            Self::Answer { .. } => GroupCommand::Answer,
            Self::Cancel { .. } => GroupCommand::Cancel,
            Self::EndCall { .. } => GroupCommand::EndCall,
            Self::RingRing { .. } => GroupCommand::RingRing,
            Self::State { .. } => GroupCommand::State,
            Self::Finish { .. } => GroupCommand::Finish,
            Self::Ping(_) => GroupCommand::Ping,
            Self::Broadcast(_) => GroupCommand::Broadcast,
            Self::Join { .. } => GroupCommand::Join,
            Self::ShareScreen { .. } => GroupCommand::ShareScreen,
        }
    }

    pub fn call_id(&self) -> u32 {
        match self {
            Self::RequestCall { call_id, .. }
            | Self::Request { call_id, .. }
            | Self::AddUser { call_id, .. }
            | Self::Answer { call_id, .. }
            | Self::Cancel { call_id, .. }
            | Self::EndCall { call_id, .. }
            | Self::RingRing { call_id, .. }
            | Self::State { call_id, .. }
            | Self::Finish { call_id, .. } => *call_id,
            Self::Ping(s) | Self::Broadcast(s) => s.call_id,
            Self::Join { state, .. } | Self::ShareScreen { state, .. } => state.call_id,
        }
    }

    /// The plaintext of the HTTP `params`, in the bundle's key order.
    #[allow(clippy::too_many_lines)] // one flat arm per request
    pub fn http_params(&self) -> String {
        match self {
            Self::RequestCall {
                call_id,
                info,
                invitees,
            } => Ordered::new()
                .put("groupId", info.group_id.as_str())
                .put("callId", *call_id)
                // The helper's constant (voice and video alike); the kind goes in 12434.
                .put("typeRequest", 1)
                .put(
                    "data",
                    jsoncpp(&json!({
                        "extraData": "",
                        "groupAvatar": info.avatar,
                        "groupId": info.group_id,
                        "groupName": info.name,
                        "maxUsers": info.max_users,
                        "noiseId": ids_jsoncpp(invitees),
                    })),
                )
                .put("partners", ids_jsoncpp(invitees)),
            Self::Request {
                call_id,
                kind,
                info,
                host_call,
                session,
                server,
                invitees,
            } => Ordered::new()
                .put("callId", *call_id)
                .put("callType", call_type(*kind))
                .put("data", request_data(info, *host_call, server, invitees))
                .put("session", session.as_str())
                .put("partners", ids_jsoncpp(invitees))
                .put("groupId", info.group_id.as_str()),
            Self::AddUser {
                call_id,
                kind,
                info,
                host_call,
                session,
                invitees,
            } => Ordered::new()
                .put("callId", *call_id)
                .put("callType", call_type(*kind))
                .put("hostCall", *host_call)
                .put(
                    "data",
                    jsoncpp(&json!({
                        "groupAvatar": info.avatar,
                        "groupName": info.name,
                        "hostCall": host_call,
                        "maxUsers": info.max_users,
                        "noiseId": invitees,
                    })),
                )
                .put("session", session.as_str())
                .put("partners", ids_jsoncpp(invitees)),
            Self::Answer {
                call_id,
                kind,
                host_call,
                group_id,
                status,
            } => Ordered::new()
                .put("callId", *call_id)
                .put("hostCall", *host_call)
                .put(
                    "data",
                    jsoncpp(&json!({
                        "callType": call_type(*kind),
                        "codec": "",
                        "extendData": "",
                        "groupId": group_id,
                        "status": status,
                    })),
                ),
            Self::Cancel {
                call_id,
                kind,
                host_call,
                group_id,
            } => Ordered::new()
                .put("callId", *call_id)
                .put("hostCall", *host_call)
                .put(
                    "data",
                    jsoncpp(&json!({
                        "callType": call_type(*kind),
                        "duration": 0,
                        "extraData": "",
                        "groupId": group_id,
                    })),
                ),
            Self::EndCall {
                call_id,
                kind,
                host_call,
                group_id,
                duration_s,
                status,
            } => Ordered::new()
                .put("callId", *call_id)
                .put("hostCall", *host_call)
                .put(
                    "data",
                    jsoncpp(&json!({
                        "callType": call_type(*kind),
                        "duration": duration_s,
                        "extraData": "",
                        "groupId": group_id,
                        "status": status,
                    })),
                ),
            Self::RingRing { call_id, host_call } => Ordered::new()
                .put("callId", *call_id)
                .put("hostCall", *host_call)
                .put(
                    "data",
                    jsoncpp(&json!({"callType": 1, "extraData": "", "status": 1})),
                ),
            Self::State {
                call_id,
                host_call,
                kind,
            } => Ordered::new()
                .put("callId", *call_id)
                .put("hostCall", *host_call)
                .put("callType", call_type(*kind)),
            Self::Finish {
                call_id,
                kind,
                host_call,
                duration_s,
                status,
                join_time_ms,
                rx_packets,
                tx_packets,
            } => Ordered::new()
                .put("callId", *call_id)
                .put("callType", call_type(*kind))
                .put(
                    "data",
                    Ordered::new()
                        .put("Codec", json!(["opus/16000/1", "20"]))
                        .put("RxTotalPkt", *rx_packets)
                        .put("TxTotalPkt", *tx_packets)
                        .put("sysInfo", "zalor")
                        .to_json(),
                )
                .put("duration", *duration_s)
                .put("hostCall", *host_call)
                .put("status", *status)
                .put("joinTime", *join_time_ms),
            Self::Ping(s) | Self::Broadcast(s) => Ordered::new()
                .put("callId", s.call_id)
                .put("hostCall", s.host_call)
                .put("userId", s.user_id)
                .put("callstate", s.call_state)
                .put("audiostate", s.audio_state())
                .put("videostate", s.video_state()),
            Self::Join {
                state,
                user,
                status,
                src_join_call,
                data,
            } => Ordered::new()
                // A number when it is one, as Android sends it.
                .put(
                    "userId",
                    user.parse::<u64>()
                        .map_or_else(|_| json!(user), |n| json!(n)),
                )
                .put("callId", state.call_id)
                .put("hostCall", state.host_call)
                .put("status", *status)
                .put("srcJoinCall", *src_join_call)
                .put("audiostate", state.audio_state())
                .put("videostate", state.video_state())
                .put("data", data.as_str()),
            Self::ShareScreen {
                state,
                sharing,
                share_screen_id,
            } => Ordered::new()
                .put("userId", state.user_id)
                .put("callId", state.call_id)
                .put("hostCall", state.host_call)
                .put("status", i64::from(*sharing))
                .put("audiostate", state.audio_state())
                .put("videostate", state.video_state())
                .put(
                    "data",
                    jsoncpp(&json!({ "shareScreenId": share_screen_id })),
                ),
        }
        .to_json()
    }
}

/// 12434's `data`: our SFU and the ringing data, the inner `data` a `JsonCpp` string of its own.
fn request_data(
    info: &GroupInfo,
    host_call: u32,
    server: &RelayServer,
    invitees: &[String],
) -> String {
    let inner = jsoncpp(&json!({
        "groupAvatar": info.avatar,
        "groupName": info.name,
        "hostCall": host_call,
        "maxUsers": info.max_users,
        "noiseId": invitees,
    }));
    jsoncpp(&json!({
        "codec": "",
        "data": inner,
        "extendData": "",
        "rtcpAddress": server.rtcp_addr,
        "rtcpAddressIPv6": server.rtcp_ipv6,
        "rtpAddress": server.rtp_addr,
        "rtpAddressIPv6": server.rtp_ipv6,
    }))
}

/// The SFU, session and media config of a group call (`callSetting`).
#[derive(Clone, PartialEq, Default)]
pub struct GroupCallSetting {
    /// The SFU candidates (`servers[]`, `"ip:port"`, port 3000 in captures).
    pub servers: Vec<RelayServer>,
    /// The session (`sessId` of the group `InitZRTP`).
    pub session: String,
    /// `zrtcConfig`: `srtpKey` (empty: plain RTP), `srtpNoSeq`, `audSrtpNoSeq`, `groupcall`
    /// (spatial layers), `maxWidth` / `maxHeight`, `maxShrScreenBr`, ...
    pub zrtc_config: Value,
}

zalo_redact::redacted_debug!(
    struct GroupCallSetting {}
);

impl GroupCallSetting {
    /// From a `callSetting` object or JSON text of one.
    pub fn parse(v: Option<&Value>) -> Self {
        let m = json::maybe_json(v);
        let servers = match m.get("servers") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_object)
                .map(RelayServer::from_map)
                .filter(|s| !s.rtp_addr.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        let cfg = json::maybe_json(m.get("zrtcConfig").or_else(|| m.get("zrtc_config")));
        Self {
            servers,
            session: json::string_or_empty(m.get("session")),
            zrtc_config: Value::Object(cfg),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "servers": self.servers.iter().map(RelayServer::to_server_entry).collect::<Vec<_>>(),
            "session": self.session,
            "zrtcConfig": self.zrtc_config.to_string(),
        })
    }

    /// `zrtcConfig.srtpKey`: the group SRTP key input. Empty means plain RTP.
    pub fn srtp_key(&self) -> &str {
        self.zrtc_config
            .get("srtpKey")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    /// `srtpNoSeq` (video) and `audSrtpNoSeq` (audio, defaulting to `srtpNoSeq`).
    pub fn no_seq(&self) -> (bool, bool) {
        let v = json::int(self.zrtc_config.get("srtpNoSeq")).unwrap_or(0) != 0;
        let a = json::int(self.zrtc_config.get("audSrtpNoSeq")).map_or(v, |n| n != 0);
        (v, a)
    }
}

/// Milliseconds of an `interval` value: seconds when it is small (the unit is not known).
pub fn interval_ms(v: Option<&Value>) -> Option<u64> {
    let n = json::int(v).filter(|n| *n > 0)?;
    let n = u64::try_from(n).ok()?;
    Some(if n < 1000 { n * 1000 } else { n })
}

/// The answer to 12433. The fields come in `data` and / or in a nested `data` / `params`.
#[derive(Clone, PartialEq, Default)]
pub struct GroupRequestCallResponse {
    pub status: i64,
    pub msg: String,
    /// The call id the server settled on (when it changed ours).
    pub call_id: Option<u32>,
    /// `hostCall`: our media UID as the host.
    pub host_call: u32,
    /// The server's numeric `groupId`, when it fits a signed 32-bit int.
    pub group_id: Option<u32>,
    /// The 12097 period.
    pub ping_interval_ms: Option<u64>,
    pub setting: GroupCallSetting,
    /// The media UIDs being rung (`toId`).
    pub to_ids: Vec<u32>,
    /// `noise`: the Zalo ids, as sent (a list in `toId` order or a map).
    pub noise: Value,
    /// Who could not be rung, with why ([`crate::group_call::MemberOutcome::from_failed_code`]).
    pub failed: Vec<(String, i64)>,
}

zalo_redact::redacted_debug!(struct GroupRequestCallResponse { status, call_id, host_call, group_id, ping_interval_ms });

fn merged(data: &Value) -> Map<String, Value> {
    let mut m = data.as_object().cloned().unwrap_or_default();
    for k in ["data", "params"] {
        let inner = json::maybe_json(m.get(k));
        for (k, v) in inner {
            m.entry(k).or_insert(v);
        }
    }
    m
}

fn uid_list(v: Option<&Value>) -> Vec<u32> {
    let v = match v {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    match v {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| json::uint32(Some(x)))
            .filter(|u| *u != 0)
            .collect(),
        _ => Vec::new(),
    }
}

/// `failedId`: `{"<zalo id>": code}`, the people the server could not ring (read from the
/// Android client, never seen on the wire).
fn failed_ids(v: Option<&Value>) -> Vec<(String, i64)> {
    let parsed;
    let v = match v {
        Some(Value::String(s)) => {
            parsed = serde_json::from_str(s).unwrap_or(Value::Null);
            &parsed
        }
        Some(v) => v,
        None => return Vec::new(),
    };
    v.as_object().map_or_else(Vec::new, |m| {
        m.iter()
            .filter_map(|(k, v)| Some((k.clone(), json::int(Some(v))?)))
            .collect()
    })
}

impl GroupRequestCallResponse {
    pub fn parse(data: &Value) -> Self {
        let m = merged(data);
        let noise = match m.get("noise") {
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        Self {
            status: json::int(m.get("status")).unwrap_or(0),
            msg: json::string_or_empty(m.get("msg")),
            call_id: json::uint32(m.get("callId")).filter(|c| *c != 0),
            host_call: json::uint32(m.get("hostCall")).unwrap_or(0),
            group_id: json::uint32(m.get("groupId")).filter(|g| *g < 0x8000_0000),
            ping_interval_ms: interval_ms(m.get("interval")),
            setting: GroupCallSetting::parse(m.get("callSetting")),
            to_ids: uid_list(m.get("toId")),
            noise,
            failed: failed_ids(m.get("failedId")),
        }
    }

    /// Usable: status 0, a session, an SFU and our UID.
    pub fn is_ok(&self) -> bool {
        self.status == 0
            && !self.setting.session.is_empty()
            && !self.setting.servers.is_empty()
            && self.host_call != 0
    }

    /// Media UID → Zalo id pairs from `toId` and `noise` (a list in `toId` order, or a map
    /// either way round). Only pairs whose Zalo id is in `invited` count.
    pub fn invitee_map(&self, invited: &[String]) -> Vec<(u32, String)> {
        let known = |id: &str| invited.iter().any(|x| x == id);
        let mut out = Vec::new();
        match &self.noise {
            Value::Array(a) if a.len() == self.to_ids.len() => {
                for (uid, id) in self.to_ids.iter().zip(a) {
                    if let Some(id) = json::string(Some(id)).filter(|i| known(i)) {
                        out.push((*uid, id));
                    }
                }
            }
            Value::Object(m) => {
                for (k, v) in m {
                    let v = json::string(Some(v)).unwrap_or_default();
                    if known(&v) {
                        if let Ok(uid) = k.parse() {
                            out.push((uid, v));
                        }
                    } else if known(k)
                        && let Some(uid) = json::uint32(Some(&Value::String(v)))
                    {
                        out.push((uid, k.clone()));
                    }
                }
            }
            _ => {}
        }
        out
    }
}

/// The `shareScreenId` of the answer to 12044 (0 when absent).
pub fn share_screen_id(data: &Value) -> u32 {
    let m = merged(data);
    json::uint32(m.get("shareScreenId")).unwrap_or(0)
}

/// The `error` of the answer to 12097 (0 or absent: fine; -3 "List incall empty").
pub fn ping_error(data: &Value) -> i64 {
    let m = merged(data);
    json::int(m.get("error")).unwrap_or(0)
}

/// A member as `group_request.partnerInfo` and `group_broadcast` describe it.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct MemberInfo {
    /// Media UID.
    pub uid: u32,
    pub name: String,
    pub avatar: String,
    /// `callState` 3: in the call (otherwise being rung).
    pub in_call: bool,
    pub muted: bool,
    pub camera_on: bool,
}

zalo_redact::redacted_debug!(struct MemberInfo { uid, in_call, muted, camera_on });

/// Someone's group call (control `group_request`).
#[derive(Clone, PartialEq)]
pub struct GroupInvite {
    /// `id`.
    pub call_id: u32,
    /// `hostCall`: the caller's media UID.
    pub host_call: u32,
    /// `groupId` as sent (a number; whether it is the Zalo group id is not known).
    pub group_id: String,
    /// `receiverId`: our media UID.
    pub receiver_uid: u32,
    pub kind: CallKind,
    pub setting: GroupCallSetting,
    pub members: Vec<MemberInfo>,
    pub ping_interval_ms: Option<u64>,
    pub group_name: String,
    pub group_avatar: String,
    /// `Dname`, when sent.
    pub inviter_name: String,
}

zalo_redact::redacted_debug!(struct GroupInvite { call_id, host_call, receiver_uid, ping_interval_ms });

impl GroupInvite {
    fn parse(d: &Map<String, Value>) -> Result<Self, SignalError> {
        let receiver_uid = json::uint32(d.get("receiverId")).unwrap_or(0);
        let members = match d.get("partnerInfo") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|p| {
                    let uid = json::uint32(p.get("userId")).filter(|u| *u != 0)?;
                    Some(MemberInfo {
                        uid,
                        name: json::string_or_empty(p.get("name")),
                        avatar: json::string_or_empty(p.get("avatar")),
                        in_call: json::int(p.get("callState")) == Some(3),
                        muted: json::int(p.get("audioState")) == Some(1),
                        camera_on: json::int(p.get("videoState")) != Some(1),
                    })
                })
                .filter(|m| m.uid != receiver_uid)
                .collect(),
            _ => Vec::new(),
        };
        let mut setting = GroupCallSetting::parse(d.get("callSetting"));
        if setting.session.is_empty() {
            setting.session = json::string_or_empty(d.get("session"));
        }
        Ok(Self {
            call_id: json::uint32(d.get("id"))
                .or_else(|| json::uint32(d.get("callId")))
                .ok_or(SignalError::Field("id"))?,
            host_call: json::uint32(d.get("hostCall")).unwrap_or(0),
            group_id: json::string_or_empty(d.get("groupId")),
            receiver_uid,
            kind: CallKind::from_call_type(json::int(d.get("callType")).unwrap_or(0)),
            setting,
            members,
            ping_interval_ms: interval_ms(d.get("interval")),
            group_name: json::string_or_empty(d.get("groupName")),
            group_avatar: json::string_or_empty(d.get("groupAvatar")),
            inviter_name: json::string_or_empty(d.get("Dname")),
        })
    }

    /// Enough to answer: a session, an SFU and our UID.
    pub fn is_answerable(&self) -> bool {
        !self.setting.session.is_empty()
            && !self.setting.servers.is_empty()
            && self.receiver_uid != 0
    }

    /// The numeric `groupId` for 12436 / 12437 / 12438 (0 when it is not one).
    pub fn group_id_num(&self) -> u32 {
        self.group_id.parse().unwrap_or(0)
    }

    /// The control `data` (for fakes and tests).
    pub fn to_data(&self) -> Value {
        let partners: Vec<Value> = self
            .members
            .iter()
            .map(|m| {
                json!({
                    "userId": m.uid,
                    "name": m.name,
                    "avatar": m.avatar,
                    "callState": if m.in_call { 3 } else { 1 },
                    "audioState": i64::from(m.muted),
                    "videoState": i64::from(!m.camera_on),
                })
            })
            .collect();
        let mut d = json!({
            "id": self.call_id,
            "hostCall": self.host_call,
            "groupId": self.group_id,
            "receiverId": self.receiver_uid,
            "callType": call_type(self.kind),
            "callSetting": self.setting.to_value().to_string(),
            "partnerInfo": partners,
            "groupName": self.group_name,
            "groupAvatar": self.group_avatar,
        });
        if let Some(ms) = self.ping_interval_ms {
            d["interval"] = json!(ms / 1000);
        }
        if !self.inviter_name.is_empty() {
            d["Dname"] = json!(self.inviter_name);
        }
        d
    }
}

/// One `group_*` control.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum GroupControl {
    /// `group_request`: a group call rings us.
    Request(Box<GroupInvite>),
    /// `group_answer`: `who` answered (our own UID: we answered on another device). `status`
    /// 0 (or absent): joined; else why not (Android's reading of it, unverified on the PC
    /// session).
    Answer {
        call_id: Option<u32>,
        who: u32,
        status: i64,
    },
    /// `group_ring_ring`: `who` is being rung.
    RingRing {
        call_id: Option<u32>,
        who: u32,
    },
    /// `group_end_call`: `who` left (ours: we were dropped, or the echo of our 12438).
    /// `status` 1: their connection failed (Android's reading, unverified).
    EndCall {
        call_id: Option<u32>,
        who: u32,
        status: i64,
    },
    /// `group_cancel`: the caller gave up (or we declined elsewhere).
    Cancel {
        call_id: Option<u32>,
        who: u32,
    },
    /// `group_broadcast`: a member's state, every few seconds.
    Broadcast {
        call_id: Option<u32>,
        who: u32,
        in_call: bool,
        muted: bool,
        camera_on: bool,
    },
    Other {
        act: String,
        data: Value,
    },
}

zalo_redact::redacted_debug!(
    enum GroupControl {
        Answer,
        RingRing,
        EndCall,
        Cancel,
        Broadcast,
        Other,
    },
    nested { Request }
);

impl GroupControl {
    /// Parse a `group_*` control from its `act` and `data` object.
    pub fn parse(act: &str, data: &Value) -> Result<Self, SignalError> {
        let empty = Map::new();
        let d = data.as_object().unwrap_or(&empty);
        let call_id = json::uint32(d.get("id")).or_else(|| json::uint32(d.get("callId")));
        let who = json::uint32(d.get("userId"))
            .or_else(|| json::uint32(d.get("fromId")))
            .unwrap_or(0);
        Ok(match act {
            "group_request" => Self::Request(Box::new(GroupInvite::parse(d)?)),
            "group_answer" => Self::Answer {
                call_id,
                who,
                status: json::int(d.get("status")).unwrap_or(0),
            },
            "group_ring_ring" => Self::RingRing { call_id, who },
            "group_end_call" => Self::EndCall {
                call_id,
                who,
                status: json::int(d.get("status")).unwrap_or(0),
            },
            "group_cancel" => Self::Cancel { call_id, who },
            "group_broadcast" => Self::Broadcast {
                call_id,
                who,
                in_call: json::int(d.get("callState")) == Some(3),
                muted: json::int(d.get("audioState")) == Some(1),
                camera_on: json::int(d.get("videoState")) != Some(1),
            },
            a => Self::Other {
                act: a.to_owned(),
                data: data.clone(),
            },
        })
    }

    /// The call this control is about, when it says.
    pub fn call_id(&self) -> Option<u32> {
        match self {
            Self::Request(i) => Some(i.call_id),
            Self::Answer { call_id, .. }
            | Self::RingRing { call_id, .. }
            | Self::EndCall { call_id, .. }
            | Self::Cancel { call_id, .. }
            | Self::Broadcast { call_id, .. } => *call_id,
            Self::Other { .. } => None,
        }
    }

    /// `act` and `data`, the shape [`Self::parse`] reads (for fakes and tests).
    pub fn to_act_data(&self) -> (String, Value) {
        let base = |call_id: &Option<u32>, who: u32| {
            let mut d = json!({ "userId": who });
            if let Some(id) = call_id {
                d["id"] = json!(id);
            }
            d
        };
        match self {
            Self::Request(i) => ("group_request".into(), i.to_data()),
            Self::Answer {
                call_id,
                who,
                status,
            } => {
                let mut d = base(call_id, *who);
                d["status"] = json!(status);
                ("group_answer".into(), d)
            }
            Self::RingRing { call_id, who } => ("group_ring_ring".into(), base(call_id, *who)),
            Self::EndCall {
                call_id,
                who,
                status,
            } => {
                let mut d = base(call_id, *who);
                d["status"] = json!(status);
                ("group_end_call".into(), d)
            }
            Self::Cancel { call_id, who } => ("group_cancel".into(), base(call_id, *who)),
            Self::Broadcast {
                call_id,
                who,
                in_call,
                muted,
                camera_on,
            } => {
                let mut d = base(call_id, *who);
                d["callState"] = json!(if *in_call { 3 } else { 1 });
                d["audioState"] = json!(i64::from(*muted));
                d["videoState"] = json!(i64::from(!*camera_on));
                ("group_broadcast".into(), d)
            }
            Self::Other { act, data } => (act.clone(), data.clone()),
        }
    }
}
