//! JSON shapes of Zalo's E2EE requests and answers (`docs/re/e2ee.md` §2–§8).
//!
//! Websocket requests go out as `{data: <body>, reqId}` (the realtime client
//! wraps them); the functions here build `<body>` and read the answer's inner
//! `data`. All shapes are from the PC bundle (`SignalServer` and the
//! `e2ee-socket-api-service`), and 540/541/543/545/563 also from capture web-1.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zalo_sync::keys::PublicKey;

use crate::b64;
use crate::identity::{LocalIdentity, OneTimePreKey, PreKeyBundle};

/// Websocket commands (`SignalCommands` in the bundle).
pub mod cmd {
    pub const SUBMIT_BUNDLE: u16 = 540;
    pub const GET_BUNDLE: u16 = 541;
    pub const SUBMIT_PREKEYS: u16 = 542;
    pub const INIT_SESSION: u16 = 543;
    pub const ACK_INIT_SESSION: u16 = 544;
    /// Also `INIT_SESSION_MOBILE`.
    pub const DONE_PROCESS_SESSION: u16 = 545;
    pub const DELETE_KEY: u16 = 547;
    pub const NOTIFY_DELETE_KEY: u16 = 548;
    pub const REQUEST_PREKEYS: u16 = 549;
    pub const SUBDEVICE_UNSUPPORT: u16 = 550;
    pub const RECEIVE_ONEONE: u16 = 551;
    pub const RECEIVE_GROUP: u16 = 552;
    pub const DELIVER_SEEN_ONEONE: u16 = 553;
    pub const DELIVER_SEEN_GROUP: u16 = 554;
    /// Group sender-key stale notice (`ACK_GROUP_SESSIONS_STALE`).
    pub const ACK_GROUP_SESSIONS_STALE: u16 = 546;
    /// A member could not process our 561 (`ACK_PROCESS_INIT_GROUP_FAILED`).
    pub const ACK_PROCESS_INIT_GROUP_FAILED: u16 = 559;
    /// A sender key, pairwise encrypted.
    pub const INIT_SESSION_GROUP: u16 = 561;
    pub const CHECK_COMPATIBLE_GROUP: u16 = 562;
    pub const DOWNGRADE_E2EE_GROUP: u16 = 582;
    pub const PUSH_MISS: u16 = 535;
    pub const GET_LIST_USER_E2EE: u16 = 563;
    pub const GET_KEY_ID: u16 = 564;
    pub const DISABLE_E2EE: u16 = 580;
    pub const ENABLE_E2EE: u16 = 581;
    /// The queues of E2EE messages (server config `socket.e2ee_queues`
    /// default): 513/713 PC offline 1-1, 515/715 Web offline 1-1, 514 group offline.
    pub const E2EE_QUEUES: [u16; 5] = [513, 514, 515, 713, 715];
}

/// 543 `type` (`sessionData.type` on the receiving side): 1 when the
/// sender turns E2EE on with the peer (`initType "enable"`) or forwards its
/// other devices (`sendInitMsg(…, forwardSubdevice)`), else 0 (a re-init).
pub const INIT_TYPE_ENABLE: i64 = 1;
/// 544 `type`: `ACK_TYPE.SUCCESS`.
pub const ACK_SUCCESS: i64 = 1;
/// 544 `type`: `ACK_TYPE.FAILED`.
pub const ACK_FAILED: i64 = 0;

/// 541 / 540 error codes (`getErrorCode` in the bundle).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundleError {
    Unknown,
    /// -2: the device has no bundle.
    KeyNotExist,
    /// -3: the client does not support E2EE.
    NotSupported,
    Timeout,
    /// -5: one of our own devices does not support E2EE.
    MySubdevicesNotSupported,
    GroupPermission,
    /// -7: a device has been inactive too long.
    DeviceInactive,
    Blocked,
    /// -9: one of our own devices has no bundle (e.g. the phone never registered).
    MySubdevicesKeyNotExist,
    Blacklist,
    MeInBlacklist,
    NotSupportE2eDefault,
}

