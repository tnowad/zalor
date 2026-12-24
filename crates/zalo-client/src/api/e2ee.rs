//! End-to-end encrypted sends and the HTTP calls around them (`docs/re/e2ee.md` §6).
//!
//! PC `sendMsgE2ee(kind, …)` (`PC@15532430`): `POST {chat_e2e}/api/e2ee/pc/message/<kind>`,
//! query `nretry`, params `{listParams, destType, threadId, clientId}`. `listParams` is
//! `JSON.stringify` of one entry per recipient device (the peer's devices and the sender's
//! own other devices), each with that device's ciphertexts; the crate `zalo-e2ee` builds it
//! (`protocol::list_params`, `outgoing`). Groups post one entry (the sender-key ciphertexts)
//! to `{group_e2e}/api/e2ee/pc/group/<kind>`. The answer's message id is `msgId`, or
//! `minGlobalMsgId` (`parseE2eeResp`). Not seen on the wire yet.

use serde_json::Value;

use super::chat_actions::{DeleteGroupConversation, DeleteUserConversation};
use super::message_actions::{
    DeleteGroupMessage, DeleteUserMessage, MultiUndoGroup, MultiUndoUser,
};
use super::unverified::{DEST_TYPE_USER, GroupUndo, Undo};
use super::{ApiCall, NRETRY, SendResult};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ApiRequest, ClientInfo, Method};

/// `POST {chat_e2e}/api/e2ee/pc/message/sms` (16000): an encrypted 1-1 text.
#[derive(Clone, PartialEq, Eq)]
pub struct SendE2eeText {
    /// `JSON.stringify([{message, textProperties?, e2eeExt, ttl, toId, platform}, …])`.
    pub list_params: String,
    /// The peer's uid.
    pub thread_id: String,
    pub client_id: i64,
}

zalo_redact::redacted_debug!(struct SendE2eeText { client_id });

impl ApiCall for SendE2eeText {
    const COMMAND_ID: u32 = 16000;
    const DOMAIN: DomainType = DomainType::ChatE2ee;
    const PATH: &'static str = "/api/e2ee/pc/message/sms";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("listParams", self.list_params.as_str())
                .with("destType", DEST_TYPE_USER)
                .with("threadId", self.thread_id.as_str())
                .with("clientId", self.client_id),
        )
    }
}

/// The kinds of encrypted send zalor makes (endpoint table, `PC@3045379`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E2eeKind {
    /// 16000 / 16100.
    Sms,
    /// 16001.
    Sticker,
    /// 16003.
    Quote,
    /// 16004.
    Photo,
    /// 16005.
    File,
    /// 16111, groups only.
    Mention,
    /// 16002 / 16102.
    Link,
    /// 16011 / 16113.
    Gif,
    /// 16012 / 16112: contact cards, videos and voice messages, with their `msgType`.
    Forward(i64),
}

impl E2eeKind {
    fn name(self) -> &'static str {
        match self {
            Self::Sms => "sms",
            Self::Sticker => "sticker",
            Self::Quote => "quote",
            Self::Photo => "photo",
            Self::File => "file",
            Self::Mention => "mention",
            Self::Link => "link",
            Self::Gif => "gif",
            Self::Forward(_) => "forward",
        }
    }
}

/// `POST {chat_e2e}/api/e2ee/pc/message/<kind>`: an encrypted 1-1 message of any kind.
#[derive(Clone, PartialEq, Eq)]
pub struct SendE2ee {
    pub kind: E2eeKind,
    pub list_params: String,
    pub thread_id: String,
    pub client_id: i64,
}

zalo_redact::redacted_debug!(struct SendE2ee { client_id });

impl SendE2ee {
    pub fn request(&self) -> ApiRequest {
        let mut params = Params::new()
            .with("listParams", self.list_params.as_str())
            .with("destType", DEST_TYPE_USER)
            .with("threadId", self.thread_id.as_str())
            .with("clientId", self.client_id);
        if let E2eeKind::Forward(msg_type) = self.kind {
            params = params.with("msgType", msg_type);
        }
        ApiRequest::post(
            DomainType::ChatE2ee,
            format!("/api/e2ee/pc/message/{}", self.kind.name()),
        )
        .params(params)
        .query(NRETRY.0, NRETRY.1)
    }
}

