//! Message framing (`docs/re/e2ee.md` §5).
//!
//! - `WhisperMessage` (type 1): `0x33 || SignalMessage proto || MAC[8]`.
//! - `PreKeyWhisperMessage` (type 3): `0x33 || PreKeySignalMessage proto`, whose
//!   `message` field is a whole `WhisperMessage` (version byte and MAC included).
//! - Envelope: what Zalo puts in a message's `content` and in
//!   `sessionData.data`: `base64(type || body)` (PC `concatMsgWithType` /
//!   `splitTypeAndMsg`).
//!
//! The protobuf field numbers are those of Zalo's
//! `app/pc-dist/signal/MessageProtocol.proto` (libsignal's
//! `WhisperTextProtocol.proto` with the same tags).

use crate::{Error, Result, b64};

/// `(3 << 4) | 3`: current and minimum supported version 3.
pub const VERSION_BYTE: u8 = 0x33;
/// Bytes of the truncated HMAC-SHA256 after a `WhisperMessage`.
pub const MAC_LEN: usize = 8;
/// Envelope type of a `WhisperMessage`.
pub const TYPE_WHISPER: u8 = 1;
/// Envelope type of a `PreKeyWhisperMessage`.
pub const TYPE_PREKEY: u8 = 3;
/// Envelope type of a `SenderKeyMessage` (group).
pub const TYPE_SENDER_KEY: u8 = 4;

/// `SignalMessage` (libsignal's `WhisperMessage`).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SignalMessageProto {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub ratchet_key: Option<Vec<u8>>,
    #[prost(uint32, optional, tag = "2")]
    pub counter: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    pub previous_counter: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub ciphertext: Option<Vec<u8>>,
}

/// `PreKeySignalMessage` (libsignal's `PreKeyWhisperMessage`).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PreKeySignalMessageProto {
    #[prost(uint32, optional, tag = "5")]
    pub registration_id: Option<u32>,
    #[prost(uint32, optional, tag = "1")]
    pub pre_key_id: Option<u32>,
    #[prost(uint32, optional, tag = "6")]
    pub signed_pre_key_id: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub base_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub identity_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub message: Option<Vec<u8>>,
}

/// `SenderKeyMessage` (group).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SenderKeyMessageProto {
    #[prost(uint32, optional, tag = "1")]
    pub id: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub iteration: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub ciphertext: Option<Vec<u8>>,
}

/// `SenderKeyDistributionMessage` (group).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SenderKeyDistributionMessageProto {
    #[prost(uint32, optional, tag = "1")]
    pub id: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub iteration: Option<u32>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub chain_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub signing_key: Option<Vec<u8>>,
}

/// Checks a version byte the way libsignal does: high nibble (message
/// version) at least 3, low nibble (oldest version the sender supports) at most 3.
pub fn check_version(byte: u8) -> Result<()> {
    if (byte & 0x0F) > 3 || (byte >> 4) < 3 {
        return Err(Error::IncompatibleVersion(byte));
    }
    Ok(())
}

/// A parsed `WhisperMessage`.
#[derive(Clone, PartialEq, Eq)]
pub struct WhisperMessage {
    pub ratchet_key: Vec<u8>,
    pub counter: u32,
    pub previous_counter: u32,
    pub ciphertext: Vec<u8>,
    /// The protobuf bytes as received (the MAC covers them).
    pub proto: Vec<u8>,
    pub mac: [u8; MAC_LEN],
}

zalo_redact::redacted_debug!(struct WhisperMessage { counter, previous_counter });

impl WhisperMessage {
    /// Splits `0x33 || proto || mac`.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let (&version, rest) = bytes
            .split_first()
            .ok_or(Error::Malformed("WhisperMessage"))?;
        check_version(version)?;
        if rest.len() < MAC_LEN {
            return Err(Error::Malformed("WhisperMessage"));
        }
        let (proto, mac) = rest.split_at(rest.len() - MAC_LEN);
        let m = <SignalMessageProto as prost::Message>::decode(proto)
            .map_err(|_| Error::Malformed("WhisperMessage protobuf"))?;
        Ok(Self {
            ratchet_key: m.ratchet_key.ok_or(Error::Malformed("ratchetKey"))?,
            counter: m.counter.ok_or(Error::Malformed("counter"))?,
            previous_counter: m.previous_counter.unwrap_or(0),
            ciphertext: m.ciphertext.ok_or(Error::Malformed("ciphertext"))?,
            proto: proto.to_vec(),
            mac: mac.try_into().expect("MAC_LEN bytes"),
        })
    }

    /// The protobuf of an outgoing message (fields in tag order, as libsignal writes them).
    pub fn encode_proto(
        ratchet_key: &[u8],
        counter: u32,
        previous_counter: u32,
        ciphertext: &[u8],
    ) -> Vec<u8> {
        prost::Message::encode_to_vec(&SignalMessageProto {
            ratchet_key: Some(ratchet_key.to_vec()),
            counter: Some(counter),
            previous_counter: Some(previous_counter),
            ciphertext: Some(ciphertext.to_vec()),
        })
    }
}

