//! Zalo session client: network transport, host map, persisted session and
//! QR login. Everything here is tokio-based and UI-free.
//!
//! Layout:
//! - [`endpoints`]: the `commandId -> {domain type, path}` table (generated
//!   from `docs/re/pc-network.md`, Appendix A).
//! - [`hosts`]: domain type -> host list, filled from the login response, with
//!   failover.
//! - [`codec`]: the [`RequestCodec`] seam and its `zalo-proto`-backed
//!   implementations ([`ParamCodec`], [`SignedPlainCodec`], [`SessionCodec`]).
//! - [`http`]: the [`Transport`] trait, the reqwest implementation, the cookie
//!   jar and [`ApiClient`], which builds queries and unwraps Zalo's
//!   `{error_code, error_message, data}` envelope.
//! - [`api`]: typed post-login calls ([`api::ApiCall`]) and their response
//!   types (`docs/re/web-api-catalog.md` §9).
//! - [`seal`]: private files sealed by a phone's key store.
//! - [`session`]: the persisted [`Session`] and [`SessionStore`]s.
//! - [`login::qr`]: the QR login state machine.
//! - [`imei`]: the stable device id.
//! - [`realtime`]: a `zalo-realtime` config from a stored session, and a
//!   file-backed queue-cursor store.
//! - [`compose`]: multi-call compositions (chat list, names, group history).
//! - [`sync2`]: Sync V2, the message history copied from the phone, and its local store.
//!
//! Byte-level encoding (ciphers, websocket frames) lives in `zalo-proto`.

pub mod accounts;
pub mod api;
pub mod at_rest;
pub mod call;
pub mod codec;
pub mod compose;
pub mod content;
pub mod emoji_sheet;
pub mod endpoints;
pub mod error;
pub mod group_call_card;
pub mod group_sync;
pub mod hosts;
pub mod http;
pub mod imei;
pub mod list_cache;
pub mod login;
pub mod realtime;
pub mod roster;
pub mod seal;
pub mod session;
#[cfg(all(feature = "keyring", not(target_os = "android")))]
mod session_bus;
pub mod sync2;
pub mod versions;

/// Test doubles (scripted transport, fake codecs, temp dirs); public with the
/// `testing` feature for tests in dependent crates.
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use codec::{
    CodecError, EncodedParams, LoginCodecs, ParamCodec, Params, RequestCodec, SessionCodec,
    SignedPlainCodec,
};
pub use error::{ApiCode, Error, Result};
pub use hosts::{DomainType, HostMap};
pub use http::{
    ApiClient, ApiRequest, ClientInfo, CookieJar, HttpRequest, HttpResponse, Multipart, Part,
    ReqwestTransport, Transport, TransportError,
};
pub use imei::DeviceId;
pub use session::{FileSessionStore, Session, SessionStore};

/// Installs rustls' `ring` crypto provider as the process default, once.
///
/// reqwest and tokio-tungstenite both use rustls. If a dependency ever
/// enables `aws-lc-rs` next to `ring`, rustls cannot pick a provider on its
/// own and panics on the first TLS connection that relies on the default;
/// binaries call this at start-up so that cannot happen. Later calls (and a
/// provider installed by someone else first) are no-ops.
pub fn install_crypto_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // rustls 0.23.48 deprecates the ring provider (no post-quantum key
        // exchange) without a non-deprecated way to build it; ring is the
        // provider reqwest and zalo-realtime are built with.
        #[expect(
            deprecated,
            reason = "ring is the only provider compiled in; rustls has no undeprecated constructor"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let _ = provider.install_default();
    });
}
