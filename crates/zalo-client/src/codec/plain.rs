//! The signed-plain codec: plaintext fields plus `signkey`
//! (`getServerInfo`, and login calls after error 19000).

use zalo_proto::auth::signkey;

use super::{CodecError, EncodedParams, RequestCodec, json_object_fields};

/// Sends the JSON object's fields as strings (see [`json_object_fields`])
/// followed by `signkey = md5("zsecure" + api + values sorted by key)`.
///
/// Every field of the object is signed, so the caller puts `type` and
/// `client_version` into the object itself (as [`crate::login::qr`] does).
/// Responses of these calls carry a plain `data` object, so `decode_response`
/// is the identity.
#[derive(Debug, Clone, Copy, Default)]
pub struct SignedPlainCodec;

impl RequestCodec for SignedPlainCodec {
    fn encode_params(&self, api: &str, json: &str) -> Result<EncodedParams, CodecError> {
        let mut fields = json_object_fields(json)?;
        let sig = signkey(api, fields.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        fields.push(("signkey".into(), sig));
        Ok(EncodedParams::new(fields))
    }

    fn decode_response(&self, _: &EncodedParams, data: &str) -> Result<String, CodecError> {
        Ok(data.to_owned())
    }
}
