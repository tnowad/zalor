//! Presence: when a user was last active.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ApiCall;
use super::types::IntOrStr;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `conv_type` of a group in [`GetLastOnline`].
pub const LAST_ONLINE_GROUP: i64 = 0;
/// `conv_type` of a person.
pub const LAST_ONLINE_USER: i64 = 1;
/// `conv_type` of an official account.
pub const LAST_ONLINE_OA: i64 = 2;

/// `GET {profile}/api/social/profile/lastOnline` (12090): when a user was
/// last active. Params (official `getOnlinStatus`): `{uid, conv_type, imei}`.
///
/// Read-only. The shape is from the official bundle; the web capture has no
/// such request, so the response (`{lastOnline, settings}`) is decoded
/// leniently.
#[derive(Clone, PartialEq, Eq)]
pub struct GetLastOnline {
    pub uid: String,
    pub conv_type: i64,
}

zalo_redact::redacted_debug!(struct GetLastOnline { conv_type });

impl GetLastOnline {
    /// A person ([`LAST_ONLINE_USER`]).
    pub fn user(uid: impl Into<String>) -> Self {
        Self {
            uid: uid.into(),
            conv_type: LAST_ONLINE_USER,
        }
    }
}

impl ApiCall for GetLastOnline {
    const COMMAND_ID: u32 = 12090;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/lastOnline";
    const METHOD: Method = Method::Get;
    type Response = LastOnline;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("uid", self.uid.as_str())
                .with("conv_type", self.conv_type)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `lastOnline` data: `lastOnline` in ms (0 or absent when the user hides
/// it) and the conversation `settings`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastOnline {
    #[serde(rename = "lastOnline")]
    pub last_online: IntOrStr,
    pub settings: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct LastOnline {}
);

impl LastOnline {
    /// The last-online time in ms, if the server gave a positive one.
    pub fn millis(&self) -> Option<i64> {
        self.last_online.as_i64().filter(|t| *t > 0)
    }
}