/// `POST {group_e2e}/api/e2ee/pc/group/<kind>` (16100 for `sms`): the params are the one
/// group entry, `clientId` included (`{...entry, clientId}`).
#[derive(Clone, PartialEq, Eq)]
pub struct SendE2eeGroup {
    pub kind: E2eeKind,
    /// The entry as ordered JSON (`zalo_e2ee::outgoing::Entry::to_json`).
    pub entry_json: String,
}

zalo_redact::redacted_debug!(
    struct SendE2eeGroup {}
);

impl SendE2eeGroup {
    pub fn request(&self) -> crate::Result<ApiRequest> {
        let mut params = Params::from_json(&self.entry_json)
            .map_err(|e| crate::Error::Storage(format!("group entry: {e}")))?;
        if let E2eeKind::Forward(msg_type) = self.kind {
            params = params.with("msgType", msg_type);
        }
        Ok(ApiRequest::post(
            DomainType::ChatE2eeGroup,
            format!("/api/e2ee/pc/group/{}", self.kind.name()),
        )
        .params(params)
        .query(NRETRY.0, NRETRY.1))
    }
}

/// A recall or delete that also has a form for encrypted chats (PC `undoE2eeMessage`,
/// `undoMultiE2eeMessage`, `deleteOneOneE2eeMessageV2`, `deleteGroupMessageE2eeV2` and the two
/// conversation deletes): the plain call's params, posted to the E2EE host. The 1-1 forms add
/// `destType` as the last param. Nothing is encrypted, only the ids are sent.
pub trait E2eeAction: ApiCall {
    const E2EE_PATH: &'static str;
}

/// The E2EE form of `call`.
pub fn e2ee_action<C: E2eeAction>(call: &C, info: &ClientInfo) -> ApiRequest {
    let group = C::DOMAIN == DomainType::Group;
    let domain = if group {
        DomainType::ChatE2eeGroup
    } else {
        DomainType::ChatE2ee
    };
    let mut params = call.params(info).unwrap_or_default();
    if !group {
        params = params.with("destType", DEST_TYPE_USER);
    }
    ApiRequest::post(domain, C::E2EE_PATH.to_owned()).params(params)
}

macro_rules! e2ee_actions {
    ($($call:ty => $path:literal),* $(,)?) => {
        $(impl E2eeAction for $call {
            const E2EE_PATH: &'static str = $path;
        })*
    };
}

e2ee_actions!(
    Undo => "/api/e2ee/pc/message/undo",
    GroupUndo => "/api/e2ee/pc/group/undoMsg",
    MultiUndoUser => "/api/e2ee/pc/message/multi_undo",
    MultiUndoGroup => "/api/e2ee/pc/group/multiUndoMsg",
    DeleteUserMessage => "/api/e2ee/pc/message/delete",
    DeleteGroupMessage => "/api/e2ee/pc/group/deleteMsg",
    DeleteUserConversation => "/api/e2ee/pc/message/deleteconver",
    DeleteGroupConversation => "/api/e2ee/pc/group/deleteConv",
);

/// The message id of an E2EE send answer: `msgId`, else `minGlobalMsgId` (`parseE2eeResp`).
pub fn sent_msg_id(data: &Value) -> Option<String> {
    ["msgId", "minGlobalMsgId"]
        .iter()
        .find_map(|k| match &data[*k] {
            Value::String(s) if !s.is_empty() && s != "0" => Some(s.clone()),
            Value::Number(n) if n.as_i64() != Some(0) => Some(n.to_string()),
            _ => None,
        })
}

/// `POST {chat_e2e}/api/e2ee/pc/t/message/delivered` (16200): delivery receipts for E2EE
/// 1-1 messages. `msgInfos` = `JSON.stringify({seen: 0, data: [{cmi, gmi, si, di, mt, st, at,
/// cmd, ts, fDI, rGmi}]})` (`_doSendDelivered`: the plain item plus the sender's device and
/// the real message id). Read receipts of E2EE messages go to the plain `seenv2`.
#[derive(Clone, PartialEq, Eq)]
pub struct E2eeDelivered {
    pub msg_infos: String,
}

zalo_redact::redacted_debug!(
    struct E2eeDelivered {}
);

