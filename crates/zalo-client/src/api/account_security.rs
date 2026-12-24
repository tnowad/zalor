//! Account security: the login password and two-step verification.
//!
//! **Unverified**: the shapes are read from the Zalo PC bundle (`getSignKey("password", o)`,
//! `updatePassword`, `checkHasPassword`, `updateTFASettings`, `turnOn` / `turnOff`), never seen
//! on the wire.
//!
//! - `GET {auth}/api/update/checkHasPassword?type&client_version&signkey` → `{has_password: 0|1}`.
//! - `GET {auth}/api/update/password?type&client_version&imei&computer_name&curpassw&newpassw&
//!   re_newpassw&language&signkey`: a signed plain query (no `zpw_ver`). The passwords are each
//!   encrypted with the session key; `curpassw` is empty for an account without a password.
//! - `GET {auth}/api/update/setting/2FA` with the usual `params` `{updateType: 1 on | 2 off,
//!   submitOTP: 0|1, otp, imei}`. Error [`OTP_REQUIRED`] means a code was sent to the phone.

use serde_json::Value;
use zalo_proto::auth::signkey;

use super::ApiCall;
use crate::codec::Params;
use crate::codec::{CodecError, RequestCodec};
use crate::hosts::DomainType;
use crate::http::{ApiRequest, ClientInfo, Method};

/// "A code is needed": the server sent one to the account's phone.
pub const OTP_REQUIRED: i64 = 18076;
/// The code was wrong.
pub const OTP_INVALID: i64 = 18015;

/// Turns two-step verification on or off, first without a code, then with the one sent.
#[derive(Clone, PartialEq, Eq)]
pub struct SetTwoFactor {
    pub on: bool,
    pub otp: Option<String>,
}

impl ApiCall for SetTwoFactor {
    const COMMAND_ID: u32 = 12066;
    const DOMAIN: DomainType = DomainType::Auth;
    const PATH: &'static str = "/api/update/setting/2FA";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let mut p = Params::new()
            .with("updateType", if self.on { 1 } else { 2 })
            .with("submitOTP", i64::from(self.otp.is_some()));
        if let Some(otp) = &self.otp {
            p = p.with("otp", otp.as_str());
        }
        Some(p.with("imei", info.imei.as_str()))
    }
}

/// A signed plain GET on the auth domain: `fields`, then `signkey` over them.
fn signed_get(path: &str, api: &str, fields: Vec<(&'static str, String)>) -> ApiRequest {
    let sig = signkey(api, fields.iter().map(|(k, v)| (*k, v.as_str())));
    let mut request = ApiRequest::get(DomainType::Auth, path).without_common_query();
    for (k, v) in fields {
        request = request.query(k, v);
    }
    request.query("signkey", sig)
}

/// Whether the account has a login password.
pub fn has_password_request(info: &ClientInfo) -> ApiRequest {
    signed_get(
        "/api/update/checkHasPassword",
        "checkhaspassword",
        vec![
            ("type", info.zpw_type.to_string()),
            ("client_version", info.zpw_ver.to_string()),
        ],
    )
}

/// The `has_password` of a [`has_password_request`] answer.
pub fn has_password(data: &Value) -> Option<bool> {
    let v = data.get("has_password")?;
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .map(|n| n == 1)
}

/// Sets the login password to `new`; `old` is empty when the account has none.
pub fn change_password_request(
    info: &ClientInfo,
    codec: &dyn RequestCodec,
    old: &str,
    new: &str,
) -> Result<ApiRequest, CodecError> {
    // The session cipher, applied to the bare password (PC `encodeAES`).
    let encrypt = |plain: &str| -> Result<String, CodecError> {
        if plain.is_empty() {
            return Ok(String::new());
        }
        let encoded = codec.encode_params("", plain)?;
        Ok(encoded.get("params").unwrap_or_default().to_owned())
    };
    let new = encrypt(new)?;
    Ok(signed_get(
        "/api/update/password",
        "password",
        vec![
            ("type", info.zpw_type.to_string()),
            ("client_version", info.zpw_ver.to_string()),
            ("imei", info.imei.clone()),
            ("computer_name", info.computer_name.clone()),
            ("curpassw", encrypt(old)?),
            ("newpassw", new.clone()),
            // Encrypted the same way, with a fixed IV: equal to `newpassw`.
            ("re_newpassw", new),
            ("language", info.language.clone()),
        ],
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::FakeSession;

    fn info() -> ClientInfo {
        ClientInfo {
            zpw_ver: 700,
            zpw_type: 30,
            imei: "imei-1".into(),
            computer_name: "box".into(),
            language: "vi".into(),
        }
    }

    #[test]
    fn two_factor_params_are_in_the_pc_order() {
        let call = SetTwoFactor {
            on: true,
            otp: None,
        };
        assert_eq!(
            call.params(&info()).unwrap().to_json(),
            r#"{"updateType":1,"submitOTP":0,"imei":"imei-1"}"#
        );
        let call = SetTwoFactor {
            on: false,
            otp: Some("123456".into()),
        };
        assert_eq!(
            call.params(&info()).unwrap().to_json(),
            r#"{"updateType":2,"submitOTP":1,"otp":"123456","imei":"imei-1"}"#
        );
    }

    #[test]
    fn the_password_change_is_a_signed_query_with_encrypted_passwords() {
        let r = change_password_request(&info(), &FakeSession, "old", "new").unwrap();
        let get = |k: &str| {
            r.query
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("curpassw"), Some("s:old"));
        assert_eq!(get("newpassw"), Some("s:new"));
        assert_eq!(get("re_newpassw"), Some("s:new"));
        assert_eq!(get("type"), Some("30"));
        assert!(get("signkey").is_some() && r.params.is_none());
        let none = change_password_request(&info(), &FakeSession, "", "new").unwrap();
        assert!(none.query.contains(&("curpassw".into(), String::new())));
        assert_eq!(has_password(&json!({"has_password": 1})), Some(true));
        assert_eq!(has_password(&json!({"has_password": "0"})), Some(false));
        assert_eq!(has_password(&json!({})), None);
    }
}
