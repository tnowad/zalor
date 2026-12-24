//! Zalo's end-to-end encryption, reimplemented from the official PC client
//! (`docs/re/e2ee.md`).
//!
//! Zalo PC ships a build of libsignal-protocol-javascript in which only the
//! HKDF info strings were changed (`ZaloText`, `ZaloRatchet`,
//! `ZaloMessageKeys`; `ZaloGroup` for sender keys). Everything else is the
//! libsignal v3 protocol: X3DH with an optional one-time prekey, the Double
//! Ratchet with HMAC-SHA256 chain keys, AES-256-CBC + an 8-byte truncated
//! HMAC-SHA256 per message, and the `WhisperMessage` /
//! `PreKeyWhisperMessage` protobufs with the `0x33` version byte. This crate is
//! written from the protocol description and the observed behaviour; no code
//! from that library is used. It is pinned by vectors produced by running
//! Zalo's own build in Node (`tests/vectors.json`).
//!
//! The crate does no network I/O. [`protocol`] has the JSON shapes of the
//! websocket commands (540–564) and of the `/api/e2ee/pc/message/*` sends;
//! the caller moves them.
//!
//! # Map
//!
//! - [`kdf`]: HKDF-SHA256 with the Zalo info strings, chain and message keys.
//! - [`wire`]: `WhisperMessage`, `PreKeyWhisperMessage` and the base64
//!   `type || body` envelope Zalo puts in a message's `content`.
//! - [`session`]: X3DH session setup, the ratchet, session records.
//! - [`identity`]: the device's identity, signed prekey, one-time prekeys and
//!   registration id, and the prekey bundle of a peer.
//! - [`store`]: everything a device keeps, persisted to a 0600 JSON file.
//! - [`protocol`]: request and answer shapes (`listParams`, `e2ee` ext, 541
//!   bundles, 543/544/545 session setup, 563 thread list).
//! - [`group`]: sender keys (group E2EE).
//! - [`trust`]: remembered identity keys and the notices about them.

pub mod content;
pub mod group;
pub mod identity;
pub mod journal;
pub mod kdf;
pub mod media;
pub mod outgoing;
pub mod protocol;
pub mod session;
pub mod store;
pub mod trust;
pub mod wire;

mod b64;
mod error;

pub use error::Error;
pub use identity::{LocalIdentity, PreKeyBundle};
pub use store::{Address, E2eeStore, Encrypted, SetupRecord};

/// Result alias for this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Zalo's device ids (`DeviceIds` in the PC bundle): one E2EE device per
/// platform and account.
pub mod device {
    /// The phone.
    pub const MOBILE: u32 = 0;
    /// Zalo Web.
    pub const WEB: u32 = 1;
    /// Zalo PC (what zalor signs in as).
    pub const PC: u32 = 2;
}