impl BundleError {
    pub fn from_code(code: i64) -> Self {
        match code {
            -2 => Self::KeyNotExist,
            -3 => Self::NotSupported,
            -4 => Self::Timeout,
            -5 => Self::MySubdevicesNotSupported,
            -6 => Self::GroupPermission,
            -7 => Self::DeviceInactive,
            -8 => Self::Blocked,
            -9 => Self::MySubdevicesKeyNotExist,
            -10 => Self::Blacklist,
            -11 => Self::MeInBlacklist,
            -12 => Self::NotSupportE2eDefault,
            _ => Self::Unknown,
        }
    }
}

fn b64_key(v: &Value) -> Option<PublicKey> {
    PublicKey::from_bytes(&b64::decode(v.as_str()?)?).ok()
}

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn uint(v: &Value) -> Option<u32> {
    int(v).and_then(|n| u32::try_from(n).ok())
}

fn string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

// ---- 540 SUBMIT_BUNDLE -----------------------------------------------------------------------

/// 540 body: `{delSS, key: {deviceId, preKey: {iKey: {id, key}, signature,
/// spKey: {id, key}}, opKeys: [{id, key}]}}`. `delete_sessions` (`delSS` 1)
/// asks the server to tell peers to drop their sessions with this device.
pub fn submit_bundle_body(local: &LocalIdentity, delete_sessions: bool) -> Value {
    json!({
        "delSS": i32::from(delete_sessions),
        "key": {
            "deviceId": local.device_id,
            "preKey": {
                "iKey": {"id": local.registration_id, "key": b64::encode(local.identity_public())},
                "signature": b64::encode(&local.signed_prekey.signature),
                "spKey": {
                    "id": local.signed_prekey.id,
                    "key": b64::encode(local.signed_prekey.pair.public()),
                },
            },
            "opKeys": opkeys(&local.prekeys),
        }
    })
}

fn opkeys(keys: &[OneTimePreKey]) -> Value {
    keys.iter()
        .map(|k| json!({"id": k.id, "key": b64::encode(k.pair.public())}))
        .collect()
}

/// 542 body (refill after 549 `REQUEST_PREKEYS`): `{deviceId, id, opKeys}`;
/// `id` is the registration id.
pub fn submit_prekeys_body(local: &LocalIdentity, keys: &[OneTimePreKey]) -> Value {
    json!({"deviceId": local.device_id, "id": local.registration_id, "opKeys": opkeys(keys)})
}

/// The 540 answer `{data: {err, keyExists, iid, ts, devices}}`: `Ok(ts)` or the error code.
pub fn parse_submit_bundle(answer: &Value) -> std::result::Result<i64, i64> {
    let data = &answer["data"];
    match int(&data["err"]).unwrap_or(0) {
        0 => Ok(int(&data["ts"]).unwrap_or(0)),
        e => Err(e),
    }
}

// ---- 564 GET_KEY_ID --------------------------------------------------------------------------

/// 564 body: `{platformType}` (our device id).
pub fn get_key_id_body(device: u32) -> Value {
    json!({"platformType": device})
}

/// Whether an answer says how the request went (`data.err`).
pub fn has_result(answer: &Value) -> bool {
    int(&answer["data"]["err"]).is_some()
}

/// The 564 answer: the registration id the server has for this device and
/// when it was submitted. `Ok(None)` for `err` -1 (nothing registered).
pub fn parse_key_id(answer: &Value) -> std::result::Result<Option<(u32, i64)>, i64> {
    let data = &answer["data"];
    match int(&data["err"]).unwrap_or(0) {
        // Neither a key nor "nothing registered": not an answer to go by.
        0 => uint(&data["keyId"])
            .map(|k| Some((k, int(&data["submitTs"]).unwrap_or(0))))
            .ok_or(0),
        -1 => Ok(None),
        e => Err(e),
    }
}

