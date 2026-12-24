//! Block sharing (Zalo PC "Chan chia se", `STR_BLOCK_SHARING_*`): which conversations have it on.
//!
//! **Unverified**: the path and shapes come from the PC 26.12.10 bundle
//! (`fetchBlockSharingConvers`), not from a live capture, and its command id is not known.
//!
//! - `GET {conversation}/api/conv/blocksharing/getConvers`, params `{}`. The answer is
//!   `{convers: [{destId, isGroup, isActor, createdAt}]}`, the conversations where it is on.
//! - Changes come as a `conv_settings` control with `act` `update_block_sharing`
//!   (`{threadId, isGroup, isEnabled, fromId, isMsgInfo}`).
//!
//! zalor only reads the setting and obeys it; turning it on needs a zBusiness package.

use serde::Deserialize;
use serde_json::Value;

use super::ApiCall;
use super::types::NumStr;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `GET {conversation}/api/conv/blocksharing/getConvers`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GetBlockSharingConvers;

impl ApiCall for GetBlockSharingConvers {
    const COMMAND_ID: u32 = 0;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/conv/blocksharing/getConvers";
    const METHOD: Method = Method::Get;
    type Response = BlockSharingConvers;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new())
    }
}

/// The answer of [`GetBlockSharingConvers`].
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct BlockSharingConvers {
    pub convers: Vec<BlockSharingConv>,
}

/// One conversation with block sharing on: `dest_id` is the bare user or group id.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BlockSharingConv {
    pub dest_id: NumStr,
    #[serde(deserialize_with = "flag")]
    pub is_group: bool,
}

fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::String(s) => s == "1" || s == "true",
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_reads_numbers_and_flags() {
        let got: BlockSharingConvers = serde_json::from_value(serde_json::json!({
            "convers": [
                {"destId": 12, "isGroup": 1, "isActor": 0, "createdAt": 5},
                {"destId": "34", "isGroup": false}
            ]
        }))
        .unwrap();
        let got: Vec<_> = got
            .convers
            .iter()
            .map(|c| (c.dest_id.as_str(), c.is_group))
            .collect();
        assert_eq!(got, [("12", true), ("34", false)]);
    }
}
