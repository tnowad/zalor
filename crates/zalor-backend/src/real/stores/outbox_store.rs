//! The outbox on disk: what was sent and has not reached the server yet, per account.
//!
//! `outbox/<uid>.json` (0600) lists the queue in sending order; the pictures and files of queued
//! messages are copied to `outbox/<uid>/<local id>/<name>`, so that they can still go after the
//! original was moved, or was only a pasted picture or an Android share's temporary copy.
//! Sign-out removes both ([`crate::real::files::sign_out`]); another account never reads them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zalor_model::{
    BankCard, GifItem, OutLink, Quote, RichText, StickerInfo, StickerSource, Urgency,
};

/// The directory of the files, in the data directory.
pub(crate) const DIR: &str = "outbox";

/// Files larger than this are not copied: the queue keeps their path.
pub(in crate::real) const MAX_COPY_BYTES: u64 = 100 * 1024 * 1024;

fn plain(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `<root>/outbox/<uid>.json`; `None` for a uid that is not a plain id (never a path).
pub(in crate::real) fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    plain(uid).then(|| root.join(DIR).join(format!("{uid}.json")))
}

/// `<root>/outbox/<uid>/`, where the account's queued files are copied.
pub(in crate::real) fn files_dir(root: &Path, uid: &str) -> Option<PathBuf> {
    plain(uid).then(|| root.join(DIR).join(uid))
}

/// Where a queued message stands, as kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::real) enum Saved {
    Waiting,
    /// Being sent. Found on disk at a start, the answer was lost.
    Sending,
    Unconfirmed,
    Held,
    Failed(String),
}

/// A picture or file of a queued message.
#[derive(Clone, Serialize, Deserialize)]
pub(in crate::real) struct QueuedFile {
    pub local_id: u64,
    pub name: String,
    pub size: u64,
    /// The copy, or the original when it is too large to copy.
    pub path: PathBuf,
    /// It was bytes in memory (pasted, a screenshot, a recording), not a file the user picked.
    pub pasted: bool,
    /// Pixel size of a picture or video (0 when unknown).
    pub width: u32,
    pub height: u32,
}

/// What to send.
#[derive(Clone, Serialize, Deserialize)]
pub(in crate::real) enum Payload {
    Text(String),
    Rich {
        text: RichText,
        quote: Option<Quote>,
        urgency: Option<Urgency>,
    },
    Sticker {
        sticker: StickerInfo,
        source: StickerSource,
    },
    Photos {
        files: Vec<QueuedFile>,
        hd: bool,
    },
    Files(Vec<QueuedFile>),
    Videos(Vec<QueuedFile>),
    Voice {
        file: QueuedFile,
        duration_ms: u32,
    },
    ContactCard {
        contact: String,
    },
    BankCard(BankCard),
    Link {
        text: RichText,
        link: OutLink,
    },
    Gif(GifItem),
}

impl Payload {
    pub(in crate::real) fn files(&self) -> &[QueuedFile] {
        match self {
            Self::Photos { files, .. } | Self::Files(files) | Self::Videos(files) => files,
            Self::Voice { file, .. } => std::slice::from_ref(file),
            _ => &[],
        }
    }

    pub(in crate::real) fn files_mut(&mut self) -> &mut [QueuedFile] {
        match self {
            Self::Photos { files, .. } | Self::Files(files) | Self::Videos(files) => files,
            Self::Voice { file, .. } => std::slice::from_mut(file),
            _ => &mut [],
        }
    }
}

/// One queued send.
#[derive(Clone, Serialize, Deserialize)]
pub(in crate::real) struct Item {
    pub conv: String,
    /// The `clientId`s it is sent with: one, or one per file of a batch.
    pub ids: Vec<u64>,
    pub queued_at: i64,
    /// Since when it counts as waiting (moved on when the user says "send").
    pub waiting_since: i64,
    /// The chat was known as encrypted when it was written: it never goes in the clear.
    pub encrypted: bool,
    /// It had to wait, so it goes in turn and at a measured pace.
    pub backlog: bool,
    pub state: Saved,
    pub payload: Payload,
}

/// The stored queue; empty when the file is missing or unreadable.
pub(in crate::real) fn load(root: &Path, uid: &str) -> Vec<Item> {
    let Some(path) = path(root, uid) else {
        return Vec::new();
    };
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            log::warn!(
                "the outbox {} is not valid: {}",
                path.display(),
                zalo_redact::scrub(&e.to_string())
            );
            Vec::new()
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            log::warn!("cannot read the outbox: {}", e.kind());
            Vec::new()
        }
    }
}

/// Writes the queue (synced: it is what stops a second send after a power cut), removing the
/// file when the queue is empty.
pub(in crate::real) fn save(root: &Path, uid: &str, items: &[Item]) {
    let Some(path) = path(root, uid) else {
        return;
    };
    if items.is_empty() {
        if let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("cannot remove the outbox: {}", e.kind());
        }
        return;
    }
    let result = serde_json::to_vec(items)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, true).map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the outbox: {e}");
    }
}

/// Removes the copies of the message `local_id`.
pub(in crate::real) fn remove_copies(root: &Path, uid: &str, local_id: u64) {
    if let Some(dir) = files_dir(root, uid)
        && let Err(e) = fs::remove_dir_all(dir.join(local_id.to_string()))
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove a queued file: {}", e.kind());
    }
}

/// Removes the copies of messages that are no longer queued (a kill can leave some).
pub(in crate::real) fn sweep(root: &Path, uid: &str, items: &[Item]) {
    let Some(entries) = files_dir(root, uid).and_then(|d| fs::read_dir(d).ok()) else {
        return;
    };
    for entry in entries.flatten() {
        let kept = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|id| items.iter().any(|i| i.ids.contains(&id)));
        if !kept && let Err(e) = fs::remove_dir_all(entry.path()) {
            log::warn!("cannot remove a queued file: {}", e.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64) -> Item {
        Item {
            conv: "u:7".into(),
            ids: vec![id],
            queued_at: 5,
            waiting_since: 5,
            encrypted: false,
            backlog: false,
            state: Saved::Waiting,
            payload: Payload::Text("xin chào".into()),
        }
    }

    #[test]
    fn per_account_private_and_removed_when_empty() {
        let dir = zalo_client::testing::TempDir::new("outbox-store");
        let root = dir.path();
        assert!(load(root, "1").is_empty());
        save(root, "1", &[item(1), item(2)]);
        assert_eq!(load(root, "1").len(), 2);
        assert!(load(root, "2").is_empty(), "per account");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path(root, "1").unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "private");
        }
        for id in [1, 9] {
            fs::create_dir_all(files_dir(root, "1").unwrap().join(id.to_string())).unwrap();
        }
        sweep(root, "1", &load(root, "1"));
        assert!(files_dir(root, "1").unwrap().join("1").exists());
        assert!(!files_dir(root, "1").unwrap().join("9").exists());
        save(root, "1", &[]);
        assert!(!path(root, "1").unwrap().exists());
        assert!(path(root, "../x").is_none() && files_dir(root, "a/b").is_none());
    }
}
