//! Profiles, friends, mutes, aliases and global ids (§4.1).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::models::{Alias, MiniProfile, Mute, Profile};
use super::types::{JsonString, NumStr};
use super::{AVATAR_SIZE, ApiCall, NRETRY};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `GET {profile}/api/social/profile/me-v2` (11139): the own profile.
///
/// The web adds `os` and `browser` to the query; those are web-only (their
/// values were redacted in the capture) and are not sent here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetMe {
    pub avatar_size: u32,
}

impl Default for GetMe {
    fn default() -> Self {
        Self {
            avatar_size: AVATAR_SIZE,
        }
    }
}

impl ApiCall for GetMe {
    const COMMAND_ID: u32 = 11139;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/me-v2";
    const METHOD: Method = Method::Get;
    type Response = MeResp;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("avatar_size", self.avatar_size)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `me-v2` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeResp {
    pub profile: Profile,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct MeResp {}
);

/// `GET {profile}/api/social/friend/getfriends` (11137), query `init, nretry`.
///
/// `init`'s value was redacted in the capture (one character); `1` is
/// assumed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetFriends {
    pub inc_invalid: i64,
    pub page: u32,
    pub count: u32,
    pub avatar_size: u32,
    pub actiontime: i64,
}

impl Default for GetFriends {
    /// Everything in one page, as the web does (page 1, count 20000).
    fn default() -> Self {
        Self {
            inc_invalid: 1,
            page: 1,
            count: 20_000,
            avatar_size: AVATAR_SIZE,
            actiontime: 0,
        }
    }
}

