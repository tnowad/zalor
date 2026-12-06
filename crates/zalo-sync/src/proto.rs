//! Protobuf messages used by the Sync V2 and trusted-device wasm modules.
//!
//! Field numbers and wire types were recovered from the prost `merge_field`
//! dispatch in the WAT (the `br_table` on `tag - 1` and the order of the
//! `DecodeError::push(message, field)` name references) and confirmed by
//! decoding blobs produced by the original wasm and by feeding it crafted
//! blobs. The QR message has no decoder in the wasm, so only its numbers are
//! confirmed (from the encoder output); its field names are ours.

/// Session record (`sessionRecord` in the JS API). `libzproto_wasm`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionProto {
    /// `SHA-256(sender_ik.u || receiver_ik.u || receiver_ek.u)`.
    #[prost(bytes = "vec", tag = "1")]
    pub session_id: Vec<u8>,
    /// ChaCha20-Poly1305 key of the metadata cipher, HKDF input of messages.
    #[prost(bytes = "vec", tag = "2")]
    pub session_key: Vec<u8>,
    /// Random 64-bit value bound into every AAD of the session.
    #[prost(uint64, tag = "3")]
    pub session_aad: u64,
}

/// Encrypted metadata (`zprotoSync2CreateMetadataCipher` output).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MetadataCipherProto {
    /// Session id (32 bytes).
    #[prost(bytes = "vec", tag = "1")]
    pub session_id: Vec<u8>,
    /// Sealed session key: `salt(32) || 0x01 || E.u(32) || nonce(12) || ct(32) || tag(16)`.
    #[prost(bytes = "vec", tag = "2")]
    pub ssk: Vec<u8>,
    /// `XEdDSA` signature of the sender identity key.
    #[prost(bytes = "vec", tag = "3")]
    pub signature: Vec<u8>,
    /// Sender identity public key (`0x05 || u`).
    #[prost(bytes = "vec", tag = "4")]
    pub identity_key: Vec<u8>,
    /// `nonce(12) || ChaCha20-Poly1305(session_key, plaintext)`.
    #[prost(bytes = "vec", tag = "5")]
    pub encrypted_data: Vec<u8>,
    /// Always 1 on output; ignored by the wasm on input.
    #[prost(uint32, tag = "6")]
    pub version: u32,
    /// Same value as [`SessionProto::session_aad`].
    #[prost(uint64, tag = "7")]
    pub session_aad: u64,
}

/// Body of the linking QR (`Z1@` + base91 of this). `trusted_device_protocol`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct LinkingQrProto {
    /// Token from the server (`generateLinkingQR` third argument).
    #[prost(string, tag = "1")]
    pub token: String,
    /// Companion identity public key (`0x05 || u`).
    #[prost(bytes = "vec", tag = "2")]
    pub identity_key: Vec<u8>,
    /// 32-byte linking secret; absent in the re-link variant.
    #[prost(bytes = "vec", tag = "3")]
    pub linking_secret: Vec<u8>,
    /// Milliseconds since the Unix epoch.
    #[prost(uint64, tag = "4")]
    pub timestamp: u64,
    /// Wire device type (`0` Web, `1` Pc).
    #[prost(int32, tag = "5")]
    pub device_type: i32,
    /// Re-link id (`HMAC-SHA256`, see [`crate::trust::relink_id`]); re-link only.
    #[prost(bytes = "vec", tag = "6")]
    pub relink_id: Vec<u8>,
}

/// Linking metadata the primary signs (`linkingMetadata`).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct LinkingMetadataProto {
    /// Account (master) id.
    #[prost(string, tag = "1")]
    pub master_id: String,
    /// Primary identity public key.
    #[prost(bytes = "vec", tag = "2")]
    pub primary_ik_public: Vec<u8>,
    /// Companion identity public key.
    #[prost(bytes = "vec", tag = "3")]
    pub companion_ik_public: Vec<u8>,
    /// Companion slot id.
    #[prost(uint32, tag = "4")]
    pub companion_id: u32,
    /// Link id.
    #[prost(uint64, tag = "5")]
    pub link_id: u64,
    /// Wire device type; filled in by the companion before it signs.
    #[prost(int32, tag = "6")]
    pub platform: i32,
}

/// `enc_link_data` sent by the primary through the server (base64 on the wire).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct LinkingDataProto {
    /// The metadata, as an embedded message.
    #[prost(message, optional, tag = "1")]
    pub linking_metadata: Option<LinkingMetadataProto>,
    /// Primary's `XEdDSA` signature, see [`crate::trust::account_signature_message`].
    #[prost(bytes = "vec", tag = "2")]
    pub account_signature: Vec<u8>,
    /// Milliseconds since the Unix epoch.
    #[prost(fixed64, tag = "3")]
    pub linking_timestamp: u64,
}

/// Signed device list pushed by the server after linking.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DeviceListProto {
    /// Account (master) id.
    #[prost(string, tag = "1")]
    pub master_id: String,
    /// Primary identity public key.
    #[prost(bytes = "vec", tag = "2")]
    pub identity_key: Vec<u8>,
    /// One entry per companion device.
    #[prost(message, repeated, tag = "3")]
    pub companion_list: Vec<CompanionDataProto>,
    /// Milliseconds since the Unix epoch.
    #[prost(fixed64, tag = "4")]
    pub timestamp: u64,
    /// Primary's `XEdDSA` signature, see [`crate::trust::device_list_signature_message`].
    #[prost(bytes = "vec", tag = "5")]
    pub signature: Vec<u8>,
}

/// Wrapper around a serialised [`CompanionDeviceProto`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CompanionDataProto {
    /// Serialised [`CompanionDeviceProto`].
    #[prost(bytes = "vec", tag = "1")]
    pub data: Vec<u8>,
}

/// One companion device in a [`DeviceListProto`].
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CompanionDeviceProto {
    /// Companion slot id (the wasm keeps only the low 8 bits).
    #[prost(uint32, tag = "1")]
    pub id: u32,
    /// Companion identity public key.
    #[prost(bytes = "vec", tag = "2")]
    pub identity_key: Vec<u8>,
    /// Link id.
    #[prost(uint64, tag = "3")]
    pub link_id: u64,
    /// Wire device type (`0` Web, `1` Pc).
    #[prost(int32, tag = "4")]
    pub platform: i32,
    /// Wire status (`0` Stale, `1` Active).
    #[prost(int32, tag = "5")]
    pub status: i32,
    /// Primary's account signature from linking (not checked by list verification).
    #[prost(bytes = "vec", tag = "6")]
    pub account_sig: Vec<u8>,
    /// Companion's device signature from linking.
    #[prost(bytes = "vec", tag = "7")]
    pub device_sig: Vec<u8>,
    /// Expiry, milliseconds since the Unix epoch.
    #[prost(uint64, tag = "8")]
    pub expiration: u64,
}
