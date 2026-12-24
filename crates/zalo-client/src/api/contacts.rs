//! Contacts: friend requests, find by phone, block lists (`docs/re/contacts.md`).
//!
//! Every path, method and param set is from the PC bundle's request builders
//! (`friend/*` on the friend domain); the response shapes are the fields the
//! PC UI reads, decoded leniently (unknown members are kept in `extra`).
//! Nothing here was captured on the wire (capture `web-1` has `blocklistv2`
//! only, empty). Request-sending calls ([`SendFriendRequest`], [`AcceptFriend`],
//! [`RejectFriend`], [`UndoFriendRequest`], [`BlockUser`], ...) change account
//! state and are never run by tests against the live service.
//!
//! Prior art: zca-js (`findUser`, `sendFriendRequest`, `getSentFriendRequest`,
//! `getFriendRecommendations`, `blockUser`), MIT; the shapes were
//! re-derived from the PC bundle.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::types::{IntOrStr, NumStr};
use super::{ApiCall, NRETRY};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `avatar_size` the PC asks for in a phone lookup.
pub const LOOKUP_AVATAR_SIZE: u32 = 240;

/// `reqsrc` of a request sent from a phone-number search (the PC's
/// `FRIEND_REQUEST_SRC_GLOBAL_PHONE`, read from the bundle).
pub const SRC_GLOBAL_PHONE: i64 = 85;
/// `reqsrc` when there is none (the PC default).
pub const SRC_NONE: i64 = -1;

/// A phone number as `friend/profile/get` wants it: digits with the
/// Vietnamese country code. The PC does `0xxxxxxxxx` to `84xxxxxxxxx` only
/// (verified); stripping `+`, spaces and punctuation is ours.
///
/// Returns `None` when fewer than 8 or more than 15 digits remain.
pub fn normalize_phone(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(char::is_ascii_digit).collect();
    let digits = match digits.strip_prefix("00") {
        Some(rest) => rest.to_owned(),
        None => digits,
    };
    let normal = match digits.strip_prefix('0') {
        Some(rest) => format!("84{rest}"),
        None => digits,
    };
    (8..=15).contains(&normal.len()).then_some(normal)
}

/// `GET {friend}/api/friend/profile/get` (11420): the profile behind a
/// phone number. Params (PC `getUserByPhone`): `{phone, avatar_size,
/// language, imei}`; `reqSrc` is added when the caller gives one.
///
/// Error 216 = invalid phone number (verified, PC toast).
#[derive(Clone, PartialEq, Eq)]
pub struct FindUser {
    /// Already normalised ([`normalize_phone`]).
    pub phone: String,
    pub req_src: Option<i64>,
}

zalo_redact::redacted_debug!(struct FindUser { req_src });

impl FindUser {
    pub fn new(phone: impl Into<String>) -> Self {
        Self {
            phone: phone.into(),
            req_src: None,
        }
    }
}

impl ApiCall for FindUser {
    const COMMAND_ID: u32 = 11420;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/profile/get";
    const METHOD: Method = Method::Get;
    type Response = FoundUser;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let mut p = Params::new()
            .with("phone", self.phone.as_str())
            .with("avatar_size", LOOKUP_AVATAR_SIZE)
            .with("language", info.language.as_str())
            .with("imei", info.imei.as_str());
        if let Some(src) = self.req_src {
            p = p.with("reqSrc", src);
        }
        Some(p)
    }
}

/// `profile/get` data. `uid` is verified (the PC reads `data.uid`); the rest
/// is zca-js and the PC's profile shape.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FoundUser {
    pub uid: NumStr,
    pub zalo_name: String,
    pub display_name: String,
    pub avatar: String,
    pub cover: String,
    pub gender: i64,
    pub dob: IntOrStr,
    pub sdob: String,
    pub status: String,
    #[serde(rename = "globalId")]
    pub global_id: String,
    #[serde(rename = "isFr")]
    pub is_fr: i64,
    #[serde(rename = "isBlocked")]
    pub is_blocked: i64,
    #[serde(rename = "phoneNumber")]
    pub phone_number: NumStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct FoundUser { gender, is_fr, is_blocked });

