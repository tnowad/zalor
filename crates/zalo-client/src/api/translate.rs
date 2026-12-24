//! Zalo AI translation of one message (PC: `translate/v1/manual`, 13397). **Unverified**: the
//! shapes are those of the PC bundle's `ai-translation` module, not of a capture.

use serde::Deserialize;
use serde_json::json;

use super::ApiCall;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// The answer: `{reqId, text, metadata}`.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Translated {
    pub text: String,
}

zalo_redact::redacted_debug!(
    struct Translated {}
);

/// `POST {ai_features}/api/aifeatures/translate/v1/manual`. `type` is 0 for a person, 1 for a
/// group. Mentions and links are sent as plain text (no `immutableItems`).
#[derive(Clone, PartialEq, Eq)]
pub struct TranslateMessage {
    pub req_id: u64,
    pub thread_id: String,
    pub group: bool,
    pub source: String,
    pub target: String,
    pub text: String,
}

zalo_redact::redacted_debug!(struct TranslateMessage { req_id, group });

impl ApiCall for TranslateMessage {
    const COMMAND_ID: u32 = 13397;
    const DOMAIN: DomainType = DomainType::AiFeatures;
    const PATH: &'static str = "/api/aifeatures/translate/v1/manual";
    const METHOD: Method = Method::Post;
    type Response = Translated;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("reqId", format!("pcw_{}", self.req_id))
                .with("threadId", self.thread_id.as_str())
                .with("type", i64::from(self.group))
                .with("srcLang", self.source.as_str())
                .with("desLang", self.target.as_str())
                .with(
                    "msg",
                    json!({"text": self.text, "metadata": {"immutableItems": []}}),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::typed;
    use super::*;

    #[tokio::test]
    async fn sends_the_text_and_reads_the_translation() {
        let call = TranslateMessage {
            req_id: 3,
            thread_id: "42".into(),
            group: true,
            source: "en".into(),
            target: "vi".into(),
            text: "hello".into(),
        };
        let (r, sent) = typed(&call, json!({"reqId": "pcw_3", "text": "xin chào"})).await;
        assert_eq!(r.text, "xin chào");
        let plain = sent.plain.unwrap();
        assert_eq!(plain.get("type"), Some(&json!(1)));
        assert_eq!(plain.get("reqId"), Some(&json!("pcw_3")));
        assert_eq!(plain.get("desLang"), Some(&json!("vi")));
    }
}