// ---- 541 GET_BUNDLE --------------------------------------------------------------------------

/// 541 body: `{uids: [{uid, deviceId}], isReInit, msgInfoNoti, isAutoUpgrade}`;
/// `device` `None` asks for every device of `uid` (`deviceId` -1).
pub fn get_bundle_body(uid: &str, device: Option<u32>, reinit: bool) -> Value {
    json!({
        "uids": [{"uid": uid, "deviceId": device.map_or(-1, i64::from)}],
        "isReInit": i32::from(reinit),
        "msgInfoNoti": 0,
        "isAutoUpgrade": 0,
    })
}

/// One item of a 541 answer's `keys[].keys[]`.
pub fn parse_bundle_item(item: &Value) -> Option<PreKeyBundle> {
    let pk = &item["preKey"];
    let prekey = item["opKeys"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|k| Some((uint(&k["id"])?, b64_key(&k["key"])?)));
    Some(PreKeyBundle {
        device_id: uint(&item["deviceId"])?,
        registration_id: uint(&pk["iKey"]["id"])?,
        identity_key: b64_key(&pk["iKey"]["key"])?,
        signed_prekey_id: uint(&pk["spKey"]["id"])?,
        signed_prekey: b64_key(&pk["spKey"]["key"])?,
        signature: b64::decode(pk["signature"].as_str()?)?,
        prekey,
    })
}

