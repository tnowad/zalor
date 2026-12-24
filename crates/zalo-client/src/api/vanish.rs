//! Disappearing messages: the per-conversation `ttl` (Zalo PC "Tin nhan tu xoa", the TTL picker).
//!
//! Both calls are on the conversation domain and **unverified**: the shapes come from the PC
//! bundle (`compact-app-pc` `getAutoDeleteConvers` and `updateAutoDeleteConvers`, command ids
//! 12022 and 12023), not from a live capture. The 2026-12-06 web capture only shows
//! `autodelete/getConvers` being called with `{}` (`docs/re/capture-2026-12-06-web-1-ws.md`).
//!
//! - `GET {conversation}/api/conv/autodelete/getConvers`, params `{}`. The answer is
//!   `{convers: [{destId, isGroup, ttl, ...}]}` (the reader maps `destId` and `isGroup` to the
//!   conversation id, `docs/re/web-api-catalog.md`).
//! - `POST {conversation}/api/conv/autodelete/updateConvers`, params
//!   `{threadId, isGroup, ttl, clientLang}` in the **query string** with no body (the bundle
//!   builds the URL with `&params=` and passes `null` as the body). `ttl` is milliseconds, 0 for
//!   off, `isGroup` 0 or 1. An error answer carries `error_code` (276: the peer's app is too old;
//!   277, 278, 279 other refusals) and `error_message`.
//! - Other devices and the other side are told by a `conv_settings` control whose `act` is
//!   `update_ttl` ([`TtlControl`]).

use serde::Deserialize;
use serde_json::Value;

use super::ApiCall;
use super::types::NumStr;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ApiRequest, ClientInfo, Method, Target};

/// `error_code` when the peer has not updated to a version that knows disappearing messages
/// (the bundle's `F`, shown as `STR_VANISH_VER_NOT_SUPPORT` for a person).
pub const ERR_PEER_VERSION: i64 = 276;

/// `GET {conversation}/api/conv/autodelete/getConvers` (12022): every conversation with a ttl.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GetAutoDeleteConvers;

impl ApiCall for GetAutoDeleteConvers {
    const COMMAND_ID: u32 = 12022;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/conv/autodelete/getConvers";
    const METHOD: Method = Method::Get;
    type Response = AutoDeleteConvers;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new())
    }
}

/// The answer of [`GetAutoDeleteConvers`]. An answer of another shape is an error, never an
/// empty list: the shape is **unverified**, and "no chat has a time" must not be read into it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct AutoDeleteConvers {
    pub convers: Vec<AutoDeleteConv>,
}

/// One conversation of the answer: `dest_id` is the bare user or group id.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoDeleteConv {
    pub dest_id: NumStr,
    #[serde(default, deserialize_with = "flag")]
    pub is_group: bool,
    pub ttl: i64,
}

fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::String(s) => s == "1" || s == "true",
        _ => false,
    })
}

/// `POST {conversation}/api/conv/autodelete/updateConvers` (12023): sets the ttl of one
/// conversation. `thread_id` is the bare user or group id (the bundle strips the group prefix).
#[derive(Clone, PartialEq, Eq)]
pub struct UpdateAutoDeleteConvers {
    pub thread_id: String,
    pub group: bool,
    /// Milliseconds; 0 turns it off.
    pub ttl_ms: i64,
}

zalo_redact::redacted_debug!(struct UpdateAutoDeleteConvers { group, ttl_ms });

impl ApiCall for UpdateAutoDeleteConvers {
    const COMMAND_ID: u32 = 12023;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/conv/autodelete/updateConvers";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("threadId", self.thread_id.as_str())
                .with("isGroup", i64::from(self.group))
                .with("ttl", self.ttl_ms)
                .with("clientLang", info.language.as_str()),
        )
    }

    fn request(&self, info: &ClientInfo) -> ApiRequest {
        let mut req = ApiRequest::new(
            Self::METHOD,
            Target::Domain(Self::DOMAIN, Self::PATH.to_owned()),
        )
        .post_with_query_params();
        req.params = self.params(info);
        req
    }
}

/// A send call with the conversation's disappearing-message time: every send in the bundle ends
/// its params with `ttl` (`buildParams`, `iiq4.f`: `ttl = opts.ttl ?? 0`), and the PC fills it
/// with the conversation's setting. The wrapped call keeps its own key order; its `ttl` is
/// replaced in place (so a call without one is unchanged), and `0` changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithTtl<C>(pub C, pub i64);

impl<C: ApiCall> ApiCall for WithTtl<C> {
    const COMMAND_ID: u32 = C::COMMAND_ID;
    const DOMAIN: DomainType = C::DOMAIN;
    const PATH: &'static str = C::PATH;
    const METHOD: Method = C::METHOD;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = C::EXTRA_QUERY;
    type Response = C::Response;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let mut params = self.0.params(info)?;
        if self.1 > 0 {
            params.set("ttl", self.1);
        }
        Some(params)
    }

    fn request(&self, info: &ClientInfo) -> ApiRequest {
        let mut req = self.0.request(info);
        req.params = self.params(info);
        req
    }
}

