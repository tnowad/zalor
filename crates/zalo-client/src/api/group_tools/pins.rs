//! The pinned board (shared with the pinned-messages feature).

use super::ApiCall;
use super::lenient_i64;
use super::types::NumStr;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

// ---- the pinned board (shared with the pinned-messages feature) --------------------------------

/// `GET {group_board}/api/board/pin/list` (12001): `{groupId, boardVersion,
/// imei}` (**verified** request, capture `web-1`). Data:
/// `{pinLimit, groupId, boardVersion, items:[]}`.
#[derive(Clone, PartialEq, Eq)]
pub struct ListPinTopics {
    pub group_id: String,
    pub board_version: i64,
}

zalo_redact::redacted_debug!(struct ListPinTopics { board_version });

impl ApiCall for ListPinTopics {
    const COMMAND_ID: u32 = 12001;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/pin/list";
    const METHOD: Method = Method::Get;
    type Response = PinTopics;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("groupId", self.group_id.as_str())
                .with("boardVersion", self.board_version)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `board/pin/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PinTopics {
    #[serde(deserialize_with = "lenient_i64")]
    pub pin_limit: i64,
    pub group_id: NumStr,
    #[serde(deserialize_with = "lenient_i64")]
    pub board_version: i64,
    /// Pinned topics: bare [`Topic`](super::Topic)s (verified live). A pinned poll's `id` is the
    /// topic id; the poll id is `params.pollId`.
    pub items: Vec<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct PinTopics { pin_limit, board_version });

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_board}/api/board/pinv2` (12004): `{grid, topicId, type}` (no
/// `imei`). Pins a topic ([`TOPIC_TEXT`](super::TOPIC_TEXT) note, [`TOPIC_POLL`](super::TOPIC_POLL) poll, ...) to
/// the top of the group.
#[derive(Clone, PartialEq, Eq)]
pub struct PinTopic {
    pub group_id: String,
    pub topic_id: String,
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct PinTopic { kind });

impl ApiCall for PinTopic {
    const COMMAND_ID: u32 = 12004;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/pinv2";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.group_id.as_str())
                .with("topicId", self.topic_id.as_str())
                .with("type", self.kind),
        )
    }
}

/// The `topic` of [`UnpinTopic`].
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicRef {
    pub topic_id: String,
    pub topic_type: i64,
}

zalo_redact::redacted_debug!(struct TopicRef { topic_type });

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_board}/api/board/unpinv2` (12005): `{grid, imei, topic,
/// boardVersion}`. `topic` is sent as `{topicId, topicType}` (inferred).
#[derive(Clone, PartialEq, Eq)]
pub struct UnpinTopic {
    pub group_id: String,
    pub topic: TopicRef,
    pub board_version: i64,
}

zalo_redact::redacted_debug!(struct UnpinTopic { board_version });

impl ApiCall for UnpinTopic {
    const COMMAND_ID: u32 = 12005;
    const DOMAIN: DomainType = DomainType::GroupBoard;
    const PATH: &'static str = "/api/board/unpinv2";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.group_id.as_str())
                .with("imei", info.imei.as_str())
                .with_ordered("topic", &self.topic)
                .with("boardVersion", self.board_version),
        )
    }
}