impl ApiCall for GetFriends {
    const COMMAND_ID: u32 = 11137;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/friend/getfriends";
    const METHOD: Method = Method::Get;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[("init", "1"), NRETRY];
    type Response = Vec<Profile>;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("incInvalid", self.inc_invalid)
                .with("page", self.page)
                .with("count", self.count)
                .with("avatar_size", self.avatar_size)
                .with("actiontime", self.actiontime)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `POST {profile}/api/social/friend/getprofiles/v2` (11140): profiles by
/// `"<uid>_<version>"` (version 0 = always send).
#[derive(Clone, PartialEq, Eq)]
pub struct GetProfilesV2 {
    pub phonebook_version: i64,
    pub friend_pversion_map: Vec<String>,
    pub avatar_size: u32,
    pub show_online_status: i64,
}

zalo_redact::redacted_debug!(struct GetProfilesV2 { avatar_size, show_online_status });

impl GetProfilesV2 {
    /// The full profiles of `uids`.
    pub fn for_uids<S: AsRef<str>>(uids: &[S]) -> Self {
        Self {
            phonebook_version: 0,
            friend_pversion_map: uids.iter().map(|u| format!("{}_0", u.as_ref())).collect(),
            avatar_size: AVATAR_SIZE,
            show_online_status: 1,
        }
    }
}

impl ApiCall for GetProfilesV2 {
    const COMMAND_ID: u32 = 11140;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/friend/getprofiles/v2";
    const METHOD: Method = Method::Post;
    type Response = ProfilesV2Resp;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("phonebook_version", self.phonebook_version)
                .with("friend_pversion_map", self.friend_pversion_map.clone())
                .with("avatar_size", self.avatar_size)
                .with("language", info.language.as_str())
                .with("show_online_status", self.show_online_status)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `getprofiles/v2` data (snake-case keys on the wire).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfilesV2Resp {
    pub unchanged_profiles: Value,
    pub phonebook_version: i64,
    pub changed_profiles: BTreeMap<String, Profile>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct ProfilesV2Resp {}
);

/// `POST {profile}/api/social/friend/verify` (11138): the PC client's 24-hour friend-list
/// verification (`VerifyFriendsManager._callApi`, `time_interval_verify_fr_list`). Sends the
/// stored `phonebook_version` and one `"<userId>_<lastUpdateTime>"` per friend; the server
/// answers with the friends that changed and the ones that are no longer friends.
///
/// UNVERIFIED against a live server: the request is the bundle's (`verifyFriendList`), the
/// answer keys are those `_handleSucess` reads (`friends`, `nonefriends`, `phonebook_version`).
/// Callers must treat any failure as "keep the cached list".
#[derive(Clone, PartialEq, Eq)]
pub struct VerifyFriends {
    pub phonebook_version: i64,
    pub friend_pversion_map: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct VerifyFriends {}
);

impl ApiCall for VerifyFriends {
    const COMMAND_ID: u32 = 11138;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/friend/verify";
    const METHOD: Method = Method::Post;
    type Response = VerifyFriendsResp;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("phonebook_version", self.phonebook_version)
                .with("friend_pversion_map", self.friend_pversion_map.clone())
                .with("avatar_size", AVATAR_SIZE)
                .with("language", info.language.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `friend/verify` data: `friends` (changed, by uid), `nonefriends` (no longer friends, by
/// uid) and the new `phonebook_version`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifyFriendsResp {
    pub friends: BTreeMap<String, Profile>,
    pub nonefriends: BTreeMap<String, Profile>,
    pub phonebook_version: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct VerifyFriendsResp {}
);

/// `POST {profile}/api/social/friend/getminiprofiles` (12134). No `imei`.
#[derive(Clone, PartialEq, Eq)]
pub struct GetMiniProfiles {
    pub friend_ids: Vec<String>,
    pub avatar_size: u32,
    pub inc_invalid: i64,
    /// 5 in the capture.
    pub src_req: i64,
}

zalo_redact::redacted_debug!(struct GetMiniProfiles { avatar_size, inc_invalid, src_req });

impl GetMiniProfiles {
    pub fn new(friend_ids: Vec<String>) -> Self {
        Self {
            friend_ids,
            avatar_size: AVATAR_SIZE,
            inc_invalid: 1,
            src_req: 5,
        }
    }
}

impl ApiCall for GetMiniProfiles {
    const COMMAND_ID: u32 = 12134;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/friend/getminiprofiles";
    const METHOD: Method = Method::Post;
    /// Keyed by uid.
    type Response = BTreeMap<String, MiniProfile>;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("friend_ids", self.friend_ids.clone())
                .with("avatar_size", self.avatar_size)
                .with("incInvalid", self.inc_invalid)
                .with("srcReq", self.src_req),
        )
    }
}

/// `GET {profile}/api/social/profile/getmute` (11280).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetMute;

impl ApiCall for GetMute {
    const COMMAND_ID: u32 = 11280;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/getmute";
    const METHOD: Method = Method::Get;
    type Response = MuteList;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

/// `getmute` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MuteList {
    pub chat_entries: Vec<Mute>,
    pub group_chat_entries: Vec<Mute>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct MuteList {}
);

/// `GET {alias}/api/alias/list/v2` (12205), query `nretry`.
///
/// The catalogue table lists no extra query for this call, but capture
/// `web-1` (`http_exchanges.jsonl`) shows `nretry` after `params`; the
/// capture wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListAliases {
    pub page: u32,
    pub count: u32,
    pub src: i64,
}

impl Default for ListAliases {
    fn default() -> Self {
        Self {
            page: 1,
            count: 20_000,
            src: 1,
        }
    }
}

impl ApiCall for ListAliases {
    const COMMAND_ID: u32 = 12205;
    const DOMAIN: DomainType = DomainType::Alias;
    const PATH: &'static str = "/api/alias/list/v2";
    const METHOD: Method = Method::Get;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = AliasList;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("page", self.page)
                .with("count", self.count)
                .with("src", self.src)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `alias/list/v2` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AliasList {
    pub items: Vec<Alias>,
    pub update_time: NumStr,
    pub has_more: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct AliasList { has_more });

/// `GET {profile}/api/gid/decrypt` (12054): global ids to numeric uids.
/// No `imei`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DecryptGlobalIds {
    pub global_uids: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct DecryptGlobalIds {}
);

impl ApiCall for DecryptGlobalIds {
    const COMMAND_ID: u32 = 12054;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/gid/decrypt";
    const METHOD: Method = Method::Get;
    type Response = GlobalIdMap;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("globalUids", JsonString(&self.global_uids).to_json()))
    }
}

/// `gid/decrypt` data: `{data: {globalId: uid}}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalIdMap {
    pub data: BTreeMap<String, NumStr>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct GlobalIdMap {}
);