impl ApiCall for E2eeDelivered {
    const COMMAND_ID: u32 = 16200;
    const DOMAIN: DomainType = DomainType::ChatE2ee;
    const PATH: &'static str = "/api/e2ee/pc/t/message/delivered";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("msgInfos", self.msg_infos.as_str()))
    }
}

/// `GET {group}/api/group/getlg/e2ee` (12146): the account's E2EE groups (common params
/// only). The answer's shape is not known; [`e2ee_group_ids`] reads it leniently.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetE2eeGroups;

impl ApiCall for GetE2eeGroups {
    const COMMAND_ID: u32 = 12146;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/getlg/e2ee";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        None
    }
}

/// Group ids in a [`GetE2eeGroups`] answer: an array of ids, or an object with an array
/// (`groups`, `gridVerMap` keys, `data`).
pub fn e2ee_group_ids(data: &Value) -> Vec<String> {
    let id = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Object(o) => o
            .get("groupId")
            .or_else(|| o.get("grid"))
            .or_else(|| o.get("id"))
            .and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            }),
        _ => None,
    };
    match data {
        Value::Array(a) => a.iter().filter_map(id).collect(),
        Value::Object(o) => {
            for k in ["groups", "grids", "data", "list"] {
                if let Some(Value::Array(a)) = o.get(k) {
                    return a.iter().filter_map(id).collect();
                }
            }
            o.get("gridVerMap")
                .and_then(Value::as_object)
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// `GET {profile}/api/gid/encrypt` (12053): user ids to global ids (a quoted message's owner
/// for `qmsgOwner`). Params `{noiseUids: [...]}`; answer `{<userId>: <globalId>}`. The method
/// is inferred (the decrypt call is a GET).
#[derive(Clone, PartialEq, Eq)]
pub struct EncryptUserIds {
    pub user_ids: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct EncryptUserIds {}
);

impl ApiCall for EncryptUserIds {
    const COMMAND_ID: u32 = 12053;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/gid/encrypt";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("noiseUids", Value::from(self.user_ids.clone())))
    }
}

/// The `{key: value}` map of an [`EncryptUserIds`] answer (also under `data`, the shape of
/// `gid/decrypt`).
pub fn id_map(data: &Value) -> std::collections::HashMap<String, String> {
    let data = data.get("data").filter(|d| d.is_object()).unwrap_or(data);
    data.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| match v {
            Value::String(s) => Some((k.clone(), s.clone())),
            Value::Number(n) => Some((k.clone(), n.to_string())),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn params_follow_pc_order() {
        let call = SendE2eeText {
            list_params: "[]".into(),
            thread_id: "42".into(),
            client_id: 7,
        };
        let info = ClientInfo::new("imei", "ua");
        assert_eq!(
            call.params(&info).unwrap().to_json(),
            r#"{"listParams":"[]","destType":3,"threadId":"42","clientId":7}"#
        );
        let photo = SendE2ee {
            kind: E2eeKind::Photo,
            list_params: "[]".into(),
            thread_id: "42".into(),
            client_id: 7,
        }
        .request();
        assert!(format!("{:?}", photo.target).contains("/api/e2ee/pc/message/photo"));
        let group = SendE2eeGroup {
            kind: E2eeKind::Sms,
            entry_json: r#"{"message":"x","visibility":0,"grid":"5","clientId":1}"#.into(),
        }
        .request()
        .unwrap();
        assert!(format!("{:?}", group.target).contains("/api/e2ee/pc/group/sms"));
    }

    #[test]
    fn answers() {
        assert_eq!(sent_msg_id(&json!({"msgId": "12"})).as_deref(), Some("12"));
        assert_eq!(
            sent_msg_id(&json!({"msgId": 0, "minGlobalMsgId": 99})).as_deref(),
            Some("99")
        );
        assert_eq!(sent_msg_id(&json!({})), None);
        assert_eq!(e2ee_group_ids(&json!(["1", 2])), vec!["1", "2"]);
        assert_eq!(
            e2ee_group_ids(&json!({"groups": [{"groupId": "7"}]})),
            vec!["7"]
        );
        assert_eq!(id_map(&json!({"g": 5}))["g"], "5");
    }
}