/// The data of a `conv_settings` control with `act` `update_ttl` (the bundle's `wt`, `Mt`, `Lt`).
#[derive(Clone, PartialEq, Eq)]
pub struct TtlControl {
    /// The bare user or group id.
    pub thread_id: String,
    pub group: bool,
    /// Milliseconds; 0 when it was turned off.
    pub ttl_ms: i64,
    /// Who changed it (`fromId`).
    pub from_id: String,
    /// Milliseconds (`ts`).
    pub ts: Option<i64>,
    /// `subAct`: 1 community unsupported, 2 zBusiness plan ended, 3 group owner changed.
    pub sub_act: i64,
    /// `isMsgInfo` (default 1): whether the conversation gets a line for it.
    pub show_line: bool,
}

zalo_redact::redacted_debug!(struct TtlControl { group, ttl_ms, ts, sub_act, show_line });

/// Reads the `data` of an `update_ttl` control.
pub fn parse_ttl_control(data: &Value) -> Option<TtlControl> {
    let text = |k: &str| match data.get(k)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let int = |k: &str| match data.get(k)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    };
    Some(TtlControl {
        thread_id: text("threadId")?,
        group: int("isGroup").unwrap_or(0) != 0,
        ttl_ms: int("ttl").unwrap_or(0).max(0),
        from_id: text("fromId").unwrap_or_default(),
        ts: int("ts"),
        sub_act: int("subAct").unwrap_or(0),
        show_line: int("isMsgInfo").unwrap_or(1) != 0,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_update_params_follow_the_bundle() {
        let info = ClientInfo::new("imei", "host");
        let call = UpdateAutoDeleteConvers {
            thread_id: "99".into(),
            group: true,
            ttl_ms: 86_400_000,
        };
        let req = call.request(&info);
        assert!(req.post_query);
        assert_eq!(
            req.params.unwrap().to_json(),
            format!(
                r#"{{"threadId":"99","isGroup":1,"ttl":86400000,"clientLang":"{}"}}"#,
                info.language
            )
        );
    }

    #[test]
    fn a_send_gets_the_conversations_ttl_in_place() {
        use crate::api::unverified::SendText;
        let info = ClientInfo::new("imei", "host");
        let plain = SendText::new("5", "hi");
        let timed = WithTtl(plain.clone(), 3_600_000).params(&info).unwrap();
        let base = plain.params(&info).unwrap();
        assert_eq!(timed.get("ttl"), Some(&serde_json::json!(3_600_000)));
        assert_eq!(base.get("ttl"), Some(&serde_json::json!(0)));
        assert_eq!(
            timed.keys().collect::<Vec<_>>(),
            base.keys().collect::<Vec<_>>()
        );
        // No ttl: the call is untouched.
        let none = WithTtl(plain.clone(), 0).params(&info).unwrap();
        assert_eq!(none.to_json(), base.to_json());
        // The request keeps the wrapped call's target.
        assert_eq!(
            WithTtl(plain.clone(), 5).request(&info).method,
            Method::Post
        );
    }

    #[test]
    fn the_list_reads_numbers_strings_and_booleans() {
        let data: AutoDeleteConvers = serde_json::from_value(json!({
            "convers": [
                {"destId": "5", "isGroup": 0, "ttl": 3_600_000},
                {"destId": 7, "isGroup": true, "ttl": 0},
                {"destId": "8", "isGroup": "1", "ttl": 604_800_000}
            ]
        }))
        .unwrap();
        let got: Vec<_> = data
            .convers
            .iter()
            .map(|c| (c.dest_id.to_string(), c.is_group, c.ttl))
            .collect();
        assert_eq!(
            got,
            [
                ("5".to_owned(), false, 3_600_000),
                ("7".to_owned(), true, 0),
                ("8".to_owned(), true, 604_800_000)
            ]
        );
    }

    #[test]
    fn a_control_is_read_with_its_defaults() {
        let c = parse_ttl_control(&json!({
            "threadId": "12", "isGroup": 1, "ttl": "86400000", "fromId": 3, "ts": "1700000000000"
        }))
        .unwrap();
        assert_eq!(
            c,
            TtlControl {
                thread_id: "12".into(),
                group: true,
                ttl_ms: 86_400_000,
                from_id: "3".into(),
                ts: Some(1_700_000_000_000),
                sub_act: 0,
                show_line: true,
            }
        );
        assert!(parse_ttl_control(&json!({"ttl": 1})).is_none());
        let off = parse_ttl_control(&json!({"threadId": "1", "isMsgInfo": 0})).unwrap();
        assert_eq!((off.ttl_ms, off.show_line), (0, false));
    }
}
