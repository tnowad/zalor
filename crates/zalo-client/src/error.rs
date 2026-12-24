//! Error type shared by the transport, the API client and the login flow.

use thiserror::Error;

use crate::codec::CodecError;
use crate::hosts::DomainType;
use crate::http::TransportError;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// `error_code` values documented in `docs/re/pc-network.md` and
/// `docs/re/prior-art.md`. Codes not listed here are kept as
/// [`ApiCode::Other`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApiCode {
    /// 19000: the server refuses `ParamCipher`; retry with plain (signed) params.
    EncryptionRefused,
    /// 18060 `INVALID_ENCRYPTION_PROTOCOL`: plain params where encryption is
    /// mandatory, or an undecryptable request.
    InvalidEncryptionProtocol,
    /// 18022 "Invalid Signature": `signkey` does not match the sent fields.
    InvalidSignature,
    /// 18010: QR code timed out.
    QrTimeout,
    /// 18012 "Invalid status". ctdozlite saw it from the QR confirm poll and
    /// from a rate-limited `reqqr` (`data.time_left`); never seen in the
    /// 2026-12-06 capture, where "not confirmed yet" is [`ApiCode::QrPending`].
    QrInvalidStatus,
    /// -10: the QR confirm long-poll's "not confirmed yet" answer
    /// (`{error:-10, errorMsg}`, `docs/re/capture-2026-12-06-qr-login.md`
    /// §2.3). The official client also rejects with -10 when a poll's retry
    /// budget runs out.
    QrPending,
    /// 408: QR long-poll timed out (as `error_code`; HTTP 408 means "still waiting").
    RequestTimeout,
    /// -20: a second-layer QR is needed (trusted-device flow).
    QrSecondLayer,
    /// -21: trusted-device re-link failed.
    QrRelinkFailed,
    /// -13: login declined on the phone (web `id.zalo.me` flavour).
    QrDeclined,
    /// -14: QR expired (web `id.zalo.me` flavour).
    QrExpired,
    /// 10002: chat needs a trusted device (E2EE, per the alolite ADR facts).
    TrustedDeviceRequired,
    /// 600 `ERR_KICKOUT`: the server ended this session (logged out from the
    /// phone's device list, signed in elsewhere with the kick-out setting, ...).
    /// The official client forces a logout. Surfaces as [`Error::SessionExpired`].
    Kickout,
    /// 102 `ERR_SESSION_TIMEOUT`: the session is no longer valid. From
    /// `getLoginInfo` the official client goes to its login screen. Surfaces as
    /// [`Error::SessionExpired`].
    SessionTimeout,
    Other(i64),
}

impl ApiCode {
    pub fn from_code(code: i64) -> Self {
        match code {
            19000 => Self::EncryptionRefused,
            18060 => Self::InvalidEncryptionProtocol,
            18022 => Self::InvalidSignature,
            18010 => Self::QrTimeout,
            18012 => Self::QrInvalidStatus,
            -10 => Self::QrPending,
            408 => Self::RequestTimeout,
            -20 => Self::QrSecondLayer,
            -21 => Self::QrRelinkFailed,
            -13 => Self::QrDeclined,
            -14 => Self::QrExpired,
            10002 => Self::TrustedDeviceRequired,
            600 => Self::Kickout,
            102 => Self::SessionTimeout,
            other => Self::Other(other),
        }
    }

    pub fn code(self) -> i64 {
        match self {
            Self::EncryptionRefused => 19000,
            Self::InvalidEncryptionProtocol => 18060,
            Self::InvalidSignature => 18022,
            Self::QrTimeout => 18010,
            Self::QrInvalidStatus => 18012,
            Self::QrPending => -10,
            Self::RequestTimeout => 408,
            Self::QrSecondLayer => -20,
            Self::QrRelinkFailed => -21,
            Self::QrDeclined => -13,
            Self::QrExpired => -14,
            Self::TrustedDeviceRequired => 10002,
            Self::Kickout => 600,
            Self::SessionTimeout => 102,
            Self::Other(c) => c,
        }
    }
}

