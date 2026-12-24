//! A person's full-size picture and the account's earlier pictures.
//!
//! Request and answer shapes are from the PC bundle (`getFullAvatar`, `getAvatarHistory`,
//! `reuseAvatar`); none was captured on the wire, hence the `unverified-api` feature.

use serde::Deserialize;
use serde_json::Value;

use super::ApiCall;
use super::types::{IntOrStr, NumStr};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `GET {profile}/api/social/profile/avatar` (11860): `{fid, imei}`.
#[derive(Clone, PartialEq, Eq)]
pub struct GetFullAvatar {
    pub uid: String,
}

zalo_redact::redacted_debug!(
    struct GetFullAvatar {}
);

impl ApiCall for GetFullAvatar {
    const COMMAND_ID: u32 = 11860;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/avatar";
    const METHOD: Method = Method::Get;
    type Response = FullAvatar;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("fid", self.uid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `profile/avatar` data.
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct FullAvatar {
    pub full_avatar: String,
}

zalo_redact::redacted_debug!(
    struct FullAvatar {}
);

/// `GET {profile}/api/social/avatar-list` (12451): one page of the account's earlier pictures.
/// The first page is `{page: 0, albumId: "0"}`; the next ones add one to `page` and send the
/// answer's `albumId` and `nextPhotoId`.
#[derive(Clone, PartialEq, Eq)]
pub struct ListAvatarHistory {
    pub page: u32,
    pub album_id: String,
    pub photo_id: String,
    pub count: u32,
}

zalo_redact::redacted_debug!(struct ListAvatarHistory { page, count });

impl Default for ListAvatarHistory {
    fn default() -> Self {
        Self {
            page: 0,
            album_id: "0".to_owned(),
            photo_id: String::new(),
            count: 50,
        }
    }
}

impl ApiCall for ListAvatarHistory {
    const COMMAND_ID: u32 = 12451;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/avatar-list";
    const METHOD: Method = Method::Get;
    type Response = AvatarHistoryResp;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let params = Params::new()
            .with("page", self.page)
            .with("albumId", self.album_id.as_str())
            .with("count", self.count);
        Some(if self.photo_id.is_empty() {
            params
        } else {
            params.with("photoId", self.photo_id.as_str())
        })
    }
}

/// `avatar-list` data.
#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AvatarHistoryResp {
    pub album_id: NumStr,
    /// A flag: true, 1.
    pub has_more: Value,
    pub next_photo_id: NumStr,
    pub photos: Vec<HistoryPhoto>,
}

zalo_redact::redacted_debug!(
    struct AvatarHistoryResp {}
);

impl AvatarHistoryResp {
    pub fn has_more(&self) -> bool {
        self.has_more.as_bool().unwrap_or(false)
            || serde_json::from_value::<IntOrStr>(self.has_more.clone())
                .ok()
                .and_then(|n| n.as_i64())
                .is_some_and(|n| n != 0)
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HistoryPhoto {
    pub photo_id: NumStr,
    pub thumbnail: String,
    pub url: String,
}

zalo_redact::redacted_debug!(
    struct HistoryPhoto {}
);

/// `GET {profile}/api/social/reuse-avatar` (12453): makes an earlier picture the current one.
/// `isPostSocial` 0: without telling the diary.
#[derive(Clone, PartialEq, Eq)]
pub struct ReuseAvatar {
    pub photo_id: String,
}

zalo_redact::redacted_debug!(
    struct ReuseAvatar {}
);

impl ApiCall for ReuseAvatar {
    const COMMAND_ID: u32 = 12453;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/reuse-avatar";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("photoId", self.photo_id.as_str())
                .with("isPostSocial", 0),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::from_value_lenient;
    use super::super::tests::{GET_Q, expect, typed};
    use super::*;

    #[tokio::test]
    async fn asks_for_the_full_picture() {
        let (r, sent) = typed(
            &GetFullAvatar { uid: "42".into() },
            json!({"full_avatar": "https://a/full.jpg", "bk_full_avatar": "x"}),
        )
        .await;
        expect::<GetFullAvatar>(&sent, GET_Q, &["fid", "imei"]);
        assert_eq!(r.full_avatar, "https://a/full.jpg");
    }

    #[tokio::test]
    async fn pages_the_avatar_history() {
        let (r, sent) = typed(
            &ListAvatarHistory::default(),
            json!({"albumId": 7, "hasMore": 1, "nextPhotoId": "9",
                   "photos": [{"photoId": 11, "thumbnail": "t", "url": "u", "bkUrl": "b"}]}),
        )
        .await;
        expect::<ListAvatarHistory>(&sent, GET_Q, &["page", "albumId", "count"]);
        assert!(r.has_more());
        assert_eq!(r.album_id.as_str(), "7");
        assert_eq!(r.photos[0].photo_id.as_str(), "11");
        let none: AvatarHistoryResp = from_value_lenient(json!({"hasMore": false})).unwrap();
        assert!(!none.has_more() && none.photos.is_empty());

        let next = ListAvatarHistory {
            page: 1,
            album_id: "7".into(),
            photo_id: "9".into(),
            ..ListAvatarHistory::default()
        };
        let (_, sent) = typed(&next, json!({})).await;
        expect::<ListAvatarHistory>(&sent, GET_Q, &["page", "albumId", "count", "photoId"]);
    }

    #[tokio::test]
    async fn reuses_a_picture() {
        let call = ReuseAvatar {
            photo_id: "11".into(),
        };
        let (_, sent) = typed(&call, json!({})).await;
        expect::<ReuseAvatar>(&sent, GET_Q, &["photoId", "isPostSocial"]);
    }
}
