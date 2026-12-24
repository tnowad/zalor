//! Adding one person to several groups (`group/invite/multi`), from the PC bundle
//! (`inviteMemberMulti`). Not captured on the wire, hence the `unverified-api` feature.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ApiCall;
use super::group_create::MEMBER_FROM_FRIENDS;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `srcInteraction` when the invitation starts on the person's profile
/// (`MULTI_GROUP_INTERACTION_SRC.PROFILE`).
pub const SRC_PROFILE: i64 = 0;

/// `GET {group}/api/group/invite/multi` (12605): add `member` to each of `grids`.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteMulti {
    pub grids: Vec<String>,
    pub member: String,
    pub member_type: i64,
}

zalo_redact::redacted_debug!(struct InviteMulti { member_type });

impl InviteMulti {
    pub fn new(grids: Vec<String>, member: impl Into<String>) -> Self {
        Self {
            grids,
            member: member.into(),
            member_type: MEMBER_FROM_FRIENDS,
        }
    }
}

impl ApiCall for InviteMulti {
    const COMMAND_ID: u32 = 12605;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/invite/multi";
    const METHOD: Method = Method::Get;
    type Response = InviteMultiResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grids", self.grids.clone())
                .with("member", self.member.as_str())
                .with("memberType", self.member_type)
                .with("srcInteraction", SRC_PROFILE)
                .with("clientLang", info.language.as_str()),
        )
    }
}

/// Group id -> `{error_code}`. The bundle reads it as `grid_message_map` in one place and logs
/// it as `grid_error_map` in another, so both are accepted.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InviteMultiResult {
    pub grid_message_map: Map<String, Value>,
    pub grid_error_map: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct InviteMultiResult {}
);

impl InviteMultiResult {
    /// The error code of `grid`; `None` when the person was added (no entry, or code 0).
    pub fn error_of(&self, grid: &str) -> Option<i64> {
        [&self.grid_message_map, &self.grid_error_map]
            .into_iter()
            .find_map(|m| m.get(grid))
            .and_then(|e| {
                let code = e.get("error_code").unwrap_or(e);
                code.as_i64().or_else(|| code.as_str()?.parse().ok())
            })
            .filter(|c| *c != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn errors_are_read_per_group() {
        let r: InviteMultiResult = serde_json::from_value(json!({
            "grid_message_map": {"1": {"error_code": 0}, "2": {"error_code": 178}},
        }))
        .unwrap();
        assert_eq!(r.error_of("1"), None);
        assert_eq!(r.error_of("2"), Some(178));
        assert_eq!(r.error_of("3"), None);
    }
}
