//! Managing quick messages: create, update and delete (the PC client's quick-message manager).
//!
//! **Unverified**: none of these calls was captured on the wire. The shapes are those of the PC
//! bundle's request layer (`createQuickReplyItem`, `updateQuickReplyItem` and
//! `deleteQuickReplyItem` beside `fetchQuickReplyList`; all of them are
//! `GET {quick_message}/api/quickmessage/*` with the encrypted `params`); the list call is in
//! [`super::composer`]. A change answers `{item, version}` (delete: the ids and the version), and
//! callers refresh the list instead of patching it.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::composer::QuickMessageItem;
use super::{ApiCall, NumStr};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// The wire `message` of a quick message: the trimmed text as `title`, empty `params`.
fn message(content: &str) -> Value {
    json!({"title": content.trim(), "params": ""})
}

/// An id as the bundle sends it: a number when it is one.
fn id_value(id: &str) -> Value {
    NumStr::new(id)
        .as_u64()
        .map_or_else(|| json!(id), |n| json!(n))
}

/// A change's answer.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct QuickMessageChange {
    pub item: Option<QuickMessageItem>,
    pub version: Value,
    /// Everything else (a delete answers with the ids).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct QuickMessageChange {}
);

/// `GET {quick_message}/api/quickmessage/create` (12029). Params
/// `{keyword, message:{title, params:""}, type, imei}`; `type` is 0 for text (1 with media,
/// which this client does not create).
#[derive(Clone, PartialEq, Eq)]
pub struct CreateQuickMessage {
    pub keyword: String,
    pub content: String,
}

zalo_redact::redacted_debug!(
    struct CreateQuickMessage {}
);

impl ApiCall for CreateQuickMessage {
    const COMMAND_ID: u32 = 12029;
    const DOMAIN: DomainType = DomainType::QuickMessage;
    const PATH: &'static str = "/api/quickmessage/create";
    const METHOD: Method = Method::Get;
    type Response = QuickMessageChange;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("keyword", self.keyword.as_str())
                .with("message", message(&self.content))
                .with("type", 0)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET .../api/quickmessage/update` (12026). Params
/// `{itemId, keyword, message, media, type}` (no `imei`). `media` is the item's own media sent
/// back as it came (`null` without), so editing the text of a message with a picture keeps it.
#[derive(Clone, PartialEq)]
pub struct UpdateQuickMessage {
    pub id: String,
    pub keyword: String,
    pub content: String,
    pub media: Option<Value>,
}

zalo_redact::redacted_debug!(
    struct UpdateQuickMessage {}
);

impl ApiCall for UpdateQuickMessage {
    const COMMAND_ID: u32 = 12026;
    const DOMAIN: DomainType = DomainType::QuickMessage;
    const PATH: &'static str = "/api/quickmessage/update";
    const METHOD: Method = Method::Get;
    type Response = QuickMessageChange;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("itemId", id_value(&self.id))
                .with("keyword", self.keyword.as_str())
                .with("message", message(&self.content))
                .with("media", self.media.clone().unwrap_or(Value::Null))
                .with("type", i64::from(self.media.is_some())),
        )
    }
}

/// `GET .../api/quickmessage/delete` (12032). Params `{itemIds:[id, ...]}` (no `imei`).
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteQuickMessages {
    pub ids: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct DeleteQuickMessages {}
);

impl ApiCall for DeleteQuickMessages {
    const COMMAND_ID: u32 = 12032;
    const DOMAIN: DomainType = DomainType::QuickMessage;
    const PATH: &'static str = "/api/quickmessage/delete";
    const METHOD: Method = Method::Get;
    type Response = QuickMessageChange;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        let ids: Vec<Value> = self.ids.iter().map(|id| id_value(id)).collect();
        Some(Params::new().with("itemIds", Value::Array(ids)))
    }
}