/// Everything that can go wrong talking to Zalo.
#[derive(Error)]
pub enum Error {
    /// The request did not complete (connect error, timeout, I/O).
    #[error("transport: {0}")]
    Transport(#[from] TransportError),
    /// HTTP status >= 400.
    #[error("HTTP {status}")]
    Http { status: u16, body: String },
    /// `error_code != 0`, in the outer or the decrypted inner envelope.
    #[error("Zalo error {}: {message}", code.code())]
    Api {
        code: ApiCode,
        message: String,
        /// The envelope's `data`, if any (e.g. `time_left` for rate limits).
        data: Option<serde_json::Value>,
    },
    /// The server says the stored session is no longer valid: `error_code` 600
    /// (kick-out) or 102 (session timeout), `docs/re/pc-network.md`, "Session
    /// expiry". Only logging in again helps; retrying does not.
    #[error("session expired (Zalo error {}: {message})", code.code())]
    SessionExpired { code: ApiCode, message: String },
    /// The body is not the expected `{error_code, error_message, data}` JSON.
    #[error("malformed response: {}", zalo_redact::scrub(.0))]
    Envelope(String),
    #[error(transparent)]
    Codec(#[from] CodecError),
    #[error("json: {}", zalo_redact::scrub(&.0.to_string()))]
    Json(#[from] serde_json::Error),
    /// The host map has no host for this domain type.
    #[error("no host for domain {0:?}")]
    NoHost(DomainType),
    #[error("invalid url: {0}")]
    Url(String),
    /// A login step got a response it cannot use.
    #[error("login: {0}")]
    Login(String),
    #[error("storage: {0}")]
    Storage(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The variant and the `Display` text only: never the HTTP body or the envelope's `data`.
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let variant = match self {
            Self::Transport(_) => "Transport",
            Self::Http { .. } => "Http",
            Self::Api { .. } => "Api",
            Self::SessionExpired { .. } => "SessionExpired",
            Self::Envelope(_) => "Envelope",
            Self::Codec(_) => "Codec",
            Self::Json(_) => "Json",
            Self::NoHost(_) => "NoHost",
            Self::Url(_) => "Url",
            Self::Login(_) => "Login",
            Self::Storage(_) => "Storage",
            Self::Io(_) => "Io",
        };
        write!(f, "{variant}({self})")
    }
}

impl Error {
    /// The Zalo `error_code`, if this is an API error.
    pub fn api_code(&self) -> Option<ApiCode> {
        match self {
            Self::Api { code, .. } | Self::SessionExpired { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// Whether the server says the session is no longer valid ([`Error::SessionExpired`]).
    pub fn is_session_expired(&self) -> bool {
        matches!(self, Self::SessionExpired { .. })
    }

    /// Builds the error for a raw server code: [`Error::SessionExpired`] for the
    /// codes that mean the session is gone (600, 102), else [`Error::Api`].
    pub fn api(code: i64, message: impl Into<String>, data: Option<serde_json::Value>) -> Self {
        let code = ApiCode::from_code(code);
        let message = message.into();
        if matches!(code, ApiCode::Kickout | ApiCode::SessionTimeout) {
            return Self::SessionExpired { code, message };
        }
        Self::Api {
            code,
            message,
            data,
        }
    }
}

impl From<zalo_proto::session::ResponseError> for Error {
    fn from(e: zalo_proto::session::ResponseError) -> Self {
        use zalo_proto::session::ResponseError as R;
        match e {
            R::Server {
                code,
                message,
                data,
            } => Self::api(code, message, data),
            R::Json(e) => Self::Envelope(format!("not JSON ({e})")),
            R::Envelope(m) => Self::Envelope(m),
            R::Cipher(e) => Self::Codec(CodecError::Decode(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        for c in [
            19000, 18060, 18022, 18010, 18012, -10, 408, -20, -21, -13, -14, 10002, 600, 102, 7,
        ] {
            assert_eq!(ApiCode::from_code(c).code(), c);
        }
        assert_eq!(ApiCode::from_code(7), ApiCode::Other(7));
        let e = Error::api(18022, "Invalid Signature", None);
        assert_eq!(e.api_code(), Some(ApiCode::InvalidSignature));
        assert_eq!(e.to_string(), "Zalo error 18022: Invalid Signature");
    }

    #[test]
    fn expiry_codes_become_session_expired() {
        for (code, api) in [(600, ApiCode::Kickout), (102, ApiCode::SessionTimeout)] {
            let e = Error::api(code, "gone", None);
            assert!(e.is_session_expired(), "{e:?}");
            assert_eq!(e.api_code(), Some(api));
        }
        // Neighbours stay plain API errors: 112 is the server pausing (retry),
        // -69 asks to stop retrying for a while; neither ends the session.
        for code in [112, -69, 101, 103, 599, 601, 0x7fff] {
            assert!(!Error::api(code, "x", None).is_session_expired(), "{code}");
        }
    }

    #[test]
    fn bodies_data_and_quoted_values_stay_out() {
        let json = serde_json::from_str::<u64>(r#""0900000000""#).unwrap_err();
        for e in [
            Error::Http {
                status: 500,
                body: "secret".into(),
            },
            Error::api(1, "no", Some(serde_json::json!({"msg": "secret"}))),
            Error::from(json),
            Error::Envelope(r"unknown variant `secret`".into()),
        ] {
            let text = format!("{e} {e:?}");
            assert!(!text.contains("secret") && !text.contains("0900"), "{text}");
        }
    }

    #[test]
    fn server_envelopes_map_through_from() {
        use zalo_proto::session::ResponseError;
        let e: Error = ResponseError::Server {
            code: 600,
            message: "kicked".into(),
            data: None,
        }
        .into();
        assert!(e.is_session_expired());
        assert_eq!(e.to_string(), "session expired (Zalo error 600: kicked)");
    }
}