impl FoundUser {
    /// `display_name`, else `zalo_name`, else the uid.
    pub fn name(&self) -> &str {
        [&self.display_name, &self.zalo_name]
            .into_iter()
            .find(|s| !s.is_empty())
            .map_or(self.uid.as_str(), String::as_str)
    }
}

/// `GET {friend}/api/friend/search/by-user-name` (10004): the profile behind a Zalo
/// username. Params (PC `getUserByUsername`): `{user_name, avatar_size}`. The data is read
/// as `profile/get`'s (the PC takes `data.uid`). Unverified.
#[derive(Clone, PartialEq, Eq)]
pub struct FindByUsername {
    pub username: String,
}

zalo_redact::redacted_debug!(
    struct FindByUsername {}
);

impl ApiCall for FindByUsername {
    const COMMAND_ID: u32 = 10004;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/search/by-user-name";
    const METHOD: Method = Method::Get;
    type Response = FoundUser;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("user_name", self.username.as_str())
                .with("avatar_size", LOOKUP_AVATAR_SIZE),
        )
    }
}

/// `POST {friend}/api/friend/recommendsv2/remove` (11438): dismisses a suggestion.
/// Params (PC `removeRecommendedFriendV2`): `{uid, src, type}`. Unverified.
#[derive(Clone, PartialEq, Eq)]
pub struct DismissRecommendation {
    pub uid: String,
    pub src: i64,
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct DismissRecommendation { src, kind });

impl ApiCall for DismissRecommendation {
    const COMMAND_ID: u32 = 11438;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/recommendsv2/remove";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("uid", self.uid.as_str())
                .with("src", self.src)
                .with("type", self.kind),
        )
    }
}

/// `GET {profile}/api/social/friend/onlines` (11290): the friends online now. Params
/// `{imei}`; the PC reads `{onlines: [{userId, ...}]}`. Unverified.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListOnlineFriends;

impl ApiCall for ListOnlineFriends {
    const COMMAND_ID: u32 = 11290;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/friend/onlines";
    const METHOD: Method = Method::Get;
    type Response = OnlineFriends;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnlineFriends {
    pub onlines: Vec<OnlineFriend>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct OnlineFriends {}
);

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OnlineFriend {
    pub user_id: NumStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct OnlineFriend {}
);

/// `POST {friend}/api/friend/mget-qr` (12128): QR code pictures of users. Params
/// `{fids: [uid]}`; data is a map `uid -> picture URL` (as the PC keeps it). Unverified.
#[derive(Clone, PartialEq, Eq)]
pub struct GetQrCodes {
    pub uids: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct GetQrCodes {}
);

impl ApiCall for GetQrCodes {
    const COMMAND_ID: u32 = 12128;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/mget-qr";
    const METHOD: Method = Method::Post;
    type Response = BTreeMap<String, Value>;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let fids = self.uids.clone();
        Some(Params::new().with("fids", Value::from(fids)))
    }
}

/// `POST {profile}/api/social/oa/block` (12681) or `unblock` (12682): messages and
/// notifications of an Official Account. Params `{oaid}` (PC `setBlockOA`). Unverified.
#[derive(Clone, PartialEq, Eq)]
pub struct BlockOa {
    pub oaid: String,
}

zalo_redact::redacted_debug!(
    struct BlockOa {}
);

impl ApiCall for BlockOa {
    const COMMAND_ID: u32 = 12681;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/oa/block";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("oaid", self.oaid.as_str()))
    }
}

/// See [`BlockOa`]; same params.
#[derive(Clone, PartialEq, Eq)]
pub struct UnblockOa {
    pub oaid: String,
}

zalo_redact::redacted_debug!(
    struct UnblockOa {}
);

impl ApiCall for UnblockOa {
    const COMMAND_ID: u32 = 12682;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/oa/unblock";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("oaid", self.oaid.as_str()))
    }
}

/// `GET {friend}/api/friend/requested/list` (12203): the friend requests the
/// account sent. Params `{imei}`; data is a map `userId -> SentRequest`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListSentRequests;

impl ApiCall for ListSentRequests {
    const COMMAND_ID: u32 = 12203;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/requested/list";
    const METHOD: Method = Method::Get;
    type Response = BTreeMap<String, SentRequest>;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

/// One sent request (`userId`, `avatar`, `displayName`, `zaloName` and
/// `fReqInfo.message/time` are read by the PC's sent-requests row).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SentRequest {
    pub user_id: NumStr,
    pub display_name: String,
    pub zalo_name: String,
    pub avatar: String,
    pub f_req_info: Option<RequestInfo>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct SentRequest {}
);