/// The bundles of `uid` in a 541 answer `{data: {err, keys: [{uid, err, keys}], errData}}`.
pub fn parse_get_bundle(
    answer: &Value,
    uid: &str,
) -> std::result::Result<Vec<PreKeyBundle>, BundleError> {
    let data = &answer["data"];
    if let Some(e) = int(&data["err"]).filter(|&e| e != 0) {
        return Err(BundleError::from_code(e));
    }
    let entry = data["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|k| string(&k["uid"]).as_deref() == Some(uid))
        .ok_or(BundleError::KeyNotExist)?;
    Ok(entry["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(parse_bundle_item)
        .collect())
}

// ---- 543 INIT_SESSION / 544 ACK / 545 DONE ---------------------------------------------------

/// 543 body: `{type, uidTo, data: [{deviceId, data: <envelope>}]}`; `kind_one`
/// gives `type` 1 ([`INIT_TYPE_ENABLE`]).
pub fn init_session_body(uid_to: &str, kind_one: bool, items: &[(u32, String)]) -> Value {
    json!({
        "type": if kind_one { INIT_TYPE_ENABLE } else { 0 },
        "uidTo": uid_to,
        "data": items.iter().map(|(d, e)| json!({"deviceId": d, "data": e})).collect::<Vec<_>>(),
    })
}

/// 561 `type` (`GROUP_INIT_TYPE`).
pub mod group_init {
    /// The group was just made E2EE: receivers answer with their key to everyone.
    pub const CREATE: i64 = 0;
    /// We (re)joined or lost keys: the receiver sends its key back to us.
    pub const REINIT: i64 = 1;
    /// A key sent in answer, or to a new member: nothing more to do.
    pub const RESPONSE: i64 = 2;
}

/// 561 `INIT_SESSION_GROUP` body for one member device: `{type, uidTo, data: [{deviceId,
/// data, ts}], tId}`; `data` is the pairwise envelope of our `SenderKeyDistributionMessage`,
/// `tId` the raw group id.
pub fn init_group_body(
    kind: i64,
    uid_to: &str,
    device: u32,
    envelope: &str,
    ts: i64,
    group: &str,
) -> Value {
    json!({
        "type": kind,
        "uidTo": uid_to,
        "data": [{"deviceId": device, "data": envelope, "ts": ts}],
        "tId": group,
    })
}

/// The plaintext of an init or ack message: `{"subDevice":[...]}`, the
/// sender's other devices (Zalo PC `build_init_msg_v2`).
pub fn init_plaintext(sub_devices: &[u32]) -> String {
    json!({"subDevice": sub_devices}).to_string()
}

/// The `subDevice` list of a decrypted init or ack message.
pub fn parse_init_plaintext(plain: &[u8]) -> Vec<u32> {
    serde_json::from_slice::<Value>(plain)
        .ok()
        .and_then(|v| {
            v["subDevice"]
                .as_array()
                .map(|a| a.iter().filter_map(uint).collect())
        })
        .unwrap_or_default()
}

/// 544 body for a processed init: `{type: 1, uidTo, data: [{deviceId, ts, data}]}`;
/// a failed one carries `{iid}` (our registration id) instead of `data`.
pub fn ack_session_body(
    uid_to: &str,
    device: u32,
    ts: i64,
    result: std::result::Result<&str, u32>,
) -> Value {
    let mut item = json!({"deviceId": device, "ts": ts});
    let kind = match result {
        Ok(envelope) => {
            item["data"] = json!(envelope);
            ACK_SUCCESS
        }
        Err(iid) => {
            item["iid"] = json!(iid);
            ACK_FAILED
        }
    };
    json!({"type": kind, "uidTo": uid_to, "data": [item]})
}

/// 580 body (`sendDisableE2ee`): turn end-to-end encryption off with `peer`. `reason` 2 is
/// "I did it"; `forward` asks the server to fan it out when we know none of the peer's devices.
pub fn disable_e2ee_body(
    peer: &str,
    my_devices: &[u32],
    registration_id: u32,
    peer_devices: &[u32],
) -> Value {
    json!({
        "destId": peer,
        "subDevices": my_devices,
        "id": registration_id,
        "reason": 2,
        "deviceUids": peer_devices
            .iter()
            .map(|d| json!({"uid": peer, "deviceId": d}))
            .collect::<Vec<_>>(),
        "forward": i32::from(peer_devices.is_empty()),
    })
}

/// 545 body: `{queueName: "", info: [{gid, cmd, subCmd: 0, sid, deviceId}]}`
/// for processed `eesession` items ([`SessionItem::done_cmd`]).
pub fn done_process_body(items: &[SessionItem]) -> Value {
    json!({
        "queueName": "",
        "info": items.iter().map(|s| json!({
            "gid": s.msg_id, "cmd": s.done_cmd(), "subCmd": 0, "sid": s.uid_from, "deviceId": s.device,
        })).collect::<Vec<_>>(),
    })
}

/// One `eesession[]` item (517/516 pulls; 543/544/548/549/580/581 pushes):
/// `{cmd, subCmd, msgId, sessionData: {uidFrom, uidTo, reqServerTs, forwardTs,
/// data, deviceId, msgId, type, deleteType?, threadId?, ignore?}}`.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionItem {
    /// The item's `cmd` (offline pulls carry it), else the cmd of the frame.
    pub cmd: i64,
    pub msg_id: String,
    pub uid_from: String,
    pub uid_to: String,
    pub device: u32,
    /// The envelope of an init or ack (543/544); the peer's uid for 581
    /// `ENABLE_E2EE`; empty when absent.
    pub data: String,
    pub ts: i64,
    /// `type`: the init type (543), the ack type (544), the request (549).
    pub kind: i64,
    /// 548 `deleteType`: 0 stale device, 1 downgrade, 3 force re-init.
    pub delete_type: Option<i64>,
    /// 580 `threadId`: the peer E2EE was turned off with.
    pub thread_id: Option<String>,
    /// `ignore`: acknowledge without processing (580/581).
    pub ignore: bool,
    /// 561 `tId`: the group of a sender key (raw id, no `g`).
    pub group_id: Option<String>,
}

zalo_redact::redacted_debug!(struct SessionItem { cmd, device, ts, kind, delete_type, ignore });

impl SessionItem {
    pub fn parse(item: &Value) -> Option<Self> {
        let s = &item["sessionData"];
        Some(Self {
            cmd: int(&item["cmd"]).unwrap_or(0),
            msg_id: string(&item["msgId"]).or_else(|| string(&s["msgId"]))?,
            uid_from: string(&s["uidFrom"])?,
            uid_to: string(&s["uidTo"]).unwrap_or_default(),
            device: uint(&s["deviceId"])?,
            data: string(&s["data"]).unwrap_or_default(),
            ts: int(&s["reqServerTs"])
                .or_else(|| int(&s["ts"]))
                .unwrap_or(0),
            kind: int(&s["type"]).unwrap_or(0),
            delete_type: int(&s["deleteType"]),
            thread_id: string(&s["threadId"]).filter(|t| !t.is_empty()),
            ignore: s["ignore"].as_bool().unwrap_or(false)
                || int(&s["ignore"]).is_some_and(|i| i != 0),
            group_id: string(&s["tId"]).filter(|t| !t.is_empty()),
        })
    }

    /// What the item asks for (`handleOfflineSession` / the push subscriptions).
    pub fn control(&self) -> SessionControl {
        let cmd = u16::try_from(self.cmd).unwrap_or(0);
        match cmd {
            cmd::INIT_SESSION | cmd::DONE_PROCESS_SESSION => SessionControl::Init,
            cmd::ACK_INIT_SESSION => SessionControl::Ack,
            cmd::REQUEST_PREKEYS => SessionControl::RequestPrekeys(self.kind),
            cmd::NOTIFY_DELETE_KEY | cmd::DELETE_KEY => {
                SessionControl::DeleteKey(DeleteKind::from_type(self.delete_type))
            }
            cmd::DISABLE_E2EE => SessionControl::Disable,
            cmd::ENABLE_E2EE => SessionControl::Enable,
            cmd::INIT_SESSION_GROUP => SessionControl::GroupInit,
            _ => SessionControl::Other,
        }
    }

    /// The 545 `cmd` PC acknowledges this item with: 547 `DELETE_KEY` for a
    /// 548 (`handleDeleteKey`), else the item's own cmd.
    pub fn done_cmd(&self) -> i64 {
        if self.cmd == i64::from(cmd::NOTIFY_DELETE_KEY) {
            i64::from(cmd::DELETE_KEY)
        } else {
            self.cmd
        }
    }
}

/// What an `eesession` item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionControl {
    /// 543 (or 545 `INIT_SESSION_MOBILE`): a session init to decrypt and ack.
    Init,
    /// 544: an ack of our init.
    Ack,
    /// 549 with its `type` (1 one-time prekeys, 2 a new bundle).
    RequestPrekeys(i64),
    /// 548.
    DeleteKey(DeleteKind),
    /// 580: E2EE turned off with `threadId`.
    Disable,
    /// 581: E2EE turned on with the uid in `data`.
    Enable,
    /// 561: a group sender key.
    GroupInit,
    Other,
}

