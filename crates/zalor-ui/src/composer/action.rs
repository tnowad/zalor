//! What the composer toolbar asks for that the composer itself does not do.
//!
//! This file is the contract with the features built next to the composer:
//! - attachments: photos, files, screenshots, name cards, bank account, pasted images;
//! - group tools: poll, reminder, note.
//!
//! The composer emits a [`ComposerAction`]. The app hands it to [`handle`] together with the
//! model, and that is where those features plug in. Keep the variants stable, and add new ones
//! at the end.

use std::sync::Arc;

use zalor_model::ConvId;

use crate::model::ModelCore;

/// An image pasted into the input and queued as an attachment chip.
#[derive(Clone, Debug, PartialEq)]
pub struct PastedImage {
    /// Unique within the composer.
    pub id: u64,
    pub image: Arc<egui::ColorImage>,
}

/// A toolbar button or editor event that another feature handles.
#[derive(Clone, Debug, PartialEq)]
pub enum ComposerAction {
    /// "Send photos" (toolbar 2): pick images and send them.
    PickPhotos,
    /// "Attach file" (toolbar 3).
    AttachFile,
    /// "Share a name card" (toolbar 4).
    ShareContact,
    /// "Screenshot" (toolbar 5). `hide_window` is the official option to capture with the
    /// Zalo window hidden.
    Screenshot { hide_window: bool },
    /// "Send bank account" (toolbar 8).
    BankAccount,
    /// More menu: "Create poll" (groups).
    CreatePoll,
    /// More menu: "Create reminder".
    CreateReminder,
    /// More menu: "Create note" (groups).
    CreateNote,
    /// The draft was sent with these pasted images queued: send them after the text.
    SendImages(Vec<PastedImage>),
}

impl ComposerAction {
    /// The feature's name, for a "not available yet" notice.
    pub fn label(&self) -> &'static str {
        match self {
            Self::PickPhotos => "Sending photos",
            Self::AttachFile => "Sending files",
            Self::ShareContact => "Sharing a name card",
            Self::Screenshot { .. } => "Screenshots",
            Self::BankAccount => "Sending a bank account",
            Self::CreatePoll => "Polls",
            Self::CreateReminder => "Reminders",
            Self::CreateNote => "Notes",
            Self::SendImages(_) => "Sending pasted images",
        }
    }
}

/// Handles `action` for `conv`. The features that implement these replace the arms here.
/// Returns a notice to show under the composer.
#[allow(clippy::unnecessary_wraps, clippy::needless_pass_by_value)] // placeholders for now
pub fn handle(_core: &mut ModelCore, conv: &ConvId, action: ComposerAction) -> Option<String> {
    log::info!("composer action for {conv}: {}", action.label());
    match action {
        // TODO(attachments): upload and send. zalo-client has no upload call yet (multipart
        // `up_file`, docs/re/api-verification.md §1).
        ComposerAction::PickPhotos
        | ComposerAction::AttachFile
        | ComposerAction::ShareContact
        | ComposerAction::Screenshot { .. }
        | ComposerAction::BankAccount
        | ComposerAction::SendImages(_) => {
            Some(format!("{} is not available yet.", action.label()))
        }
        // TODO(group tools): poll, reminder and note dialogs.
        ComposerAction::CreatePoll
        | ComposerAction::CreateReminder
        | ComposerAction::CreateNote => Some(format!("{} are not available yet.", action.label())),
    }
}
