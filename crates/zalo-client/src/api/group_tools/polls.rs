//! Poll calls and the shapes they answer with.

use super::ApiCall;
use super::types::{JsonString, NumStr};
use super::{SRC_CHAT_BAR, lenient_bool, lenient_i64};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

// ---- polls -------------------------------------------------------------------------------------

/// The settings of a new poll, in the order PC's creation dialog builds them.
#[allow(clippy::struct_excessive_bools, reason = "independent wire flags")]
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PollSettings {
    pub question: String,
    pub options: Vec<String>,
    pub allow_multi_choices: bool,
    pub allow_add_new_option: bool,
    /// Results hidden until the user voted (`is_hide_vote_preview`).
    pub hide_vote_preview: bool,
    pub is_anonymous: bool,
    /// Deadline in ms since the epoch; 0 = none.
    pub expired_time: i64,
    /// Pin the poll to the top of the chat (`pinAct` true).
    pub pin: bool,
}

zalo_redact::redacted_debug!(struct PollSettings { allow_multi_choices, allow_add_new_option, hide_vote_preview, is_anonymous, expired_time });

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_poll}/api/poll/create` (12080): a poll in a group.
/// Params (PC poll v3 `createPollRequestData`, spread after `group_id`):
/// `group_id, question, options, expired_time, pinAct (bool),
/// allow_multi_choices, allow_add_new_option, is_hide_vote_preview,
/// is_anonymous, poll_type, src, imei`. PC pins the poll with a separate
/// [`PinTopic`](super::PinTopic) after the create succeeds when `pinAct` is set.
#[derive(Clone, PartialEq, Eq)]
pub struct CreatePoll {
    pub group_id: String,
    pub settings: PollSettings,
    /// [`SRC_CHAT_BAR`] from the toolbar.
    pub src: i64,
}

zalo_redact::redacted_debug!(struct CreatePoll { src });

impl CreatePoll {
    pub fn new(group_id: impl Into<String>, settings: PollSettings) -> Self {
        Self {
            group_id: group_id.into(),
            settings,
            src: SRC_CHAT_BAR,
        }
    }
}

impl ApiCall for CreatePoll {
    const COMMAND_ID: u32 = 12080;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/create";
    const METHOD: Method = Method::Post;
    type Response = PollDetail;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let s = &self.settings;
        Some(
            Params::new()
                .with("group_id", self.group_id.as_str())
                .with("question", s.question.trim())
                .with("options", s.options.clone())
                .with("expired_time", s.expired_time)
                .with("pinAct", s.pin)
                .with("allow_multi_choices", s.allow_multi_choices)
                // PC: adding options is off while results are hidden.
                .with(
                    "allow_add_new_option",
                    s.allow_add_new_option && !s.hide_vote_preview,
                )
                .with("is_hide_vote_preview", s.hide_vote_preview)
                .with("is_anonymous", s.is_anonymous)
                .with("poll_type", 0)
                .with("src", self.src)
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_poll}/api/poll/detail` (12081): `{poll_id, imei}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GetPollDetail {
    pub poll_id: i64,
}

impl ApiCall for GetPollDetail {
    const COMMAND_ID: u32 = 12081;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/detail";
    const METHOD: Method = Method::Post;
    type Response = PollDetail;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_poll}/api/poll/vote` (12084): `{poll_id, option_ids, imei}`.
/// The full new selection; an empty list removes the vote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VotePoll {
    pub poll_id: i64,
    pub option_ids: Vec<i64>,
}

impl ApiCall for VotePoll {
    const COMMAND_ID: u32 = 12084;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/vote";
    const METHOD: Method = Method::Get;
    type Response = PollOptionsResp;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("option_ids", self.option_ids.clone())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// One new option of [`AddPollOptions`]: `{voted, content}`.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct NewPollOption {
    /// Vote for it right away.
    pub voted: bool,
    pub content: String,
}

zalo_redact::redacted_debug!(struct NewPollOption { voted });

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {group_poll}/api/poll/option/add` (12083):
/// `{poll_id, new_options: json<[{voted, content}]>, voted_option_ids}` (no
/// `imei`). `voted_option_ids` is the user's current selection among the
/// existing options, kept as is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddPollOptions {
    pub poll_id: i64,
    pub new_options: Vec<NewPollOption>,
    pub voted_option_ids: Vec<i64>,
}

impl ApiCall for AddPollOptions {
    const COMMAND_ID: u32 = 12083;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/option/add";
    const METHOD: Method = Method::Get;
    type Response = PollOptionsResp;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("new_options", JsonString(&self.new_options).to_json())
                .with("voted_option_ids", self.voted_option_ids.clone()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_poll}/api/poll/end` (12089): `{poll_id, imei}`. Locks the
/// poll (creator or admin).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockPoll {
    pub poll_id: i64,
}

impl ApiCall for LockPoll {
    const COMMAND_ID: u32 = 12089;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/end";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group_poll}/api/poll/share` (12085): `{poll_id, imei}`. Posts the
/// poll into the group chat again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharePoll {
    pub poll_id: i64,
}

impl ApiCall for SharePoll {
    const COMMAND_ID: u32 = 12085;
    const DOMAIN: DomainType = DomainType::GroupPoll;
    const PATH: &'static str = "/api/poll/share";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("poll_id", self.poll_id)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// A poll (`poll/create`, `poll/detail`, `board/list` items of type
/// [`BOARD_POLL`](super::BOARD_POLL)).
#[allow(clippy::struct_excessive_bools, reason = "mirrors the wire shape")]
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollDetail {
    #[serde(deserialize_with = "lenient_i64")]
    pub poll_id: i64,
    pub creator: NumStr,
    pub question: String,
    pub options: Vec<PollOption>,
    /// The user voted.
    #[serde(deserialize_with = "lenient_bool")]
    pub joined: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub closed: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub allow_multi_choices: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub allow_add_new_option: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub is_anonymous: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub is_hide_vote_preview: bool,
    #[serde(deserialize_with = "lenient_i64")]
    pub poll_type: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub created_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub updated_time: i64,
    /// ms since the epoch; 0 = no deadline.
    #[serde(deserialize_with = "lenient_i64")]
    pub expired_time: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub num_vote: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct PollDetail { poll_id, joined, closed, allow_multi_choices, allow_add_new_option, is_anonymous, is_hide_vote_preview, poll_type, created_time, updated_time, expired_time, num_vote });

/// One option of a [`PollDetail`].
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollOption {
    #[serde(deserialize_with = "lenient_i64")]
    pub option_id: i64,
    pub content: String,
    #[serde(deserialize_with = "lenient_i64")]
    pub votes: i64,
    /// The user picked it.
    #[serde(deserialize_with = "lenient_bool")]
    pub voted: bool,
    /// Voter uids (empty for anonymous polls).
    pub voters: Vec<NumStr>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct PollOption { option_id, votes, voted });

/// `poll/vote` and `poll/option/add` data: `{options}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollOptionsResp {
    pub options: Vec<PollOption>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct PollOptionsResp {}
);
