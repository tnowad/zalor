//! Auto-reply rules (`/api/autoreply/*` on the `auto_reply` host).
//!
//! **Unverified**: none of these calls was captured on the wire. The shapes are those of the PC
//! bundle's request layer (`getAutoReplyList`, `createAutoReply`, `updateAutoReply`,
//! `deleteAutoReply`); the answers are read leniently and a change is followed by a new `list`.

use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use super::{ApiCall, NumStr};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `DefaultRecurrence`: every day.
pub const DAILY: &str = "RRULE:FREQ=DAILY;";

/// A rule as `list` answers it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AutoReplyRule {
    pub id: String,
    pub content: String,
    pub enable: bool,
    /// Unix milliseconds; the daily window is their times of day.
    pub start_time: i64,
    pub end_time: i64,
    pub recurrence: Vec<String>,
    /// `ScopeType`: 0 everyone, 1 strangers, 2 only these friends, 3 friends except these.
    pub scope: i64,
    pub uids: Vec<String>,
}

zalo_redact::redacted_debug!(struct AutoReplyRule { enable, start_time, end_time, scope });

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn number(v: &Value) -> i64 {
    match v {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => NumStr::new(s.as_str()).as_i64().unwrap_or(0),
        _ => 0,
    }
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(text).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

/// The rules of a `list` answer (`{item: [...], version}`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoReplyList(pub Vec<AutoReplyRule>);

impl<'de> Deserialize<'de> for AutoReplyList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let items = v["item"].as_array().cloned().unwrap_or_default();
        Ok(Self(
            items
                .iter()
                .map(|r| AutoReplyRule {
                    id: text(&r["id"]),
                    content: text(&r["content"]),
                    enable: r["enable"]
                        .as_bool()
                        .unwrap_or_else(|| number(&r["enable"]) == 1),
                    start_time: number(&r["startTime"]),
                    end_time: number(&r["endTime"]),
                    recurrence: texts(&r["recurrence"]),
                    scope: number(&r["scope"]),
                    uids: texts(&r["uids"]),
                })
                .filter(|r| !r.id.is_empty())
                .collect(),
        ))
    }
}

/// `GET .../api/autoreply/list` (12048): `{version: 0, cliLang}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListAutoReplies;

impl ApiCall for ListAutoReplies {
    const COMMAND_ID: u32 = 12048;
    const DOMAIN: DomainType = DomainType::AutoReply;
    const PATH: &'static str = "/api/autoreply/list";
    const METHOD: Method = Method::Get;
    type Response = AutoReplyList;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("version", 0)
                .with("cliLang", info.language.as_str()),
        )
    }
}

/// `POST .../api/autoreply/create` (12049), or `update` (12050) when the rule has an id:
/// `{cliLang, [id,] enable, content, startTime, endTime, recurrence, scope, uids}`.
fn rule_params(rule: &AutoReplyRule, info: &ClientInfo) -> Params {
    let mut p = Params::new().with("cliLang", info.language.as_str());
    if !rule.id.is_empty() {
        p = p.with("id", id_value(&rule.id));
    }
    p.with("enable", rule.enable)
        .with("content", rule.content.as_str())
        .with("startTime", rule.start_time)
        .with("endTime", rule.end_time)
        .with("recurrence", json!(rule.recurrence))
        .with("scope", rule.scope)
        .with("uids", json!(rule.uids))
}

fn id_value(id: &str) -> Value {
    NumStr::new(id)
        .as_u64()
        .map_or_else(|| json!(id), |n| json!(n))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAutoReply(pub AutoReplyRule);

impl ApiCall for CreateAutoReply {
    const COMMAND_ID: u32 = 12049;
    const DOMAIN: DomainType = DomainType::AutoReply;
    const PATH: &'static str = "/api/autoreply/create";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(rule_params(&self.0, info))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateAutoReply(pub AutoReplyRule);

impl ApiCall for UpdateAutoReply {
    const COMMAND_ID: u32 = 12050;
    const DOMAIN: DomainType = DomainType::AutoReply;
    const PATH: &'static str = "/api/autoreply/update";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(rule_params(&self.0, info))
    }
}

/// `POST .../api/autoreply/delete` (12051): `{cliLang, id}`.
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteAutoReply {
    pub id: String,
}

zalo_redact::redacted_debug!(
    struct DeleteAutoReply {}
);

impl ApiCall for DeleteAutoReply {
    const COMMAND_ID: u32 = 12051;
    const DOMAIN: DomainType = DomainType::AutoReply;
    const PATH: &'static str = "/api/autoreply/delete";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("cliLang", info.language.as_str())
                .with("id", id_value(&self.id)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_read_leniently() {
        let list: AutoReplyList = serde_json::from_value(json!({"version": 1, "item": [
            {"id": 7, "content": "away", "enable": 1, "startTime": "100", "endTime": 200,
             "scope": 2, "uids": [5, "6"], "recurrence": [DAILY]},
            {"content": "no id"}
        ]}))
        .unwrap();
        assert_eq!(list.0.len(), 1);
        let r = &list.0[0];
        assert_eq!((r.id.as_str(), r.enable, r.start_time), ("7", true, 100));
        assert_eq!(r.uids, ["5", "6"]);
    }
}
