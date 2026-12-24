//! Auto reply rules (the PC's zBusiness "Auto reply"; `fBUP` `getAutoReplyList`,
//! `createAutoReply`, `updateAutoReply`, `deleteAutoReply`). All **unverified**: shapes from the
//! PC bundle, not from a capture. All on the `auto_reply` domain with the encrypted `params`;
//! the list is a GET, the changes are POSTs carrying `params` in the query like the PC.

use serde::Deserialize;
use serde_json::{Value, json};

use super::{ApiCall, NumStr};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// A rule on the wire.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WireAutoReply {
    pub id: NumStr,
    pub enable: bool,
    pub content: String,
    pub start_time: i64,
    pub end_time: i64,
    pub recurrence: Option<Vec<String>>,
    pub scope: i64,
    pub uids: Option<Vec<NumStr>>,
}

/// The list answer: `{item: [rule], version}`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AutoReplyList {
    pub item: Vec<WireAutoReply>,
}

/// The fields a create or update sends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoReplyFields {
    pub enable: bool,
    pub content: String,
    pub start_time: i64,
    pub end_time: i64,
    pub recurrence: Vec<String>,
    pub scope: i64,
    pub uids: Vec<String>,
}

impl AutoReplyFields {
    fn add(&self, params: Params) -> Params {
        let recurrence = if self.recurrence.is_empty() {
            vec!["RRULE:FREQ=DAILY;".to_owned()]
        } else {
            self.recurrence.clone()
        };
        params
            .with("enable", self.enable)
            .with("content", self.content.as_str())
            .with("startTime", self.start_time)
            .with("endTime", self.end_time)
            .with("recurrence", json!(recurrence))
            .with("scope", self.scope)
            .with("uids", json!(self.uids))
    }
}

fn id_value(id: &str) -> Value {
    NumStr::new(id)
        .as_u64()
        .map_or_else(|| json!(id), |n| json!(n))
}

/// `GET {auto_reply}/api/autoreply/list` (12048): `{version: 0, cliLang}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListAutoReplies {
    pub lang: String,
}

impl ApiCall for ListAutoReplies {
    const COMMAND_ID: u32 = 12048;
    const DOMAIN: DomainType = DomainType::AutoReply;
    const PATH: &'static str = "/api/autoreply/list";
    const METHOD: Method = Method::Get;
    type Response = AutoReplyList;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("version", 0)
                .with("cliLang", self.lang.as_str()),
        )
    }
}

/// `POST .../api/autoreply/create` (12049).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAutoReply {
    pub lang: String,
    pub fields: AutoReplyFields,
}

impl ApiCall for CreateAutoReply {
    const COMMAND_ID: u32 = 12049;
    const DOMAIN: DomainType = DomainType::AutoReply;
    const PATH: &'static str = "/api/autoreply/create";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            self.fields
                .add(Params::new().with("cliLang", self.lang.as_str())),
        )
    }
}

/// `POST .../api/autoreply/update` (12050).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateAutoReply {
    pub lang: String,
    pub id: String,
    pub fields: AutoReplyFields,
}

impl ApiCall for UpdateAutoReply {
    const COMMAND_ID: u32 = 12050;
    const DOMAIN: DomainType = DomainType::AutoReply;
    const PATH: &'static str = "/api/autoreply/update";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            self.fields.add(
                Params::new()
                    .with("cliLang", self.lang.as_str())
                    .with("id", id_value(&self.id)),
            ),
        )
    }
}

/// `POST .../api/autoreply/delete` (12051).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteAutoReply {
    pub lang: String,
    pub id: String,
}

impl ApiCall for DeleteAutoReply {
    const COMMAND_ID: u32 = 12051;
    const DOMAIN: DomainType = DomainType::AutoReply;
    const PATH: &'static str = "/api/autoreply/delete";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("cliLang", self.lang.as_str())
                .with("id", id_value(&self.id)),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::typed;
    use super::*;

    #[tokio::test]
    async fn reads_the_rules() {
        let (r, sent) = typed(
            &ListAutoReplies { lang: "vi".into() },
            json!({"item": [{"id": 7, "enable": true, "content": "away", "startTime": 0,
                             "endTime": 0, "scope": 1, "uids": null}], "version": 3}),
        )
        .await;
        assert!(sent.plain.is_some());
        assert_eq!(r.item[0].id.as_str(), "7");
        assert_eq!(r.item[0].scope, 1);
    }

    #[tokio::test]
    async fn update_sends_the_whole_rule() {
        let call = UpdateAutoReply {
            lang: "en".into(),
            id: "7".into(),
            fields: AutoReplyFields {
                content: "away".into(),
                enable: true,
                ..AutoReplyFields::default()
            },
        };
        let (_, sent) = typed(&call, json!({})).await;
        let plain = sent.plain.unwrap();
        assert_eq!(plain.get("id"), Some(&json!(7)));
        assert_eq!(plain.get("enable"), Some(&json!(true)));
        assert_eq!(plain.get("recurrence"), Some(&json!(["RRULE:FREQ=DAILY;"])));
        assert_eq!(plain.get("uids"), Some(&json!([])));
    }
}