/// `fReqInfo`: the greeting and when it was sent (seconds; `-1` unknown).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestInfo {
    pub message: String,
    pub time: i64,
    /// Where it was sent from (`FRIEND_REQUEST_SRC_*`).
    pub src: IntOrStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct RequestInfo { time });

/// `GET {friend}/api/friend/recommendsv2/list` (11437): the contact-tab
/// suggestions *and* the requests received (`recommType == 2`). Params
/// `{imei}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListRecommendations;

impl ApiCall for ListRecommendations {
    const COMMAND_ID: u32 = 11437;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/recommendsv2/list";
    const METHOD: Method = Method::Get;
    type Response = Recommendations;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

/// `recommendsv2/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Recommendations {
    pub recomm_items: Vec<RecommItem>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct Recommendations {}
);

/// `dataInfo.recommType` of a "people you may know" suggestion.
pub const RECOMM_SUGGESTION: i64 = 1;

/// `dataInfo.recommType` of a request received.
pub const RECOMM_REQUEST: i64 = 2;

impl Recommendations {
    /// The "people you may know" entries, in the server's order.
    pub fn suggested(&self) -> impl Iterator<Item = &RecommInfoData> {
        self.recomm_items
            .iter()
            .map(|i| &i.data_info)
            .filter(|d| d.recomm_type == RECOMM_SUGGESTION && !d.user_id.as_str().is_empty())
    }

    /// The requests received, newest first.
    pub fn received(&self) -> Vec<&RecommInfoData> {
        let mut list: Vec<&RecommInfoData> = self
            .recomm_items
            .iter()
            .map(|i| &i.data_info)
            .filter(|d| d.recomm_type == RECOMM_REQUEST && !d.user_id.as_str().is_empty())
            .collect();
        list.sort_by_key(|d| std::cmp::Reverse(d.recomm_time.as_i64().unwrap_or(0)));
        list
    }
}

/// One `recommItems[]` entry.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RecommItem {
    pub recomm_item_type: i64,
    pub data_info: RecommInfoData,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct RecommItem { recomm_item_type });

/// `recommItems[].dataInfo`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RecommInfoData {
    pub user_id: NumStr,
    pub display_name: String,
    pub zalo_name: String,
    pub avatar: String,
    pub recomm_type: i64,
    pub recomm_src: i64,
    pub recomm_time: IntOrStr,
    /// Whether the account has looked at the request (`read-requests`). A boolean on the wire
    /// (live, 2026-12-07; read as 0 or 1 here); absent counts as not seen.
    pub is_seen_friend_req: IntOrStr,
    pub recomm_info: Option<RecommMessage>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct RecommInfoData { recomm_type, recomm_src });

/// `dataInfo.recommInfo`: the greeting of a request received.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecommMessage {
    pub message: String,
    pub source: IntOrStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct RecommMessage {}
);

/// `POST {friend}/api/friend/sendreq` (11424): sends a friend request.
/// Params (PC `sendFriendRequest`): `{toid, msg, reqsrc, imei, language}`.
/// Error 224 = the target's friend list is full (PC log).
#[derive(Clone, PartialEq, Eq)]
pub struct SendFriendRequest {
    pub to: String,
    pub message: String,
    pub req_src: i64,
}

zalo_redact::redacted_debug!(struct SendFriendRequest { req_src });

impl ApiCall for SendFriendRequest {
    const COMMAND_ID: u32 = 11424;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/sendreq";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("toid", self.to.as_str())
                .with("msg", self.message.as_str())
                .with("reqsrc", self.req_src)
                .with("imei", info.imei.as_str())
                .with("language", info.language.as_str()),
        )
    }
}

/// `POST {friend}/api/friend/accept` (11427): `{fid, language}`.
#[derive(Clone, PartialEq, Eq)]
pub struct AcceptFriend {
    pub from: String,
}

zalo_redact::redacted_debug!(
    struct AcceptFriend {}
);

