//! What the Settings dialog and the app say to each other about backups.
//!
//! The dialog never reads or decrypts anything: it sends a [`BackupRequest`] through
//! [`crate::DesktopHooks::backup_request`] and shows the [`BackupStatus`] the app reports through
//! [`crate::DesktopHooks::backup_status`]. The work runs on the app's own thread, so the window
//! stays responsive however large the backup is.

use std::path::PathBuf;

/// A backup job the user asked for.
#[derive(Clone, PartialEq, Eq)]
pub enum BackupRequest {
    /// Import the text messages of a Zalo PC backup (`ZDB4.0`). `key` is the backup's private
    /// key (the password the official app asks for); it is used once and not kept.
    ImportZalo { path: PathBuf, key: String },
    /// Write zalor's own data (chat cache, imported history, settings) to `path`, with the
    /// message history when `history` is set.
    Export {
        path: PathBuf,
        password: Password,
        history: bool,
    },
    /// Read an archive written by [`Self::Export`] back into zalor's data.
    Restore { path: PathBuf, password: Password },
    /// The imported history that names no account is the signed-in one's.
    ClaimHistory,
    /// Delete the imported history that names no account.
    DeleteUnownedHistory,
}

/// The password of an archive; empty for none. Never printed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Password(pub String);

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() {
            "Password(none)"
        } else {
            "Password(..)"
        })
    }
}

zalo_redact::redacted_debug!(
    enum BackupRequest {
        ImportZalo,
        Export,
        Restore,
        ClaimHistory,
        DeleteUnownedHistory,
    }
);

/// What a finished job says, in words the dialog translates.
#[derive(Clone, PartialEq, Eq)]
pub enum BackupOutcome {
    /// `messages` messages in `conversations` conversations were imported.
    Imported {
        messages: usize,
        conversations: usize,
        /// A table of the backup was too long to be read whole.
        cut: bool,
    },
    /// The archive was written.
    Exported,
    /// The archive was written with the newest part of the message history only.
    ExportedRecent,
    /// The history without an owner was deleted.
    Deleted,
    /// The archive was restored; zalor must restart to use it.
    Restored(LeftOut),
    /// The archive has a password and none or a wrong one was given.
    WrongPassword,
    /// The backup is not a ZDB4.0 file, or the key is wrong.
    WrongKeyOrFile,
    /// The backup decrypted but holds no messages zalor can read.
    NothingFound,
    /// The backup is read in memory and needs `size` bytes, where `limit` can be taken now.
    TooLarge { size: u64, limit: u64 },
    /// An I/O or format problem, with the technical detail.
    Failed(String),
}

/// What a restore did not take from the archive: it is for the signed-in account only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// How many other accounts had data in it.
    pub other_accounts: usize,
    /// Imported messages in it name no account: they were set aside.
    pub history_aside: bool,
    /// Its mutes, quick contacts and the like name no account: they were left.
    pub account_settings: bool,
}

zalo_redact::redacted_debug!(
    enum BackupOutcome {
        WrongPassword,
        Imported,
        Exported,
        ExportedRecent,
        Deleted,
        Restored,
        WrongKeyOrFile,
        NothingFound,
        TooLarge,
        Failed,
    }
);

/// What the app is doing for the backup page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BackupStatus {
    /// A job is running: the buttons are off and the progress shows.
    pub busy: bool,
    /// 0 to 1, when known.
    pub fraction: Option<f32>,
    /// The step the running job is in (a language key such as `backup.step_decrypt`).
    pub step: Option<&'static str>,
    /// How the last job ended, until the user starts another.
    pub outcome: Option<BackupOutcome>,
    /// Imported history on this computer says no account's name, so it is not shown.
    pub unowned_history: bool,
}
