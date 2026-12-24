//! Voice messages to text (Zalo AI): `POST {ai_features}/api/aifeatures/voice2text`.
//!
//! **Unverified** (behind `unverified-api`): never captured on the wire. The shapes come from the
//! official Zalo PC bundle: `requestConvert` in `lazy/main-startup.*.js` posts the params
//! `{url}` and reads `req_id` from the answer; the text comes later as a control with
//! `act_type` `voice2text`, `act` `convert_finish`, `data` `{req_id, err, text, has_more, url}`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ApiCall;
use super::types::NumStr;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// Ask for the text of the voice message at `url`.
#[derive(Clone, PartialEq, Eq)]
pub struct VoiceToText {
    pub url: String,
}

zalo_redact::redacted_debug!(
    struct VoiceToText {}
);

/// The answer: the request the later control names.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceToTextTicket {
    pub req_id: NumStr,
}

impl ApiCall for VoiceToText {
    const COMMAND_ID: u32 = 13394;
    const DOMAIN: DomainType = DomainType::AiFeatures;
    const PATH: &'static str = "/api/aifeatures/voice2text";
    const METHOD: Method = Method::Post;
    type Response = VoiceToTextTicket;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("url", self.url.as_str()))
    }
}

/// The `data` of a `convert_finish` control.
#[derive(Clone, PartialEq, Eq)]
pub struct VoiceTextResult {
    pub request_id: String,
    /// 0 is success.
    pub error: i64,
    pub text: String,
    /// The server cut a long message's text short (`has_more`).
    pub truncated: bool,
}

zalo_redact::redacted_debug!(struct VoiceTextResult { error, truncated });

/// Reads a `convert_finish` control's data; `None` without a `req_id` and `err`.
pub fn parse_voice_text_result(data: &Value) -> Option<VoiceTextResult> {
    let request_id = data.get("req_id")?.as_str().filter(|s| !s.is_empty())?;
    Some(VoiceTextResult {
        request_id: request_id.to_owned(),
        error: data.get("err")?.as_i64()?,
        text: data
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        truncated: match data.get("has_more") {
            Some(Value::Bool(more)) => *more,
            Some(v) => v.as_i64().is_some_and(|n| n != 0),
            None => false,
        },
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_finished_conversion_is_read() {
        let r = parse_voice_text_result(&json!({"req_id": "r1", "err": 0, "text": "xin chào"}))
            .expect("result");
        assert_eq!(
            (r.request_id.as_str(), r.error, r.truncated),
            ("r1", 0, false)
        );
        assert_eq!(r.text, "xin chào");
        assert!(parse_voice_text_result(&json!({"err": 0})).is_none());
    }
}
