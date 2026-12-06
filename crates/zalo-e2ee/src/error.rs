/// Errors of this crate. The names follow the errors the official client
/// logs, so a failure can be matched with its `MESSAGE_ERRCODE`.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A key or signature had the wrong shape.
    #[error("bad key: {0}")]
    Key(#[from] zalo_sync::Error),
    /// The signed prekey of a bundle does not carry the identity's signature.
    #[error("invalid signed prekey signature")]
    InvalidSignature,
    /// Version byte other than 0x33 (`INCOMPATIBLE_VERSION_WHISPERMESSAGE`).
    #[error("incompatible message version {0:#04x}")]
    IncompatibleVersion(u8),
    /// Not base64, a bad protobuf, a short buffer or a missing field.
    #[error("malformed {0}")]
    Malformed(&'static str),
    /// Envelope type other than 1 (`WhisperMessage`) or 3 (`PreKeyWhisperMessage`).
    #[error("unknown message type {0}")]
    UnknownType(u8),
    /// No session with this device (`NO_SESSION_RECORD_FOR_DEVICE`).
    #[error("no session with {0}")]
    NoSession(String),
    /// A session without a sending chain was asked to encrypt.
    #[error("no sending chain")]
    NoSendingChain,
    /// The message key was already used or dropped (`OLD_COUNTER`, libsignal's
    /// `MessageCounterError`): a duplicate.
    #[error("duplicate or old message (counter {0})")]
    DuplicateMessage(u32),
    /// The counter is too far ahead of the chain (`OVER_MESSAGE_KEYS`).
    #[error("message {counter} is more than {max} keys into the future")]
    TooFarInFuture { counter: u32, max: u32 },
    /// A message for a chain that was closed by a ratchet step
    /// (`INVALID_REQUEST_TO_EXTEND_CLOSED_CHAIN`).
    #[error("chain already closed")]
    ClosedChain,
    /// A group message's signature did not verify (zalor checks it; PC does not).
    #[error("bad sender key signature")]
    BadSignature,
    /// The MAC did not match (`BAD_MAC`).
    #[error("bad MAC")]
    BadMac,
    /// AES-CBC padding was wrong after a good MAC.
    #[error("bad padding")]
    BadPadding,
    /// A prekey message names a signed prekey this device does not have.
    #[error("missing signed prekey {0}")]
    MissingSignedPreKey(u32),
    /// This device has no registered identity yet.
    #[error("this device has no E2EE identity")]
    NoIdentity,
    /// The store file could not be read or written.
    #[error("store: {0}")]
    Store(String),
}
