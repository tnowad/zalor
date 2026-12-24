//! Block sharing: in a conversation that has it on, messages are not forwarded or copied and
//! photos and videos are not saved (PC `STR_BLOCK_SHARING_STATUS_TIP`; files stay
//! downloadable, `STR_BLOCK_SHARING_ONBOARDING_NOTE_DOWNLOAD_FILE`). The setting is made on
//! another client; zalor only obeys it.

use serde::{Deserialize, Serialize};

use crate::domain::AttachmentKind;
use crate::ids::ConvId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharingEvent {
    /// Every conversation with block sharing on (replaces what was known).
    Loaded(Vec<ConvId>),
    /// One conversation turned it on or off.
    Changed { conv: ConvId, blocked: bool },
}

/// Whether block sharing keeps an attachment of this kind off the disk: photos and videos.
/// Files and voice messages stay downloadable.
pub fn protected(kind: AttachmentKind) -> bool {
    matches!(
        kind,
        AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } | AttachmentKind::Video { .. }
    )
}
