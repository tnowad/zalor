//! The pre-login codec: a fresh `zalo_proto::auth::ParamCipher` per request
//! (`docs/re/pc-network.md` §2.3).

use std::fmt::{self, Write as _};
use std::time::{SystemTime, UNIX_EPOCH};

use zalo_proto::auth::ParamCipher;

use super::{CodecError, EncodedParams, RequestCodec};
use crate::http::ClientInfo;

/// Length of a generated `zcid_ext`. The official client uses
/// `Math.random().toString(16)` (6..12 hex characters); ctdozlite sends 10.
pub const ZCID_EXT_LEN: usize = 10;

/// The per-request inputs of [`ParamCodec`]: the clock and the random
/// `zcid_ext`. Swap in a fixed one for deterministic tests.
pub trait ParamEntropy: Send + Sync {
    /// The request time in Unix milliseconds (`Date.now()`).
    fn now_ms(&self) -> u64;
    /// A random lower-case hex string.
    fn zcid_ext(&self) -> Result<String, CodecError>;
}

/// The system clock and the OS random number generator.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemEntropy;

impl ParamEntropy for SystemEntropy {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }

    fn zcid_ext(&self) -> Result<String, CodecError> {
        let mut b = [0u8; ZCID_EXT_LEN / 2];
        getrandom::getrandom(&mut b).map_err(|e| CodecError::Encode(format!("getrandom: {e}")))?;
        Ok(b.iter()
            .fold(String::with_capacity(ZCID_EXT_LEN), |mut s, x| {
                let _ = write!(s, "{x:02x}");
                s
            }))
    }
}

/// `ParamCipher` codec for pre-login calls (`reqqr`, `getLoginInfo`, ...).
///
/// `encode_params` builds a new cipher from `(zpw_type, imei, now_ms,
/// zcid_ext)` and returns `zcid, zcid_ext, enc_ver, params, type,
/// client_version, signkey`. `decode_response` rebuilds that request's key
/// from the `zcid`/`zcid_ext` it sent, as the official `decryptResp` does.
pub struct ParamCodec<E = SystemEntropy> {
    imei: String,
    zpw_type: u32,
    zpw_ver: u32,
    entropy: E,
}

impl<E> fmt::Debug for ParamCodec<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParamCodec")
            .field("zpw_type", &self.zpw_type)
            .field("zpw_ver", &self.zpw_ver)
            .finish_non_exhaustive()
    }
}

impl ParamCodec {
    /// Uses `info`'s imei, `zpw_type` and `zpw_ver` with the system clock and RNG.
    pub fn new(info: &ClientInfo) -> Self {
        Self::with_entropy(info, SystemEntropy)
    }
}

impl<E: ParamEntropy> ParamCodec<E> {
    pub fn with_entropy(info: &ClientInfo, entropy: E) -> Self {
        Self {
            imei: info.imei.clone(),
            zpw_type: info.zpw_type,
            zpw_ver: info.zpw_ver,
            entropy,
        }
    }
}

/// The cipher a request was encoded with, rebuilt from its fields.
fn cipher_for(request: &EncodedParams) -> Result<ParamCipher, CodecError> {
    let (Some(zcid), Some(ext)) = (request.get("zcid"), request.get("zcid_ext")) else {
        return Err(CodecError::Decode(
            "request has no zcid/zcid_ext to derive the key from".into(),
        ));
    };
    ParamCipher::from_parts(zcid.to_owned(), ext.to_owned())
        .map_err(|e| CodecError::Decode(e.to_string()))
}

/// Decrypts the `params` field of a request built by [`ParamCodec`] back to
/// its JSON text (for logging and dry runs; the key is derivable from the
/// public `zcid`/`zcid_ext`).
pub fn decrypt_request_params(request: &EncodedParams) -> Result<String, CodecError> {
    let params = request
        .get("params")
        .ok_or_else(|| CodecError::Decode("request has no params".into()))?;
    cipher_for(request)?
        .decrypt(params)
        .map_err(|e| CodecError::Decode(e.to_string()))
}

impl<E: ParamEntropy> RequestCodec for ParamCodec<E> {
    fn encode_params(&self, api: &str, json: &str) -> Result<EncodedParams, CodecError> {
        let ext = self.entropy.zcid_ext()?;
        let cipher = ParamCipher::new(self.zpw_type, &self.imei, self.entropy.now_ms(), &ext)
            .map_err(|e| CodecError::NotReady(e.to_string()))?;
        let fields = cipher
            .request_params(api, json, self.zpw_type, self.zpw_ver)
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        Ok(EncodedParams::new(fields))
    }

    fn decode_response(&self, request: &EncodedParams, data: &str) -> Result<String, CodecError> {
        cipher_for(request)?
            .decrypt(data)
            .map_err(|e| CodecError::Decode(e.to_string()))
    }
}
