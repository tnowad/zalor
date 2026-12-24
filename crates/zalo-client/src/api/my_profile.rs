//! Editing the account's own profile and its online mode (`docs/re/my-profile.md`).
//!
//! Every shape is from the PC bundle (`compact-app-pc` `updateProfileMe`, `updateUserMode`,
//! `updateProfileAvatar`, `updateStatus`); none was captured on the wire, hence the
//! `unverified-api` feature.

use std::time::Duration;

use serde_json::Value;

use super::ApiCall;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ApiRequest, ClientInfo, Method, Multipart, Part};

/// The picture side the server keeps (`updateMyAvatar(160, ...)`).
pub const AVATAR_SIZE: u32 = 160;

/// `POST {profile}/api/social/profile/update` (12075): name, gender and birthday.
///
/// `gender` is 0 (male) or 1 (female); `dob` is `YYYY-MM-DD`.
#[derive(Clone, PartialEq, Eq)]
pub struct UpdateProfile {
    pub name: String,
    pub gender: i64,
    pub dob: String,
}

zalo_redact::redacted_debug!(struct UpdateProfile { gender });

impl ApiCall for UpdateProfile {
    const COMMAND_ID: u32 = 12075;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/update";
    const METHOD: Method = Method::Post;
    type Response = Value;

    /// `{name, gender, dob, language}`: the caller's object, then the language the bundle adds.
    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("name", self.name.as_str())
                .with("gender", self.gender)
                .with("dob", self.dob.as_str())
                .with("language", info.language.as_str()),
        )
    }
}

/// `GET {profile}/api/social/profile/mode` (11865): the online mode (`UserMode` in
/// `zalor-model`: 0 available, 1 away, 2 busy, 3 invisible).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetUserMode {
    pub mode: i64,
}

impl ApiCall for SetUserMode {
    const COMMAND_ID: u32 = 11865;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/mode";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("mode", self.mode))
    }
}

/// `POST {profile}/api/social/profile/status` (11291): the status line. The PC client has the
/// call but no screen that uses it.
#[derive(Clone, PartialEq, Eq)]
pub struct SetStatus {
    pub status: String,
}

zalo_redact::redacted_debug!(
    struct SetStatus {}
);

impl ApiCall for SetStatus {
    const COMMAND_ID: u32 = 11291;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/profile/status";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("status", self.status.as_str()))
    }
}

/// `POST {file}/api/profile/upavatar` (11819): the account's picture as multipart
/// `fileContent`, 60 s timeout.
#[derive(Clone, PartialEq, Eq)]
pub struct UploadAvatar {
    /// `Date.now()` in the bundle.
    pub client_id: i64,
    /// Size of the picture the user chose.
    pub origin: (u32, u32),
    /// Size of the uploaded picture.
    pub processed: (u32, u32),
    /// JPEG bytes.
    pub jpeg: Vec<u8>,
}

zalo_redact::redacted_debug!(struct UploadAvatar { client_id });

impl UploadAvatar {
    /// The `metaData` string: `{"origin":{width,height},"processed":{width,height,size}}`.
    pub fn meta_data(&self) -> String {
        serde_json::json!({
            "origin": {"width": self.origin.0, "height": self.origin.1},
            "processed": {
                "width": self.processed.0,
                "height": self.processed.1,
                "size": self.jpeg.len(),
            },
        })
        .to_string()
    }

    pub fn params(&self, info: &ClientInfo) -> Params {
        Params::new()
            .with("avatarSize", AVATAR_SIZE)
            .with("clientId", self.client_id)
            .with("language", info.language.as_str())
            .with("metaData", self.meta_data())
    }

    /// The request (send it with `ApiClient::call`).
    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        ApiRequest::post(DomainType::File, "/api/profile/upavatar")
            .params(self.params(info))
            .multipart(Multipart::new().part(Part::file(
                "fileContent",
                "avatar.jpg",
                "image/jpeg",
                self.jpeg.clone(),
            )))
            .timeout(Duration::from_mins(1))
    }
}

/// Server error codes the PC client maps in the profile editor (`kEG/` in the bundle).
pub mod codes {
    /// `INVALID_ZALO_NAME`: the display name is refused.
    pub const INVALID_NAME: i64 = 18035;
    /// `INVALID_PARAM`.
    pub const INVALID_PARAM: i64 = 18025;
    /// `INVALID_DOB`.
    pub const INVALID_DOB: i64 = 18075;
    /// `AVA_SIZE_TOO_SMALL`.
    pub const AVATAR_SIZE_TOO_SMALL: i64 = 207;
    /// `AVA_DIMENSION_TOO_SMALL`.
    pub const AVATAR_DIMENSION_TOO_SMALL: i64 = 208;
}

#[cfg(test)]
mod tests;