/// A parsed `PreKeyWhisperMessage`.
#[derive(Clone, PartialEq, Eq)]
pub struct PreKeyMessage {
    pub registration_id: u32,
    pub pre_key_id: Option<u32>,
    pub signed_pre_key_id: u32,
    pub base_key: Vec<u8>,
    pub identity_key: Vec<u8>,
    /// The inner `WhisperMessage` bytes.
    pub message: Vec<u8>,
}

zalo_redact::redacted_debug!(struct PreKeyMessage { registration_id });

impl PreKeyMessage {
    /// Parses `0x33 || proto`.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let (&version, proto) = bytes
            .split_first()
            .ok_or(Error::Malformed("PreKeyWhisperMessage"))?;
        check_version(version)?;
        let m = <PreKeySignalMessageProto as prost::Message>::decode(proto)
            .map_err(|_| Error::Malformed("PreKeyWhisperMessage protobuf"))?;
        Ok(Self {
            registration_id: m.registration_id.unwrap_or(0),
            pre_key_id: m.pre_key_id,
            signed_pre_key_id: m
                .signed_pre_key_id
                .ok_or(Error::Malformed("signedPreKeyId"))?,
            base_key: m.base_key.ok_or(Error::Malformed("baseKey"))?,
            identity_key: m.identity_key.ok_or(Error::Malformed("identityKey"))?,
            message: m.message.ok_or(Error::Malformed("message"))?,
        })
    }

    /// `0x33 || proto`.
    pub fn encode(&self) -> Vec<u8> {
        let proto = PreKeySignalMessageProto {
            registration_id: Some(self.registration_id),
            pre_key_id: self.pre_key_id,
            signed_pre_key_id: Some(self.signed_pre_key_id),
            base_key: Some(self.base_key.clone()),
            identity_key: Some(self.identity_key.clone()),
            message: Some(self.message.clone()),
        };
        let mut out = vec![VERSION_BYTE];
        out.extend(prost::Message::encode_to_vec(&proto));
        out
    }
}

/// An encrypted message as it travels: the libsignal type and its body.
#[derive(Clone, PartialEq, Eq)]
pub struct Envelope {
    pub kind: u8,
    pub body: Vec<u8>,
}

zalo_redact::redacted_debug!(struct Envelope { kind });

impl Envelope {
    /// `base64(type || body)`.
    pub fn to_base64(&self) -> String {
        let mut raw = Vec::with_capacity(1 + self.body.len());
        raw.push(self.kind);
        raw.extend_from_slice(&self.body);
        b64::encode(&raw)
    }

    /// Parses `base64(type || body)`.
    pub fn from_base64(s: &str) -> Result<Self> {
        let raw = b64::decode(s).ok_or(Error::Malformed("envelope base64"))?;
        let (&kind, body) = raw
            .split_first()
            .ok_or(Error::Malformed("empty envelope"))?;
        Ok(Self {
            kind,
            body: body.to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_rules() {
        assert!(check_version(0x33).is_ok());
        assert!(check_version(0x43).is_ok());
        assert!(check_version(0x23).is_err());
        assert!(check_version(0x34).is_err());
    }

    #[test]
    fn envelope_round_trip() {
        let e = Envelope {
            kind: 3,
            body: vec![0x33, 1, 2],
        };
        assert_eq!(Envelope::from_base64(&e.to_base64()).unwrap(), e);
        assert!(Envelope::from_base64("").is_err());
        assert!(Envelope::from_base64("!!").is_err());
    }

    #[test]
    fn short_messages_are_rejected() {
        assert!(WhisperMessage::parse(&[]).is_err());
        assert!(WhisperMessage::parse(&[0x33, 1, 2]).is_err());
        assert!(PreKeyMessage::parse(&[0x33]).is_err());
    }
}
