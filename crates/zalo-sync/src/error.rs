/// Errors returned by this crate. The variants follow the error classes the
/// original wasm reports, so a failure can be compared with Zalo's own.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// A key blob was empty (`CurveError: no key type identifier`).
    #[error("no key type identifier")]
    NoKeyType,
    /// A key blob starts with an unknown type byte (`CurveError: bad key type`).
    #[error("bad key type <{0:#04x}>")]
    BadKeyType(u8),
    /// A key has the wrong length for its type.
    #[error("bad key length <{0}>")]
    BadKeyLength(usize),
    /// A protobuf or text encoding could not be decoded.
    #[error("invalid {0} data encoding")]
    InvalidEncoding(&'static str),
    /// Input shorter than the format allows.
    #[error("{0} too short")]
    TooShort(&'static str),
    /// A version byte other than the one this crate implements.
    #[error("invalid version {0}")]
    InvalidVersion(u32),
    /// An Ed25519/`XEdDSA` signature did not verify.
    #[error("invalid {0} signature")]
    InvalidSignature(&'static str),
    /// ChaCha20-Poly1305 authentication failed (wrong key, AAD or data).
    #[error("decryption failed")]
    Decryption,
    /// The linking HMAC did not match (`invalid linking MAC`).
    #[error("invalid linking MAC")]
    InvalidLinkingMac,
    /// QR text does not start with the expected prefix.
    #[error("invalid QR prefix")]
    InvalidQrPrefix,
    /// QR text is missing the version separator.
    #[error("invalid QR format")]
    InvalidQrFormat,
    /// QR version other than 1.
    #[error("unsupported QR version <{0}>")]
    UnsupportedQrVersion(String),
    /// A companion device type outside `Web`/`Pc`.
    #[error("invalid device type <{0}>")]
    InvalidDeviceType(i32),
    /// A companion device status outside `Stale`/`Active`.
    #[error("invalid device status <{0}>")]
    InvalidDeviceStatus(i32),
    /// The device list is signed for another primary identity.
    #[error("device list belongs to another primary identity key")]
    WrongPrimaryIdentityKey,
}

impl From<prost::DecodeError> for Error {
    fn from(_: prost::DecodeError) -> Self {
        Error::InvalidEncoding("protobuf")
    }
}