/// 548 `NOTIFY_DELETE_KEY` `deleteType` (`handleDeleteKey`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteKind {
    /// 0: the device's keys changed; mark its session stale (re-init before the next send).
    Stale,
    /// 1: the device downgraded (no E2EE any more); PC marks it stale unless the server
    /// config says to turn E2EE off with the peer.
    Downgrade,
    /// 3: re-init the session with the device now.
    ForceReinit,
    Unknown,
}

impl DeleteKind {
    pub fn from_type(t: Option<i64>) -> Self {
        match t {
            Some(0) => Self::Stale,
            Some(1) => Self::Downgrade,
            Some(3) => Self::ForceReinit,
            _ => Self::Unknown,
        }
    }
}

/// A 550 `SUBDEVICE_UNSUPPORT` ack `{uid, err: -1, ts, unsupports: [{uid, deviceId}]}`
/// (`handleAckMessage`): devices that could not take the message we sent `uid`.
/// Returns the devices of the first owner other than `me` (PC warns about that one).
pub fn parse_unsupported(answer: &Value, me: &str) -> Option<(String, Vec<u32>, i64)> {
    let data = if answer.get("unsupports").is_some() {
        answer
    } else {
        &answer["data"]
    };
    if int(&data["err"]) != Some(-1) {
        return None;
    }
    string(&data["uid"])?;
    let items: Vec<(String, u32)> = data["unsupports"]
        .as_array()?
        .iter()
        .filter_map(|u| Some((string(&u["uid"])?, uint(&u["deviceId"])?)))
        .collect();
    let owner = items.iter().map(|(u, _)| u).find(|u| *u != me)?.clone();
    let devices = items
        .iter()
        .filter(|(u, _)| *u == owner)
        .map(|(_, d)| *d)
        .collect();
    Some((owner, devices, int(&data["ts"]).unwrap_or(0)))
}

