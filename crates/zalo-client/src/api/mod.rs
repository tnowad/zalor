//! Typed post-login API calls (`docs/re/web-api-catalog.md` §9).
//!
//! Each call is a request struct implementing [`ApiCall`]: its command id,
//! domain type, path, method, extra query fields, plaintext params (built as
//! an ordered [`Params`], in the key order the official client sends) and
//! response type. [`ApiClient::call_api`] sends it with the
//! [`SessionCodec`] and parses the envelope's `data` into the response.
//!
//! Only calls whose request *and* response shapes were captured on the wire
//! (capture `web-1`) are here by default. The rows the catalogue marks "not
//! captured" (1-1 send, stickers, reactions, recall) are in
//! `api::unverified`, behind the off-by-default `unverified-api` feature.
//!
//! `imei` is filled from [`ClientInfo`], never by callers.

// Login password and two-step verification; unverified (shapes from the PC bundle).
#[cfg(feature = "unverified-api")]
pub mod account_security;
#[cfg(feature = "unverified-api")]
pub mod autoreply;
pub mod block_sharing;
pub mod chat_actions;
#[cfg(feature = "unverified-api")]
pub mod composer;
pub mod contact_tab;
pub mod contacts;
mod conversation;
// End-to-end encrypted sends (`docs/re/e2ee.md`): shapes from the PC bundle, not captured.
#[cfg(feature = "unverified-api")]
pub mod e2ee;
// The GIF picker and GIF messages; unverified (docs/re/gif.md).
#[cfg(feature = "unverified-api")]
pub mod gif;
mod group;
// Deputies, owner, settings, join link and requests, leaving, disbanding
// (`docs/re/group-admin.md`); unverified, the read-only calls aside.
pub mod group_admin;
#[cfg(feature = "unverified-api")]
pub mod group_create;
// Adding a person to several groups; unverified.
#[cfg(feature = "unverified-api")]
pub mod group_invite;
// Polls, reminders and board notes (`docs/re/group-tools.md`); unverified except the two list
// calls marked so. (The module's own docs say more; an outer doc here would make rustdoc resolve
// their links from this module.)
pub mod group_tools;
// Link previews (`parselink`) and link messages; unverified (docs/re/link-preview.md).
#[cfg(feature = "unverified-api")]
pub mod link;
// The maintenance check; unverified.
#[cfg(feature = "unverified-api")]
pub mod maintenance;
#[cfg(feature = "unverified-api")]
pub mod message_actions;
mod models;
// The account's own profile, avatar and online mode (`docs/re/my-profile.md`); unverified.
#[cfg(feature = "unverified-api")]
pub mod my_profile;
#[cfg(feature = "unverified-api")]
pub mod pins;
mod presence;
// Privacy settings, `setting/me` and `setting/update`; unverified (shapes from the PC bundle).
pub mod privacy;
mod profile;
// Full-size and earlier profile pictures; unverified (shapes from the PC bundle).
#[cfg(feature = "unverified-api")]
pub mod profile_media;
#[cfg(feature = "unverified-api")]
pub mod quick_messages;
#[cfg(feature = "unverified-api")]
pub mod reaction_icons;
#[cfg(feature = "unverified-api")]
pub mod report;
#[cfg(feature = "unverified-api")]
pub mod row_actions;
// The personal To-do board (`docs/re/todo.md`); unverified.
#[cfg(feature = "unverified-api")]
pub mod todo;
mod types;
// Zalo AI translation of one message; unverified.
#[cfg(feature = "unverified-api")]
pub mod translate;
// The account's own product catalogs, read only; unverified.
#[cfg(feature = "unverified-api")]
pub mod catalog;
#[cfg(feature = "unverified-api")]
pub mod unverified;
pub mod upload;
// Disappearing messages: the per-conversation ttl; unverified (shapes from the PC bundle).
#[cfg(feature = "unverified-api")]
pub mod vanish;
pub mod voice;
#[cfg(feature = "unverified-api")]
pub mod voice_text;

#[cfg(test)]
mod tests;

use serde::de::DeserializeOwned;
use serde_json::Value;

