//! Privacy settings (Settings, Privacy in the Zalo PC client).
//!
//! Both calls are on the `auth` domain. They are **unverified**: the shapes come from the PC
//! bundle (`compact-app-pc` module `fBUP`: `getSettings`, `setSettings`; module `uWWm`:
//! `PrivacySettingsConfig`), not from a capture.
//!
//! - `GET {auth}/api/setting/me` (12113), no `params`. The reader (`kCOK`) decrypts `data` and
//!   `privacy_settings` merges it key by key, so `data` is a flat `{key: number}` object.
//! - `GET {auth}/api/setting/update` (12033), `params` = the encrypted JSON of `{key: value}`
//!   (no `imei`). The PC sends one key per call; the answer is not read.
//!
//! Values: switches are `0`/`1`; `view_birthday` 0 hidden, 1 day-month-year, 2 day-month;
//! `receive_message` 1 everyone, 2 friends; `accept_stranger_call` 2 friends, 3 everyone,
//! 4 friends and strangers contacted.

use serde_json::{Map, Value};

use super::ApiCall;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// The setting names the Privacy page reads and writes (`PrivacySettingsConfig.*.keyName`).
pub const PRIVACY_KEYS: [&str; 11] = [
    "show_online_status",
    "view_birthday",
    "display_seen_status",
    "receive_message",
    "accept_stranger_call",
    "add_friend_via_phone",
    "add_friend_via_qr",
    "add_friend_via_group",
    "add_friend_via_contact",
    "display_on_recommend_friend",
    // Not a privacy switch, but read and written the same way (`ArchivedChatStatus`).
    "archived_chat_status",
];

/// `GET {auth}/api/setting/me` (12113).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GetPrivacySettings;

impl ApiCall for GetPrivacySettings {
    const COMMAND_ID: u32 = 12113;
    const DOMAIN: DomainType = DomainType::Auth;
    const PATH: &'static str = "/api/setting/me";
    const METHOD: Method = Method::Get;
    type Response = Map<String, Value>;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        None
    }
}

/// `GET {auth}/api/setting/update` (12033): sets one setting.
#[derive(Clone, PartialEq, Eq)]
pub struct SetPrivacySetting {
    pub key: String,
    pub value: i64,
}

zalo_redact::redacted_debug!(struct SetPrivacySetting { value });

impl ApiCall for SetPrivacySetting {
    const COMMAND_ID: u32 = 12033;
    const DOMAIN: DomainType = DomainType::Auth;
    const PATH: &'static str = "/api/setting/update";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with(self.key.as_str(), self.value))
    }
}

/// The numbers in a `setting/me` answer, for the keys in [`PRIVACY_KEYS`]. Booleans count as
/// 0/1 and numeric strings are read; anything else is skipped.
pub fn privacy_values(data: &Map<String, Value>) -> Vec<(&'static str, i64)> {
    PRIVACY_KEYS
        .iter()
        .filter_map(|key| {
            let n = match data.get(*key)? {
                Value::Number(n) => n.as_i64()?,
                Value::Bool(b) => i64::from(*b),
                Value::String(s) => s.trim().parse().ok()?,
                _ => return None,
            };
            Some((*key, n))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{GET_Q, expect, typed};
    use super::*;

    #[tokio::test]
    async fn reads_the_settings() {
        let (r, sent) = typed(
            &GetPrivacySettings,
            json!({"show_online_status": 1, "view_birthday": 2, "receive_message": "1",
                   "display_seen_status": true, "other": 5, "add_friend_via_qr": null}),
        )
        .await;
        expect::<GetPrivacySettings>(&sent, &["zpw_ver", "zpw_type"], &[]);
        assert!(sent.plain.is_none());
        assert_eq!(
            privacy_values(&r),
            vec![
                ("show_online_status", 1),
                ("view_birthday", 2),
                ("display_seen_status", 1),
                ("receive_message", 1),
            ]
        );
    }

    #[tokio::test]
    async fn writes_one_key() {
        let call = SetPrivacySetting {
            key: "display_seen_status".into(),
            value: 0,
        };
        let (_, sent) = typed(&call, json!({})).await;
        expect::<SetPrivacySetting>(&sent, GET_Q, &["display_seen_status"]);
        assert_eq!(
            sent.plain.unwrap().get("display_seen_status"),
            Some(&json!(0))
        );
    }
}
