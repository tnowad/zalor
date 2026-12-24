//! The payload of a Sync V2 chunk once it is decrypted: zstd, then a
//! `Sync2.Conversation.SyncChunk` or `Sync2.Message.SyncChunk` protobuf.
//!
//! Field numbers and types are from the jspb `deserializeBinaryFromReader`
//! switches in the official PC bundle (shared worker, search
//! `proto.Sync2.Message.Message.deserializeBinaryFromReader=`) and match
//! zca-js `src/sync/proto.ts` @ `7d514b9c` (MIT, see README "Third-party
//! notices"). See `docs/re/sync-v2-flow.md` §3.
//!
//! ```text
//! chunk --decrypt--> plaintext --zstd--> bytes --protobuf--> SyncChunk
//! ```

use std::io::Read as _;

use prost::Message as _;

use crate::{Error, Result};

/// Largest decompressed chunk accepted (a guard against zstd bombs).
pub const MAX_DECOMPRESSED: u64 = 256 * 1024 * 1024;

/// Decompresses a decrypted chunk (one or more zstd frames). An empty input
/// gives an empty output: metadata chunks may carry no payload.
pub fn decompress(compressed: &[u8]) -> Result<Vec<u8>> {
    decompress_capped(compressed, MAX_DECOMPRESSED)
}

/// [`decompress`] with an explicit output cap (in bytes, over all frames).
/// The cap is enforced while streaming, so a bomb never gets allocated;
/// ruzstd >= 0.9.1 also bounds each block's output (RUSTSEC-2026-0344).
pub fn decompress_capped(compressed: &[u8], max: u64) -> Result<Vec<u8>> {
    let mut input = compressed;
    let mut out = Vec::new();
    while !input.is_empty() {
        let decoder = ruzstd::decoding::StreamingDecoder::new(&mut input)
            .map_err(|_| Error::InvalidEncoding("zstd frame"))?;
        let room = max.saturating_sub(out.len() as u64);
        decoder
            .take(room + 1)
            .read_to_end(&mut out)
            .map_err(|_| Error::InvalidEncoding("zstd data"))?;
        if out.len() as u64 > max {
            return Err(Error::InvalidEncoding("zstd data too large"));
        }
    }
    Ok(out)
}

/// zstd-compresses `data` (the phone's side; used to build test batches).
pub fn compress(data: &[u8]) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest)
}

/// `Sync2.Shared.PlatformType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum PlatformType {
    Unspecified = 0,
    Mobile = 1,
    Web = 2,
    Pc = 3,
    System = 4,
}

/// `Sync2.Conversation.ConvType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ConvType {
    Unspecified = 0,
    OneOne = 1,
    Group = 2,
}

/// `Sync2.Message.MessageStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum MessageStatus {
    Unspecified = 0,
    Fail = 1,
    Sending = 2,
    Sent = 3,
    Received = 4,
    Seen = 5,
}

/// `Sync2.Conversation.SyncChunk`: the answer to a `conversation` request.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ConversationChunk {
    #[prost(enumeration = "PlatformType", tag = "1")]
    pub platform: i32,
    #[prost(message, repeated, tag = "2")]
    pub conversations: Vec<Conversation>,
}

/// `Sync2.Conversation.Conversation`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Conversation {
    /// Global (noised) id of the peer or group.
    #[prost(string, tag = "1")]
    pub conv_id: String,
    #[prost(enumeration = "ConvType", tag = "2")]
    pub conv_type: i32,
    #[prost(bool, tag = "3")]
    pub responded_by_me: bool,
    /// Milliseconds since the epoch.
    #[prost(uint64, tag = "4")]
    pub last_ts: u64,
    #[prost(uint64, tag = "5")]
    pub last_global_id: u64,
    #[prost(uint64, tag = "6")]
    pub last_client_id: u64,
}

impl Conversation {
    /// Whether this is a group (`convType` 2); anything else is treated as 1-1.
    pub fn is_group(&self) -> bool {
        self.conv_type == ConvType::Group as i32
    }

    /// The partition id used in message requests: `group/<convId>` or
    /// `oneone/<convId>`.
    pub fn partition(&self) -> String {
        let kind = if self.is_group() { "group" } else { "oneone" };
        format!("{kind}/{}", self.conv_id)
    }
}