// ---- 563 GET_LIST_USER_E2EE ------------------------------------------------------------------

/// 563 body: `{reqIid: 1, first: true}` (first page; Zalo sends `reqIid` 1).
pub fn list_user_e2ee_body(last_id: Option<&str>) -> Value {
    match last_id {
        None => json!({"reqIid": 1, "first": true}),
        Some(id) => json!({"reqIid": 1, "lastId": id, "first": false}),
    }
}

/// A 563 answer `{data: {ts, threads: [{uid, devices: [{di, iid}]}], uids,
/// waitUids, pendingUids, hasMore, lastId}}`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct E2eeList {
    /// Peers with their devices and registration ids.
    pub threads: Vec<(String, Vec<(u32, u32)>)>,
    /// Other peers on E2EE (no device list).
    pub uids: Vec<String>,
    /// Peers waiting for us to re-init.
    pub wait_uids: Vec<String>,
    pub has_more: bool,
    pub last_id: Option<String>,
}

zalo_redact::redacted_debug!(struct E2eeList { has_more });

pub fn parse_list_user_e2ee(answer: &Value) -> std::result::Result<E2eeList, i64> {
    let data = &answer["data"];
    if let Some(e) = int(&data["err"]).filter(|&e| e != 0) {
        return Err(e);
    }
    let strings = |k: &str| -> Vec<String> {
        data[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(string)
            .collect()
    };
    Ok(E2eeList {
        threads: data["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let devices = t["devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| Some((uint(&d["di"])?, uint(&d["iid"]).unwrap_or(0))))
                    .collect();
                Some((string(&t["uid"])?, devices))
            })
            .collect(),
        uids: strings("uids"),
        wait_uids: strings("waitUids"),
        has_more: int(&data["hasMore"]).unwrap_or(0) != 0,
        last_id: string(&data["lastId"]).filter(|s| !s.is_empty()),
    })
}

// ---- messages ----------------------------------------------------------------------------------

/// The `e2ee` JSON string of an incoming message / the `e2eeExt` of a send:
/// `{version, compat_version, sender_iid?, iid?, retry?}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeExt {
    pub version: u32,
    pub compat_version: u32,
    /// Our registration id (1-1 sends, when the server config asks for it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_iid: Option<u32>,
    /// The recipient device's registration id the message is encrypted for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<u32>,
}

/// The `e2ee` ext of a message item, when it has one.
pub fn message_ext(raw: &Value) -> Option<E2eeExt> {
    serde_json::from_str(raw.get("e2ee")?.as_str()?).ok()
}

