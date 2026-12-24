//! Reporting a message: the PC's newer report form (`docs/re/message-actions.md` section 14).
//!
//! `POST {profile}/api/report/abuse-v2` (15295), a multipart body whose one field `params` is
//! the URL-encoded AES of `{idTo, objId, reason, content, msgList}` (PC `submitReport`).
//! **Not captured.**

use serde_json::json;

use crate::codec::{CodecError, Params, RequestCodec};
use crate::hosts::DomainType;
use crate::http::{ApiRequest, Multipart, Part};

/// A report about a person with one of their messages attached.
#[derive(Clone, PartialEq, Eq)]
pub struct ReportMessage {
    /// The reported person's id.
    pub to_id: String,
    /// The reason's code, as [`super::row_actions::REPORT_OTHER`] and friends.
    pub reason: i64,
    /// The reporter's description; may be empty.
    pub content: String,
    /// `gmi`: the message's server id.
    pub msg_id: String,
    /// `msg`: its text, or the address of its picture, video or voice.
    pub message: String,
}

zalo_redact::redacted_debug!(struct ReportMessage { reason });

impl ReportMessage {
    /// The plaintext params; `msgList` is a JSON string inside them.
    pub fn params(&self) -> Params {
        let list = json!([{"gmi": self.msg_id, "msg": self.message}]).to_string();
        Params::new()
            .with("idTo", self.to_id.as_str())
            .with("objId", "person.profile")
            .with("reason", self.reason.to_string())
            .with("content", self.content.as_str())
            .with("msgList", list)
    }

    /// The request, with the params encrypted into the body.
    pub fn request(&self, codec: &dyn RequestCodec) -> Result<ApiRequest, CodecError> {
        self.request_with(codec, Multipart::new())
    }

    fn request_with(
        &self,
        codec: &dyn RequestCodec,
        body: Multipart,
    ) -> Result<ApiRequest, CodecError> {
        let encoded = codec.encode_params("", &self.params().to_json())?;
        let value: String = url::form_urlencoded::byte_serialize(
            encoded.get("params").unwrap_or_default().as_bytes(),
        )
        .collect();
        Ok(
            ApiRequest::post(DomainType::Profile, "/api/report/abuse-v2")
                .multipart(body.part(Part::text("params", value))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::EncodedParams;

    /// Stands in for the session cipher.
    struct Marked;

    impl RequestCodec for Marked {
        fn encode_params(&self, _: &str, _: &str) -> Result<EncodedParams, CodecError> {
            Ok(EncodedParams::new(vec![("params".into(), "a+b/c=".into())]))
        }

        fn decode_response(&self, _: &EncodedParams, data: &str) -> Result<String, CodecError> {
            Ok(data.to_owned())
        }
    }

    fn report() -> ReportMessage {
        ReportMessage {
            to_id: "42".into(),
            reason: 2,
            content: String::new(),
            msg_id: "900".into(),
            message: "spam".into(),
        }
    }

    #[test]
    fn the_params_follow_submit_report() {
        assert_eq!(
            report().params().to_json(),
            r#"{"idTo":"42","objId":"person.profile","reason":"2","content":"","msgList":"[{\"gmi\":\"900\",\"msg\":\"spam\"}]"}"#
        );
    }

    #[test]
    fn the_body_is_one_url_encoded_params_field() {
        let r = report()
            .request_with(&Marked, Multipart::with_boundary("B"))
            .unwrap();
        assert!(r.params.is_none());
        let body = r.multipart.expect("multipart");
        assert_eq!(body.parts.len(), 1);
        assert_eq!(body.parts[0].name, "params");
        assert_eq!(&*body.parts[0].data, b"a%2Bb%2Fc%3D");
    }
}