impl ApiCall for AcceptFriend {
    const COMMAND_ID: u32 = 11427;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/accept";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("fid", self.from.as_str())
                .with("language", info.language.as_str()),
        )
    }
}

/// `POST {friend}/api/friend/reject` (11428): `{fid}` (decline a request).
#[derive(Clone, PartialEq, Eq)]
pub struct RejectFriend {
    pub from: String,
}

zalo_redact::redacted_debug!(
    struct RejectFriend {}
);

impl ApiCall for RejectFriend {
    const COMMAND_ID: u32 = 11428;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/reject";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("fid", self.from.as_str()))
    }
}

/// `POST {friend}/api/friend/undo` (11441): `{fid}` (take back a request
/// the account sent).
#[derive(Clone, PartialEq, Eq)]
pub struct UndoFriendRequest {
    pub to: String,
}

zalo_redact::redacted_debug!(
    struct UndoFriendRequest {}
);

impl ApiCall for UndoFriendRequest {
    const COMMAND_ID: u32 = 11441;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/undo";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("fid", self.to.as_str()))
    }
}

/// `POST {friend}/api/friend/remove` (11423): unfriend. `{fid, imei}`.
#[derive(Clone, PartialEq, Eq)]
pub struct RemoveFriend {
    pub uid: String,
}

zalo_redact::redacted_debug!(
    struct RemoveFriend {}
);

