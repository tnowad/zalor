//! Attachments: photos, files, contact cards and bank cards (`docs/re/attachments.md`).
//!
//! The UI starts a send with one of the `State::send_*` intents, which add an optimistic message
//! and return a [`Command::Attach`](crate::Command::Attach). The client answers with
//! [`AttachEvent::Progress`] while it uploads and with the usual
//! [`ClientEvent::SendAcked`](crate::ClientEvent::SendAcked) /
//! [`ClientEvent::SendFailed`](crate::ClientEvent::SendFailed) at the end. Uploads in flight are
//! listed by [`crate::State::uploads`] (the composer's progress chips).

use std::path::PathBuf;
use std::sync::Arc;

use crate::ids::{ConvId, LocalId, UserId};

/// Where an outgoing photo or file comes from.
#[derive(Clone, PartialEq, Eq)]
pub enum MediaSource {
    /// A file on disk (file dialog, drag and drop).
    Path(PathBuf),
    /// Encoded bytes already in memory (a pasted image or a screenshot, as PNG), with the file
    /// name to upload them under.
    Bytes { name: String, data: Arc<[u8]> },
}

zalo_redact::redacted_debug!(
    enum MediaSource {
        Path,
        Bytes,
    }
);

impl MediaSource {
    /// The file name shown in the chip and sent as `fileName`.
    pub fn name(&self) -> String {
        match self {
            Self::Path(p) => p
                .file_name()
                .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned()),
            Self::Bytes { name, .. } => name.clone(),
        }
    }
}

/// One photo or file to send; `local_id` is its `clientId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingItem {
    pub local_id: LocalId,
    pub source: MediaSource,
    /// Size in bytes when known up front (for the chip before the first progress event).
    pub size: u64,
}

/// A bank account, as the official bank card (`transfer/card`) carries it.
#[derive(Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct BankCard {
    /// The bank's BIN (NAPAS acquirer id, 6 digits, for example `970436` for Vietcombank).
    pub bin: String,
    /// Display name of the bank (not sent; for the UI).
    pub bank_name: String,
    pub account_number: String,
    /// Account holder, upper case without diacritics, as the official app sends it.
    pub holder: String,
}

zalo_redact::redacted_debug!(
    struct BankCard {}
);

/// An entry of the bank list (`transfer/conf`).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Bank {
    pub bin: String,
    pub short_name: String,
    pub name: String,
    pub logo_url: Option<String>,
}

zalo_redact::redacted_debug!(
    struct Bank {}
);

/// Attachment requests from the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachCommand {
    /// Send photos to `conv`. Two or more go out as one album (group layout).
    SendPhotos {
        conv: ConvId,
        items: Vec<OutgoingItem>,
        /// Send the larger "HD" copy instead of the standard one.
        hd: bool,
    },
    /// Send files to `conv`, one message each.
    SendFiles {
        conv: ConvId,
        items: Vec<OutgoingItem>,
    },
    /// Send videos to `conv` as video messages (poster and duration made on this side), one
    /// message each. The client falls back to a file message for one it cannot read.
    SendVideos {
        conv: ConvId,
        items: Vec<OutgoingItem>,
        /// Where in each video its poster is taken, in milliseconds (the chosen cover).
        cover_ms: u32,
    },
    /// Send a recorded voice message (`item.source` is the MP3 in memory) to `conv`.
    SendVoice {
        conv: ConvId,
        item: OutgoingItem,
        duration_ms: u32,
    },
    /// Send `contact`'s name card to `conv`.
    SendContactCard {
        conv: ConvId,
        local_id: LocalId,
        contact: UserId,
    },
    /// Send a bank card to `conv`.
    SendBankCard {
        conv: ConvId,
        local_id: LocalId,
        card: BankCard,
    },
    /// Stop the upload of `local_id` (it ends with `SendFailed`).
    Cancel { local_id: LocalId },
    /// Fetch the bank list ([`AttachEvent::BanksLoaded`]).
    LoadBanks,
}

/// Attachment reports from the client.
#[derive(Clone, PartialEq, Eq)]
pub enum AttachEvent {
    /// `sent` of `total` bytes of `local_id` are uploaded.
    Progress {
        conv: ConvId,
        local_id: LocalId,
        sent: u64,
        total: u64,
    },
    /// The bank list for the bank card dialog.
    BanksLoaded(Vec<Bank>),
    /// A photo is uploaded: its pictures, so the optimistic message shows them instead of an
    /// empty frame (the realtime echo of our own message never replaces the optimistic row).
    PhotoUploaded {
        conv: ConvId,
        local_id: LocalId,
        /// The uploaded (resized) photo.
        url: String,
        thumb_url: String,
        /// The HD picture for the viewer, when it differs from `url`.
        full_url: String,
    },
    /// A file or voice message is uploaded: where the server has it, so that the optimistic
    /// message can be saved, converted to text and still be there after a restart.
    Uploaded {
        conv: ConvId,
        local_id: LocalId,
        url: String,
    },
}

zalo_redact::redacted_debug!(
    enum AttachEvent {
        Progress,
        BanksLoaded,
        PhotoUploaded,
        Uploaded,
    }
);

/// What the chip of an upload in flight shows.
#[derive(Clone, PartialEq, Eq)]
pub struct Upload {
    pub conv: ConvId,
    pub local_id: LocalId,
    pub name: String,
    pub sent: u64,
    pub total: u64,
}

zalo_redact::redacted_debug!(struct Upload { conv, local_id, sent, total });

impl Upload {
    /// The chip of a one-item command that uploads something.
    pub(crate) fn of(conv: &ConvId, command: &AttachCommand) -> Option<Self> {
        let item = match command {
            AttachCommand::SendPhotos { items, .. }
            | AttachCommand::SendFiles { items, .. }
            | AttachCommand::SendVideos { items, .. } => items.first()?,
            AttachCommand::SendVoice { item, .. } => item,
            _ => return None,
        };
        Some(Self {
            conv: conv.clone(),
            local_id: item.local_id,
            name: item.source.name(),
            sent: 0,
            total: item.size,
        })
    }

    /// 0.0 ..= 1.0.
    pub fn fraction(&self) -> f32 {
        // Per mille in integers, so no float cast loses precision.
        let permille = self
            .sent
            .min(self.total)
            .saturating_mul(1000)
            .checked_div(self.total)
            .unwrap_or(0);
        f32::from(u16::try_from(permille).unwrap_or(1000)) / 1000.0
    }
}