/// Whether a realtime/history message item is end-to-end encrypted
/// (`getMsgE2eeStatus`): it came on an E2EE cmd or queue, or carries an `e2ee` ext.
pub fn is_e2ee_message(raw: &Value) -> bool {
    let cmd = raw.get("cmd").and_then(int);
    cmd.is_some_and(|c| {
        [cmd::RECEIVE_ONEONE, cmd::RECEIVE_GROUP, cmd::PUSH_MISS]
            .iter()
            .chain(cmd::E2EE_QUEUES.iter())
            .any(|&e| i64::from(e) == c)
    }) || raw.get("e2ee").is_some_and(Value::is_string)
}

/// The sender's device of a message (`paramsExt.platformType`).
pub fn sender_device(raw: &Value) -> Option<u32> {
    uint(&raw["paramsExt"]["platformType"])
}

/// One device's entry of a 1-1 send's `listParams`, keys in the order Zalo
/// PC writes them (`buildMsgParams` → `buildParams`): `message`,
/// `textProperties`, `e2eeExt`, `ttl`, `toId`, `platform`.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct DeviceParams {
    pub message: String,
    #[serde(rename = "textProperties", skip_serializing_if = "Option::is_none")]
    pub text_properties: Option<String>,
    #[serde(rename = "e2eeExt")]
    pub e2ee_ext: String,
    pub ttl: i64,
    #[serde(rename = "toId")]
    pub to_id: String,
    pub platform: u32,
}

zalo_redact::redacted_debug!(struct DeviceParams { ttl, platform });

impl DeviceParams {
    /// The entry for one encrypted text.
    pub fn text(
        to_uid: &str,
        device: u32,
        envelope: String,
        remote_iid: u32,
        sender_iid: Option<u32>,
    ) -> Self {
        let ext = E2eeExt {
            sender_iid,
            iid: Some(remote_iid),
            ..E2eeExt::default()
        };
        Self {
            message: envelope,
            text_properties: None,
            e2ee_ext: serde_json::to_string(&ext).expect("plain struct"),
            ttl: 0,
            to_id: to_uid.to_owned(),
            platform: device,
        }
    }
}