impl ApiCall for RemoveFriend {
    const COMMAND_ID: u32 = 11423;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/remove";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("fid", self.uid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `POST {friend}/api/friend/block` (11422) or `unblock` (11433):
/// "Block messages and calls". `{fid, imei}` (PC `setBlockFriend`).
#[derive(Clone, PartialEq, Eq)]
pub struct BlockUser {
    pub uid: String,
}

zalo_redact::redacted_debug!(
    struct BlockUser {}
);

impl ApiCall for BlockUser {
    const COMMAND_ID: u32 = 11422;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/block";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("fid", self.uid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// See [`BlockUser`]; same params.
#[derive(Clone, PartialEq, Eq)]
pub struct UnblockUser {
    pub uid: String,
}

zalo_redact::redacted_debug!(
    struct UnblockUser {}
);

impl ApiCall for UnblockUser {
    const COMMAND_ID: u32 = 11433;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/unblock";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("fid", self.uid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `POST {friend}/api/friend/feed/block` (12204): "Do not allow this user
/// to view my feed" (the diary). `{fid, isBlockFeed, imei}`; `isBlockFeed`
/// is 1 to block, 0 to allow again.
#[derive(Clone, PartialEq, Eq)]
pub struct BlockFeed {
    pub uid: String,
    pub block: bool,
}

zalo_redact::redacted_debug!(struct BlockFeed { block });

impl ApiCall for BlockFeed {
    const COMMAND_ID: u32 = 12204;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/feed/block";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("fid", self.uid.as_str())
                .with("isBlockFeed", i64::from(self.block))
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {friend}/api/friend/blocklistv2` (11429), query `nretry`. Params
/// `{page, count, avatar}` (no `imei`). Seen on the wire with an empty list:
/// `{profiles:[], version, hasMore}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListBlocked {
    pub page: u32,
    pub count: u32,
    pub avatar: u32,
}

impl Default for ListBlocked {
    /// The PC's defaults (page 1, 50 rows, 75 px avatars).
    fn default() -> Self {
        Self {
            page: 1,
            count: 50,
            avatar: 75,
        }
    }
}

impl ApiCall for ListBlocked {
    const COMMAND_ID: u32 = 11429;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/blocklistv2";
    const METHOD: Method = Method::Get;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = BlockedList;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("page", self.page)
                .with("count", self.count)
                .with("avatar", self.avatar),
        )
    }
}

/// `blocklistv2` data. Profile items are decoded as [`BlockedUser`].
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockedList {
    pub profiles: Vec<BlockedUser>,
    pub version: i64,
    #[serde(rename = "hasMore")]
    pub has_more: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct BlockedList { version, has_more });

/// One blocked person (the PC's profile shape; both `userId` and `uid`
/// are accepted).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BlockedUser {
    #[serde(alias = "uid")]
    pub user_id: NumStr,
    pub display_name: String,
    pub zalo_name: String,
    pub avatar: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct BlockedUser {}
);

/// `GET {friend}/api/friend/reqstatus` (11430): where a request with `uid`
/// stands. `{fid, imei}`; data `{addFriendPrivacy, is_friend, is_requested,
/// is_requesting, isSeenFriendReq}` (names verified in the PC reader).
#[derive(Clone, PartialEq, Eq)]
pub struct GetRequestStatus {
    pub uid: String,
}

zalo_redact::redacted_debug!(
    struct GetRequestStatus {}
);

impl ApiCall for GetRequestStatus {
    const COMMAND_ID: u32 = 11430;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/reqstatus";
    const METHOD: Method = Method::Get;
    type Response = RequestStatus;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("fid", self.uid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `reqstatus` data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestStatus {
    #[serde(rename = "addFriendPrivacy")]
    pub add_friend_privacy: i64,
    pub is_friend: i64,
    /// We sent them a request.
    pub is_requested: i64,
    /// They sent us a request.
    pub is_requesting: i64,
    #[serde(rename = "isSeenFriendReq")]
    pub is_seen_friend_req: i64,
}

/// `POST {friend}/api/friend/group/related` (11439): groups shared with
/// friends. `{friend_ids: "<json array string>", imei}` (PC
/// `getRelatedGroup`). The response shape is not known: kept raw.
#[derive(Clone, PartialEq, Eq)]
pub struct RelatedGroups {
    pub friend_ids: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct RelatedGroups {}
);

impl ApiCall for RelatedGroups {
    const COMMAND_ID: u32 = 11439;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/group/related";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with(
                    "friend_ids",
                    serde_json::to_string(&self.friend_ids).unwrap_or_default(),
                )
                .with("imei", info.imei.as_str()),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{GET_Q, POST_Q, expect, typed};
    use super::*;

    #[test]
    fn phone_numbers_normalise_like_the_pc() {
        assert_eq!(
            normalize_phone("0912345678").as_deref(),
            Some("84912345678")
        );
        assert_eq!(
            normalize_phone("+84 912 345 678").as_deref(),
            Some("84912345678")
        );
        assert_eq!(
            normalize_phone("84912345678").as_deref(),
            Some("84912345678")
        );
        assert_eq!(
            normalize_phone("(091) 234-5678").as_deref(),
            Some("84912345678")
        );
        assert_eq!(
            normalize_phone("0084912345678").as_deref(),
            Some("84912345678")
        );
        assert_eq!(normalize_phone("123"), None);
        assert_eq!(normalize_phone("abc"), None);
        assert_eq!(normalize_phone(""), None);
    }

    #[tokio::test]
    async fn find_user_shape() {
        let data = json!({"uid": "555", "zalo_name": "An", "display_name": "An Nguyen",
            "avatar": "https://a/x.jpg", "gender": 1, "dob": 0, "sdob": "01/02/1990",
            "globalId": "g"});
        let (r, sent) = typed(&FindUser::new("84912345678"), data).await;
        expect::<FindUser>(&sent, GET_Q, &["phone", "avatar_size", "language", "imei"]);
        let p = sent.plain.unwrap();
        assert_eq!(p.get("phone"), Some(&json!("84912345678")));
        assert_eq!(p.get("avatar_size"), Some(&json!(240)));
        assert_eq!(r.uid.as_str(), "555");
        assert_eq!(r.name(), "An Nguyen");
        assert_eq!(r.sdob, "01/02/1990");
    }

    #[tokio::test]
    async fn sent_requests_are_a_map() {
        let data = json!({"7": {"userId": "7", "displayName": "B", "avatar": "u",
            "fReqInfo": {"message": "hi", "time": 1_700_000_000}}});
        let (r, sent) = typed(&ListSentRequests, data).await;
        expect::<ListSentRequests>(&sent, GET_Q, &["imei"]);
        let one = &r["7"];
        assert_eq!(one.user_id.as_str(), "7");
        let info = one.f_req_info.as_ref().unwrap();
        assert_eq!((info.message.as_str(), info.time), ("hi", 1_700_000_000));
    }

    #[tokio::test]
    async fn received_requests_come_from_the_recommendations() {
        let data = json!({"recommItems": [
            {"recommItemType": 1, "dataInfo": {"userId": "1", "displayName": "Old",
                "recommType": 2, "recommTime": 100,
                "recommInfo": {"message": "hello", "source": 3}}},
            {"recommItemType": 1, "dataInfo": {"userId": "2", "displayName": "Suggested",
                "recommType": 1}},
            {"recommItemType": 1, "dataInfo": {"userId": "3", "displayName": "New",
                "recommType": 2, "recommTime": "300"}}
        ]});
        let (r, sent) = typed(&ListRecommendations, data).await;
        expect::<ListRecommendations>(&sent, GET_Q, &["imei"]);
        let got = r.received();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].user_id.as_str(), "3");
        assert_eq!(got[1].recomm_info.as_ref().unwrap().message, "hello");
    }