pub use conversation::{
    ArchivedChats, ArchivedItem, GetLastMsgs, GetUnreadMarks, HiddenConvs, HiddenThread, LastMsgs,
    ListArchived, ListHidden, ListPinned, PinnedConvs, SeenResult, SubtabSeen, SubtabSeenInfo,
    SubtabSeenItem, UnreadMark, UnreadMarks, UnreadMarksResp, thread_key,
};
pub use group::{
    DeliveredInfo, DeliveredItem, GetGroupInfo, GetGroupList, GetGroupMembers, GetGroupRecent,
    GroupDelivered, GroupInfoResp, GroupList, GroupMembersResp, GroupRecent, GroupTyping,
    NEWEST_MSG_ID, SendGroupText, SendResult,
};
pub use models::{
    Alias, BizPkg, ClearUnread, GroupInfo, GroupMsg, GroupSetting, MemberProfile, MiniProfile,
    Mute, OaInfo, ParamsExt, Profile, UserMsg,
};
pub use presence::{
    GetLastOnline, LAST_ONLINE_GROUP, LAST_ONLINE_OA, LAST_ONLINE_USER, LastOnline,
};
pub use profile::{
    AliasList, DecryptGlobalIds, GetFriends, GetMe, GetMiniProfiles, GetMute, GetProfilesV2,
    GlobalIdMap, ListAliases, MeResp, MuteList, ProfilesV2Resp, VerifyFriends, VerifyFriendsResp,
};
pub use types::{IntOrStr, JsonString, NumStr, from_value_lenient, strip_nulls};

use crate::codec::{Params, SessionCodec};
use crate::error::Result;
use crate::hosts::DomainType;
use crate::http::{ApiClient, ApiRequest, ClientInfo, Method, Target, Transport};

/// `avatar_size` the web client asks for.
pub const AVATAR_SIZE: u32 = 160;

/// `nretry=0`, appended after `params` on the calls that carry it
/// (`getfriends`, `alias/list/v2`, `getrecentv2`, `sendmsg`, `subtab/seen`).
pub const NRETRY: (&str, &str) = ("nretry", "0");

/// One typed session call.
///
/// The query is `zpw_ver, zpw_type` ([`crate::http::CommonQuery::Version`]),
/// then `params` for GET, then [`ApiCall::EXTRA_QUERY`]; POST sends `params`
/// as a form field.
pub trait ApiCall {
    /// The `api.request` command id (logged by the official client, not sent).
    const COMMAND_ID: u32;
    const DOMAIN: DomainType;
    /// Path below the domain's active host.
    const PATH: &'static str;
    /// GET puts `params` in the query, POST in the form body.
    const METHOD: Method;
    /// Unsigned query fields after `params`, as `(name, value)`.
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[];
    /// The envelope's `data`, decrypted.
    type Response: DeserializeOwned;

    /// The plaintext params object, in wire order; `None` sends no `params`
    /// at all (`getlg/v4`).
    fn params(&self, info: &ClientInfo) -> Option<Params>;

    /// The [`ApiRequest`] for this call.
    fn request(&self, info: &ClientInfo) -> ApiRequest {
        let mut req = ApiRequest::new(
            Self::METHOD,
            Target::Domain(Self::DOMAIN, Self::PATH.to_owned()),
        );
        req.params = self.params(info);
        for (k, v) in Self::EXTRA_QUERY {
            req = req.query(*k, *v);
        }
        req
    }
}

impl<T: Transport> ApiClient<T> {
    /// Sends a typed call and parses its `data`.
    ///
    /// `null` members are dropped before parsing so they fall back to the
    /// field defaults ([`strip_nulls`]).
    pub async fn call_api<C: ApiCall>(
        &self,
        call: &C,
        codec: &SessionCodec,
    ) -> Result<C::Response> {
        let data = self.call_api_raw(call, codec).await?;
        Ok(from_value_lenient(data)?)
    }

    /// Sends a typed call and returns its decrypted `data` untouched (for
    /// `--json` output and for shapes the types do not cover).
    pub async fn call_api_raw<C: ApiCall>(&self, call: &C, codec: &SessionCodec) -> Result<Value> {
        self.call(&call.request(self.info()), codec).await
    }
}
