//! Zalo wire formats.
//!
//! Implemented:
//! - [`tlv`]: the flat `u32 tag | u32 len | bytes` container with byte-order
//!   auto-detection and Zalo's UTF-8 / UTF-16LE text heuristics.
//! - [`binnet`]: `BinNet`, the TLV encoding of rich-message metadata
//!   (property, attachments, quote/reference, mentions, data source/content),
//!   decoded into plain structs by [`parse_bin_net`].
//!
//! Both are ported from `native/addons/db-cross-v4/src/{tlv,binnet}.rs` in
//! zalo-for-linux, minus the N-API layer.
//!
//! Stage 1 web/PC protocol primitives (`docs/re/pc-network.md`):
//! - [`auth`]: pre-login `ParamCipher` (`zcid`, per-request key, `params`) and `signkey`.
//! - [`session`]: [`SessionCipher`] keyed by `zpw_enk`, and response envelope decoding.
//! - [`ws`]: websocket [`Frame`] codec, `encrypt` 0..=3 payload decoding,
//!   handshake cipher key, `cmd` constants.
//! - [`ZPW_VER`] and [`ZpwType`].
//!
//! These take every random value and timestamp as an argument.
//!
//! Not yet implemented; primary references for later work are Zalo's own
//! wasm modules, disassembled in `zalo-for-linux/wasm-wat/`:
//! `libzproto_wasm_bg` (messaging), `libzproto_backup_wasm_bg` (backup),
//! `trusted_device_protocol_bg` (device trust / login).
//!
//! Everything in this crate must be pure (no I/O) and covered by fixtures
//! captured from the official client.

pub mod auth;
pub mod binnet;
mod consts;
mod crypto;
pub mod password;
pub mod session;
pub mod tlv;
pub mod ws;

pub use binnet::{
    AttachCandidate, Attachment, BinNet, BinNetError, Mention, Property, Quote, parse_bin_net,
};
pub use consts::{ZPW_VER, ZpwType};
pub use crypto::{CipherError, md5_hex};
pub use session::SessionCipher;
pub use tlv::{Endian, TlvBox, TlvError};
pub use ws::Frame;