/// `Sync2.Message.SyncChunk`: the answer to a `message` request.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MessageChunk {
    #[prost(enumeration = "PlatformType", tag = "1")]
    pub platform: i32,
    #[prost(message, repeated, tag = "2")]
    pub partitions: Vec<Partition>,
}

/// `Sync2.Message.Partition`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Partition {
    /// `oneone/<globalId>` or `group/<globalId>`.
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(message, repeated, tag = "2")]
    pub messages: Vec<Message>,
}

/// `Sync2.Message.Message`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Message {
    /// Global (noised) id of the sender.
    #[prost(string, tag = "1")]
    pub sender_id: String,
    /// `cliMsgId`.
    #[prost(uint64, tag = "2")]
    pub client_id: u64,
    #[prost(enumeration = "MessageStatus", tag = "3")]
    pub msg_status: i32,
    #[prost(int32, tag = "4")]
    pub msg_type: i32,
    /// Milliseconds since the epoch.
    #[prost(uint64, tag = "5")]
    pub timestamp: u64,
    /// Server message id (`msgId`); 0 when the phone has none.
    #[prost(int64, tag = "6")]
    pub global_id: i64,
    /// Text, or a JSON string for other message types.
    #[prost(string, tag = "7")]
    pub content: String,
    #[prost(message, optional, tag = "8")]
    pub meta: Option<MetaData>,
}

/// `Sync2.Message.MetaData`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MetaData {
    #[prost(message, repeated, tag = "1")]
    pub attachs: Vec<Attach>,
    #[prost(message, repeated, tag = "2")]
    pub mentions: Vec<Mention>,
    #[prost(message, optional, tag = "3")]
    pub reference: Option<Reference>,
    #[prost(message, optional, tag = "4")]
    pub quote: Option<Quote>,
    #[prost(message, optional, tag = "5")]
    pub property: Option<Properties>,
    #[prost(uint64, tag = "6")]
    pub ttl: u64,
}

/// `Sync2.Message.Attach` (no file bytes: `href`/`thumb` are URLs).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Attach {
    #[prost(string, tag = "1")]
    pub r#type: String,
    #[prost(string, tag = "2")]
    pub ext_info: String,
    #[prost(string, tag = "3")]
    pub action: String,
    #[prost(string, tag = "4")]
    pub params: String,
    #[prost(string, tag = "5")]
    pub title: String,
    #[prost(string, tag = "6")]
    pub href: String,
    #[prost(string, tag = "7")]
    pub thumb: String,
    #[prost(string, tag = "8")]
    pub description: String,
    #[prost(int32, tag = "9")]
    pub cat_id: i32,
    #[prost(int32, tag = "10")]
    pub id: i32,
    #[prost(int32, tag = "11")]
    pub child_number: i32,
    #[prost(string, tag = "12")]
    pub remains: String,
    #[prost(string, tag = "13")]
    pub zinstant_data: String,
    #[prost(string, tag = "14")]
    pub zinstant_msg: String,
}

/// `Sync2.Message.Mention` (`uid` `"-1"` is @All).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Mention {
    #[prost(string, tag = "1")]
    pub uid: String,
    #[prost(int32, tag = "2")]
    pub pos: i32,
    #[prost(int32, tag = "3")]
    pub len: i32,
    #[prost(int32, tag = "4")]
    pub r#type: i32,
}

/// `Sync2.Message.Reference`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Reference {
    #[prost(int32, tag = "1")]
    pub r#type: i32,
    #[prost(string, tag = "2")]
    pub data: String,
}

/// `Sync2.Message.Quote`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Quote {
    #[prost(string, tag = "1")]
    pub attach: String,
    #[prost(string, tag = "2")]
    pub owner_id: String,
    #[prost(int64, tag = "3")]
    pub ts: i64,
    #[prost(string, tag = "4")]
    pub from_d: String,
    #[prost(uint64, tag = "5")]
    pub cli_msg_id: u64,
    #[prost(uint64, tag = "6")]
    pub global_msg_id: u64,
    #[prost(string, tag = "7")]
    pub msg: String,
    #[prost(int32, tag = "8")]
    pub cli_msg_type: i32,
    #[prost(uint64, tag = "9")]
    pub ttl: u64,
    #[prost(string, tag = "10")]
    pub partial_quote: String,
}