/// `listParams` = `JSON.stringify(entries)`.
pub fn list_params(entries: &[DeviceParams]) -> String {
    serde_json::to_string(entries).expect("plain structs")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn bundle_body_round_trips_through_the_541_parser() {
        let me = LocalIdentity::generate(&mut OsRng, 2, 0);
        let body = submit_bundle_body(&me, true);
        assert_eq!(body["delSS"], 1);
        assert_eq!(body["key"]["opKeys"].as_array().unwrap().len(), 20);
        // A 541 answer carries the same key object.
        let answer =
            json!({"data": {"err": 0, "keys": [{"uid": "5", "err": 0, "keys": [body["key"]]}]}});
        let got = parse_get_bundle(&answer, "5").unwrap();
        assert_eq!(got, vec![me.bundle().unwrap()]);
        assert!(got[0].verify());
        assert_eq!(
            parse_get_bundle(&answer, "6"),
            Err(BundleError::KeyNotExist)
        );
        let err = json!({"data": {"err": -9, "errData": []}});
        assert_eq!(
            parse_get_bundle(&err, "5"),
            Err(BundleError::MySubdevicesKeyNotExist)
        );
    }

    #[test]
    fn control_items() {
        let item = |cmd: i64, sd: Value| {
            let mut sd = sd;
            sd["uidFrom"] = json!("7");
            sd["deviceId"] = json!(0);
            SessionItem::parse(&json!({"cmd": cmd, "msgId": "9", "sessionData": sd})).unwrap()
        };
        let req = item(549, json!({"type": 1}));
        assert_eq!(req.control(), SessionControl::RequestPrekeys(1));
        assert_eq!(req.data, "");
        let del = item(548, json!({"deleteType": 0, "ts": 5}));
        assert_eq!(del.control(), SessionControl::DeleteKey(DeleteKind::Stale));
        // PC acknowledges a 548 as 547.
        assert_eq!(done_process_body(&[del])["info"][0]["cmd"], 547);
        assert_eq!(
            item(548, json!({"deleteType": 3})).control(),
            SessionControl::DeleteKey(DeleteKind::ForceReinit)
        );
        let off = item(580, json!({"threadId": "42", "ignore": false}));
        assert_eq!(off.control(), SessionControl::Disable);
        assert_eq!(off.thread_id.as_deref(), Some("42"));
        assert!(item(580, json!({"ignore": true})).ignore);
        let on = item(581, json!({"data": "42"}));
        assert_eq!(
            (on.control(), on.data.as_str()),
            (SessionControl::Enable, "42")
        );
        assert_eq!(done_process_body(&[on])["info"][0]["cmd"], 581);

        let un = json!({"data": {"uid": "42", "err": -1, "ts": 3,
            "unsupports": [{"uid": "1", "deviceId": 1}, {"uid": "42", "deviceId": 0}, {"uid": "42", "deviceId": 1}]}});
        assert_eq!(
            parse_unsupported(&un, "1"),
            Some(("42".to_owned(), vec![0, 1], 3))
        );
        assert_eq!(parse_unsupported(&json!({"data": {"err": 0}}), "1"), None);
    }

    #[test]
    fn list_params_key_order() {
        let p = DeviceParams::text("42", 0, "AzM=".into(), 77, Some(9));
        assert_eq!(
            list_params(&[p]),
            r#"[{"message":"AzM=","e2eeExt":"{\"version\":0,\"compat_version\":0,\"sender_iid\":9,\"iid\":77}","ttl":0,"toId":"42","platform":0}]"#
        );
    }

    #[test]
    fn e2ee_detection() {
        assert!(is_e2ee_message(&json!({"cmd": 551})));
        assert!(is_e2ee_message(&json!({"cmd": "513"})));
        assert!(is_e2ee_message(
            &json!({"cmd": 501, "e2ee": "{\"version\":0}"})
        ));
        assert!(!is_e2ee_message(&json!({"cmd": 501})));
        assert!(!is_e2ee_message(&json!({"cmd": 521, "content": "hi"})));
        let ext = message_ext(
            &json!({"e2ee": "{\"version\":0,\"compat_version\":0,\"iid\":5,\"sender_iid\":7}"}),
        );
        assert_eq!(ext.unwrap().iid, Some(5));
    }

    #[test]
    fn list_and_session_items() {
        let a = json!({"reqId": "x", "data": {"ts": 1, "threads": [{"uid": "7", "devices": [{"di": 0, "iid": 99}, {"di": 2, "iid": 5}]}],
            "uids": ["8"], "waitUids": [], "pendingUids": [], "hasMore": 0, "lastId": ""}});
        let l = parse_list_user_e2ee(&a).unwrap();
        assert_eq!(l.threads, vec![("7".to_owned(), vec![(0, 99), (2, 5)])]);
        assert_eq!(l.uids, vec!["8".to_owned()]);
        assert!(!l.has_more && l.last_id.is_none());

        let item = json!({"cmd": 544, "subCmd": 1, "msgId": "123", "sessionData": {"uidFrom": "7", "uidTo": "1",
            "reqServerTs": "1700", "forwardTs": "1", "data": "AzM=", "deviceId": 0, "msgId": "123", "type": 1}});
        let s = SessionItem::parse(&item).unwrap();
        assert_eq!(
            (s.uid_from.as_str(), s.device, s.ts, s.kind),
            ("7", 0, 1700, 1)
        );
        let done = done_process_body(&[s]);
        assert_eq!(done["info"][0]["gid"], "123");
        assert_eq!(done["info"][0]["sid"], "7");
        assert_eq!(parse_init_plaintext(br#"{"subDevice":[0,1]}"#), vec![0, 1]);
        assert_eq!(
            SessionItem::parse(&item).unwrap().control(),
            SessionControl::Ack
        );
        assert_eq!(init_plaintext(&[0]), r#"{"subDevice":[0]}"#);
    }
}
