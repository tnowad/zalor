//! What the "Data & storage" page and the app say to each other: the page sends a
//! [`StorageRequest`] through [`crate::DesktopHooks::storage_request`] and shows the
//! [`StorageStatus`] the app reports through [`crate::DesktopHooks::storage_status`]. Scanning and
//! deleting run on the app's own thread; the page never touches the disk.

use zalor_model::ConvId;
use zalor_model::storage::{MediaType, StorageReport};

/// A job the user asked for. `account` is the signed-in account's id: its data is the "current"
/// data, everything else is "other accounts".
#[derive(Clone, PartialEq, Eq)]
pub struct StorageRequest {
    pub account: String,
    pub job: StorageJob,
}

#[derive(Clone, PartialEq, Eq)]
pub enum StorageJob {
    /// Measure everything ("Refresh").
    Scan,
    /// Clear the cache (`STR_RESMGMT_CLEAN_CACHE`).
    ClearCache,
    /// Delete the downloaded photos, videos, files and voice messages of these conversations.
    /// Messages stay (`STR_RESMGMT_DELETE_RES_NOTE`).
    ClearConversations {
        convs: Vec<ConvId>,
        types: Vec<MediaType>,
    },
    /// Delete these downloaded files, named by their URL (the item review list).
    DeleteItems(Vec<String>),
    /// Delete duplicates found by the gallery: of each group at least one readable copy stays,
    /// checked at the moment of deleting.
    DeleteCopies(Vec<CopyGroup>),
    /// Remove the data of the accounts that signed in here before (`STR_RESMGMT_CLEAN_OTHER_*`).
    ClearOtherAccounts,
    /// Delete the message history kept on this device, with the copies synced from the phone.
    /// The newest messages of each chat stay in the chat cache.
    ClearHistory,
    /// The key of what is encrypted here is gone: set that aside, never delete it, and make a
    /// new key. The user was asked.
    StartOver,
    /// Delete every file downloaded or opened from chats; files the user saved stay.
    ClearDownloads,
    /// The user chose these limits for the message history.
    HistoryLimits(zalor_model::storage::HistoryKeep),
}

// Without the account and the chats named.
zalo_redact::redacted_debug!(
    struct StorageRequest {}
);
zalo_redact::redacted_debug!(
    enum StorageJob {
        Scan,
        ClearCache,
        ClearConversations,
        DeleteItems,
        DeleteCopies,
        ClearOtherAccounts,
        ClearHistory,
        StartOver,
        ClearDownloads,
        HistoryLimits,
    }
);

/// Look-alike downloads to remove, and the ones of the same group that are meant to stay.
#[derive(Clone, PartialEq, Eq)]
pub struct CopyGroup {
    /// Said to be the same file contents.
    pub exact: bool,
    pub remove: Vec<String>,
    pub keep: Vec<String>,
}

zalo_redact::redacted_debug!(struct CopyGroup { exact });

/// Downloads that were to be removed and are still there, by their URL.
#[derive(Clone, PartialEq, Eq)]
pub struct LeftFiles(pub Vec<String>);

// Without the addresses.
zalo_redact::redacted_debug!(
    struct LeftFiles {}
);

/// How a finished clean-up ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageOutcome {
    /// `bytes` were freed (`STR_RESMGMT_CLEAN_CACHE_SUCCESS`, `..._CLEAR_OTHER_ACCOUNTS_SUCCESS`).
    Cleared { job: StorageJobKind, bytes: u64 },
    /// The history stays: an export or a backup is reading it.
    HistoryInUse,
    /// What a lost key had sealed was set aside, and there is a new key.
    StartedOver,
    /// Some of the named downloads were removed, the others are still on this device.
    Partly {
        removed: usize,
        left: LeftFiles,
        detail: String,
    },
    /// Something could not be deleted (`STR_RESMGMT_CLEAN_CACHE_FAIL`).
    Failed { job: StorageJobKind, detail: String },
}

/// [`StorageJob`] without its data, for outcomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageJobKind {
    Cache,
    Conversations,
    OtherAccounts,
    History,
}

/// What the app is doing for the page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageStatus {
    /// A job runs: the buttons are off and "Calculating..." shows.
    pub busy: bool,
    /// The last scan. Kept until the next one finishes.
    pub report: Option<StorageReport>,
    /// Whose data [`Self::report`] measures; empty before the first scan.
    pub account: String,
    /// How the last clean-up ended, until the user starts another job.
    pub outcome: Option<StorageOutcome>,
}
