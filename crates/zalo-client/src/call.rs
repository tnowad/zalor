//! Call signalling over HTTP (`docs/re/calls.md` §2.1).
//!
//! Every `/api/voicecall/*` request is a session-encrypted GET on the
//! `voice_call` domain. Its plaintext `params` is built by the call engine
//! (`zalo_call::signal::OutgoingSignal::http_params`) in the bundle's key
//! order, so this helper takes that JSON text as is and only encrypts it.
//! This crate does not depend on `zalo-call`; the caller passes the API id
//! (`SignalCommand::api_id`, 11300-11311 / 12006 / 12064).

use serde_json::Value;

use crate::codec::{CodecError, EncodedParams, Params, RequestCodec};
use crate::endpoints;
use crate::error::{Error, Result};
use crate::hosts::DomainType;
use crate::http::{ApiClient, ApiRequest, Transport};

/// Encrypts a fixed JSON text instead of the (empty) params it is handed, so
/// the engine's key order reaches the wire untouched.
struct RawParams<'a> {
    inner: &'a dyn RequestCodec,
    json: &'a str,
}

impl RequestCodec for RawParams<'_> {
    fn encode_params(
        &self,
        api: &str,
        _json: &str,
    ) -> std::result::Result<EncodedParams, CodecError> {
        self.inner.encode_params(api, self.json)
    }

    fn decode_response(
        &self,
        request: &EncodedParams,
        data: &str,
    ) -> std::result::Result<String, CodecError> {
        self.inner.decode_response(request, data)
    }
}

/// The request for voice-call API `api_id`, or `None` when the id is not a
/// `voice_call` endpoint.
pub fn voice_call_request(api_id: u32) -> Option<ApiRequest> {
    let e = endpoints::by_command(api_id).filter(|e| e.domain == DomainType::VoiceCall)?;
    Some(ApiRequest::get(e.domain, e.path).params(Params::new()))
}

/// Sends one call signal: `GET {voice_call}{path}?zpw_ver&zpw_type&params=<enc(params_json)>`,
/// and returns the decrypted `data` of the answer (for `CallEngine::on_response`).
pub async fn send_voice_call_signal<T: Transport>(
    api: &ApiClient<T>,
    codec: &dyn RequestCodec,
    api_id: u32,
    params_json: &str,
) -> Result<Value> {
    let req = voice_call_request(api_id)
        .ok_or_else(|| Error::Url(format!("{api_id} is not a voice_call endpoint")))?;
    let codec = RawParams {
        inner: codec,
        json: params_json,
    };
    api.call(&req, &codec).await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::HostMap;
    use crate::http::ClientInfo;
    use crate::testing::{FakeSession, ScriptedTransport};

    #[tokio::test]
    async fn signal_keeps_the_engine_key_order_and_decodes_data() {
        let t = ScriptedTransport::new();
        let inner = r#"{"error_code":0,"error_message":"","data":{"status":0,"sessId":"s"}}"#;
        t.push_ok(
            "https://v.call/api/voicecall/requestcall",
            200,
            &json!({"error_code": 0, "data": format!("s:{inner}")}).to_string(),
        );
        let hosts = HostMap::from_login(&json!({
            "zpw_service_map_v3": { "voice_call": ["https://v.call"] }
        }));
        let api = ApiClient::new(t, ClientInfo::new("imei-1", "box"), hosts);
        let params = r#"{"calleeId":"42","callId":1000000001,"codec":"[]\n","typeRequest":1,"imei":"imei-1"}"#;
        let data = send_voice_call_signal(&api, &FakeSession, 11300, params)
            .await
            .unwrap();
        assert_eq!(data, json!({"status": 0, "sessId": "s"}));
        let sent = api.transport().requests();
        assert_eq!(sent.len(), 1);
        let q: Vec<(String, String)> = sent[0].url.query_pairs().into_owned().collect();
        let p = q.iter().find(|(k, _)| k == "params").unwrap();
        assert_eq!(p.1, format!("s:{params}"));
    }

    #[test]
    fn only_voice_call_ids() {
        assert!(voice_call_request(11300).is_some());
        assert!(voice_call_request(12006).is_some());
        assert!(voice_call_request(12064).is_some());
        assert!(voice_call_request(1).is_none());
    }
}