/// `Sync2.Message.Properties`.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Properties {
    #[prost(int32, tag = "1")]
    pub size: i32,
    #[prost(int32, tag = "2")]
    pub color: i32,
    #[prost(int32, tag = "3")]
    pub r#type: i32,
    #[prost(int32, tag = "4")]
    pub sub_type: i32,
    #[prost(string, tag = "5")]
    pub ext: String,
}

/// Decompresses and decodes a conversation-list chunk.
pub fn decode_conversation_chunk(plaintext: &[u8]) -> Result<ConversationChunk> {
    parse_conversation_chunk(&decompress(plaintext)?)
}

/// Decompresses and decodes a message chunk.
pub fn decode_message_chunk(plaintext: &[u8]) -> Result<MessageChunk> {
    parse_message_chunk(&decompress(plaintext)?)
}

/// Decodes an already decompressed conversation-list chunk.
pub fn parse_conversation_chunk(bytes: &[u8]) -> Result<ConversationChunk> {
    ConversationChunk::decode(bytes).map_err(Error::from)
}

/// Decodes an already decompressed message chunk.
pub fn parse_message_chunk(bytes: &[u8]) -> Result<MessageChunk> {
    MessageChunk::decode(bytes).map_err(Error::from)
}

/// Encodes a chunk payload as the phone does (protobuf, then zstd); for tests and fixtures.
pub fn encode_chunk<M: prost::Message>(chunk: &M) -> Vec<u8> {
    compress(&chunk.encode_to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zstd_round_trip_and_empty() {
        let data = "xin chào ".repeat(500);
        let packed = compress(data.as_bytes());
        assert!(packed.len() < data.len());
        assert_eq!(decompress(&packed).unwrap(), data.as_bytes());
        assert!(decompress(&[]).unwrap().is_empty());
        assert!(decompress(b"not zstd").is_err());
        // Two frames back to back decode as one stream.
        let mut two = compress(b"ab");
        two.extend(compress(b"cd"));
        assert_eq!(decompress(&two).unwrap(), b"abcd");
    }

    #[test]
    fn zstd_output_is_capped() {
        let data = vec![0u8; 64 * 1024];
        let packed = compress(&data);
        assert_eq!(decompress_capped(&packed, data.len() as u64).unwrap(), data);
        assert!(decompress_capped(&packed, data.len() as u64 - 1).is_err());
        // The cap spans frames, not each frame on its own.
        let mut two = packed.clone();
        two.extend(&packed);
        assert!(decompress_capped(&two, data.len() as u64 + 1).is_err());
    }

    #[test]
    fn chunks_round_trip() {
        let conv = ConversationChunk {
            platform: PlatformType::Mobile as i32,
            conversations: vec![Conversation {
                conv_id: "G1".into(),
                conv_type: ConvType::Group as i32,
                responded_by_me: true,
                last_ts: 1_700_000_000_000,
                last_global_id: 9,
                last_client_id: 8,
            }],
        };
        let decoded = decode_conversation_chunk(&compress(&conv.encode_to_vec())).unwrap();
        assert_eq!(decoded, conv);
        assert_eq!(decoded.conversations[0].partition(), "group/G1");

        let msgs = MessageChunk {
            platform: PlatformType::Mobile as i32,
            partitions: vec![Partition {
                id: "oneone/U1".into(),
                messages: vec![Message {
                    sender_id: "U1".into(),
                    client_id: 5,
                    msg_status: MessageStatus::Seen as i32,
                    msg_type: 1,
                    timestamp: 1_700_000_000_001,
                    global_id: 77,
                    content: "hi".into(),
                    meta: Some(MetaData {
                        mentions: vec![Mention {
                            uid: "-1".into(),
                            pos: 0,
                            len: 4,
                            r#type: 1,
                        }],
                        ..MetaData::default()
                    }),
                }],
            }],
        };
        assert_eq!(
            decode_message_chunk(&compress(&msgs.encode_to_vec())).unwrap(),
            msgs
        );
    }
}
