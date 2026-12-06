//! Framing and status codes of a Sync V2 run.
//!
//! Ported from zca-js `src/sync/session.ts` @ `7d514b9c` (MIT, see README "Third-party
//! notices"): `splitChunks`, `BatchType`, `SyncDeviceStatus` and
//! `DisposeReason`.
//!
//! During a run the phone uploads batch files and announces them in
//! `upload_batch` control events. Each file is a list of
//! `[u32 little-endian length][encrypted chunk]`. Chunks of a
//! [`BatchType::MetadataEmbedded`] batch are metadata ciphertexts
//! ([`crate::sync::decrypt_metadata`]); the others are message ciphertexts
//! ([`crate::sync::decrypt_message`]). Plaintexts are zstd-compressed
//! `SyncChunk` protobufs.

use crate::{Error, Result};

/// Splits a downloaded batch file into its encrypted chunks.
pub fn split_chunks(file: &[u8]) -> Result<Vec<&[u8]>> {
    let mut chunks = Vec::new();
    let mut rest = file;
    while rest.len() >= 4 {
        let (len, tail) = rest.split_at(4);
        let len = u32::from_le_bytes(len.try_into().expect("4 bytes")) as usize;
        if tail.len() < len {
            return Err(Error::TooShort("sync batch chunk"));
        }
        let (chunk, tail) = tail.split_at(len);
        chunks.push(chunk);
        rest = tail;
    }
    Ok(chunks)
}

/// Name of a batch `err` code set by the phone (`docs/re/sync-v2-flow.md`
/// §1.4, DLMS module `o7eC`).
pub fn batch_error_name(code: i64) -> &'static str {
    match code {
        0 => "Success",
        101 => "EncryptMeta",
        102 => "DecryptMeta",
        201 => "EncryptMessage",
        202 => "DecryptMessage",
        301 => "Serialize",
        302 => "Deserialize",
        401 => "Compress",
        402 => "Decompress",
        501 => "IO",
        502 => "PartitionNotFound",
        601 => "NoiseId",
        701 => "UploadError",
        702 => "DownloadError",
        _ => "Unknown",
    }
}

/// `batchType` of an `upload_batch` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchType {
    /// Message chunks (`1`).
    Message,
    /// Metadata chunks carrying the session keys (`2`).
    MetadataEmbedded,
}

impl BatchType {
    /// Parses the event value.
    pub fn from_code(code: i64) -> Option<Self> {
        match code {
            1 => Some(Self::Message),
            2 => Some(Self::MetadataEmbedded),
            _ => None,
        }
    }
}

/// `status` of a `transfer_status` event (the phone's state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncDeviceStatus {
    /// 1.
    Active,
    /// 2: app in background; send cmd 592 to wake it.
    Idle,
    /// 3: the phone shows a confirmation prompt.
    WaitingConfirm,
    /// 4.
    Confirmed,
    /// 5.
    BypassConfirmed,
    /// 6.
    UserReject,
    /// 7.
    UserCancel,
    /// 8: syncing with another device.
    Busy,
    /// 9.
    LowStorage,
    /// 10.
    Logout,
}

impl SyncDeviceStatus {
    /// Parses the event value.
    pub fn from_code(code: i64) -> Option<Self> {
        Some(match code {
            1 => Self::Active,
            2 => Self::Idle,
            3 => Self::WaitingConfirm,
            4 => Self::Confirmed,
            5 => Self::BypassConfirmed,
            6 => Self::UserReject,
            7 => Self::UserCancel,
            8 => Self::Busy,
            9 => Self::LowStorage,
            10 => Self::Logout,
            _ => return None,
        })
    }

    /// Whether the run cannot continue.
    pub fn is_fatal(self) -> bool {
        matches!(
            self,
            Self::UserReject | Self::UserCancel | Self::Busy | Self::LowStorage | Self::Logout
        )
    }
}

/// `reason` of cmd 591 (dispose session). Must be sent as an integer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisposeReason {
    /// 0.
    UserCancel,
    /// 1.
    Success,
    /// 2.
    Error,
    /// 3: a session left over from an earlier run (sent at start-up).
    OutDated,
}

impl DisposeReason {
    /// The value to send.
    pub fn code(self) -> u8 {
        match self {
            Self::UserCancel => 0,
            Self::Success => 1,
            Self::Error => 2,
            Self::OutDated => 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_length_prefixed_chunks() {
        let file = [2, 0, 0, 0, b'a', b'b', 0, 0, 0, 0, 1, 0, 0, 0, b'c'];
        let chunks = split_chunks(&file).unwrap();
        assert_eq!(chunks, vec![&b"ab"[..], &b""[..], &b"c"[..]]);
        assert!(split_chunks(&[5, 0, 0, 0, 1]).is_err());
        // A trailing partial length is ignored, like zca-js.
        assert_eq!(split_chunks(&[1, 0]).unwrap().len(), 0);
    }
}
