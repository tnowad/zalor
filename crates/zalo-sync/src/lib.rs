//! Zalo "Sync V2" session crypto and trusted-device linking, as implemented by
//! the `libzproto_wasm` and `trusted_device_protocol` WebAssembly modules that
//! ship with the official Zalo PC client.
//!
//! Everything here was recovered from those modules (WAT disassembly plus
//! differential runs of the original wasm in Node) and is pinned by known-answer
//! vectors produced by the original wasm (`tests/vectors.json`). See
//! `docs/re/libzproto_wasm.md` and `docs/re/trusted_device_protocol.md`, section
//! "Resolved (2026-12-06)", for the evidence behind each construction.
//!
//! The crate is pure: it does no I/O, and every function that needs randomness
//! takes a caller-supplied [`rand_core::CryptoRng`].
//!
//! # Map
//!
//! - [`keys`]: type-tagged Curve25519 keys (`0x05 || u`), X25519 agreement and
//!   `XEdDSA` signatures (Zalo calls these "Ed25519").
//! - [`proto`]: the protobuf messages, with the recovered field numbers.
//! - [`sync`]: Sync V2 metadata cipher (X3DH-style key transport) and the
//!   per-message cipher.
//! - [`trust`]: linking QR, linking MAC, companion linking proof, relink id and
//!   device-list verification.
//! - [`chunks`]: framing of the files the phone uploads during a Sync V2 run.
//! - [`history`]: zstd and the `Sync2` protobufs inside a decrypted chunk.

pub mod chunks;
mod error;
pub mod history;
mod kdf;
pub mod keys;
pub mod proto;
pub mod sync;
pub mod trust;

mod base91;

pub use error::Error;

/// Result alias for this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;