    #[tokio::test]
    async fn state_changing_calls_have_the_pc_params() {
        let (_, s) = typed(
            &SendFriendRequest {
                to: "9".into(),
                message: "hi".into(),
                req_src: SRC_GLOBAL_PHONE,
            },
            json!({}),
        )
        .await;
        expect::<SendFriendRequest>(&s, POST_Q, &["toid", "msg", "reqsrc", "imei", "language"]);
        let (_, s) = typed(&AcceptFriend { from: "9".into() }, json!({})).await;
        expect::<AcceptFriend>(&s, POST_Q, &["fid", "language"]);
        let (_, s) = typed(&RejectFriend { from: "9".into() }, json!({})).await;
        expect::<RejectFriend>(&s, POST_Q, &["fid"]);
        let (_, s) = typed(&UndoFriendRequest { to: "9".into() }, json!({})).await;
        expect::<UndoFriendRequest>(&s, POST_Q, &["fid"]);
        let (_, s) = typed(&RemoveFriend { uid: "9".into() }, json!({})).await;
        expect::<RemoveFriend>(&s, POST_Q, &["fid", "imei"]);
        let (_, s) = typed(&BlockUser { uid: "9".into() }, json!({})).await;
        expect::<BlockUser>(&s, POST_Q, &["fid", "imei"]);
        let (_, s) = typed(&UnblockUser { uid: "9".into() }, json!({})).await;
        expect::<UnblockUser>(&s, POST_Q, &["fid", "imei"]);
        let (_, s) = typed(
            &BlockFeed {
                uid: "9".into(),
                block: true,
            },
            json!({}),
        )
        .await;
        expect::<BlockFeed>(&s, POST_Q, &["fid", "isBlockFeed", "imei"]);
        assert_eq!(s.plain.unwrap().get("isBlockFeed"), Some(&json!(1)));
    }

    #[tokio::test]
    async fn blocked_list_shape() {
        let (r, sent) = typed(
            &ListBlocked::default(),
            json!({"profiles": [{"userId": "4", "displayName": "X"}], "version": 3, "hasMore": 0}),
        )
        .await;
        expect::<ListBlocked>(
            &sent,
            &["zpw_ver", "zpw_type", "params", "nretry"],
            &["page", "count", "avatar"],
        );
        assert_eq!(r.profiles.len(), 1);
        assert_eq!(r.profiles[0].user_id.as_str(), "4");
        let (empty, _) = typed(
            &ListBlocked::default(),
            json!({"profiles": [], "version": 0, "hasMore": 0}),
        )
        .await;
        assert!(empty.profiles.is_empty());
    }

    #[tokio::test]
    async fn request_status_and_related_groups() {
        let (r, sent) = typed(
            &GetRequestStatus { uid: "9".into() },
            json!({"addFriendPrivacy": 1, "is_friend": 0, "is_requested": 1,
                "is_requesting": 0, "isSeenFriendReq": 0}),
        )
        .await;
        expect::<GetRequestStatus>(&sent, GET_Q, &["fid", "imei"]);
        assert_eq!((r.is_friend, r.is_requested), (0, 1));
        let (_, sent) = typed(
            &RelatedGroups {
                friend_ids: vec!["1".into(), "2".into()],
            },
            json!({}),
        )
        .await;
        expect::<RelatedGroups>(&sent, POST_Q, &["friend_ids", "imei"]);
        assert_eq!(
            sent.plain.unwrap().get("friend_ids"),
            Some(&json!("[\"1\",\"2\"]"))
        );
    }
}
