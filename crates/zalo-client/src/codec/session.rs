//! The post-login codec: `zalo_proto::SessionCipher` keyed by `zpw_enk`
//! (`docs/re/pc-network.md` §2.2).

use zalo_proto::SessionCipher;

use super::{CodecError, EncodedParams, RequestCodec};
use crate::session::Session;

/// `params = base64(AES-CBC(zpw_enk, iv0, json))`; responses decrypt with
/// the same key. The `Debug` output shows the key length only.
#[derive(Debug, Clone)]
pub struct SessionCodec {
    cipher: SessionCipher,
}

impl SessionCodec {
    /// From the base64 `zpw_enk` of `getLoginInfo`.
    pub fn from_enk(zpw_enk: &str) -> Result<Self, CodecError> {
        SessionCipher::from_enk(zpw_enk)
            .map(|cipher| Self { cipher })
            .map_err(|e| CodecError::NotReady(format!("bad zpw_enk: {e}")))
    }

    pub fn from_session(session: &Session) -> Result<Self, CodecError> {
        Self::from_enk(&session.zpw_enk)
    }

    pub fn cipher(&self) -> &SessionCipher {
        &self.cipher
    }
}

impl RequestCodec for SessionCodec {
    fn encode_params(&self, _: &str, json: &str) -> Result<EncodedParams, CodecError> {
        Ok(EncodedParams::new(vec![(
            "params".into(),
            self.cipher.encrypt(json),
        )]))
    }

    fn decode_response(&self, _: &EncodedParams, data: &str) -> Result<String, CodecError> {
        self.cipher
            .decrypt(data)
            .map_err(|e| CodecError::Decode(e.to_string()))
    }
}
