//! The synced history on disk: one JSON file per conversation (0600, in a 0700 directory) under
//! `<data_dir>/history/<uid>/`, named `u_<uid>.json` or `g_<group id>.json`. A new sync merges
//! into what is there (deduplicated by message id).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::convert::{RECALLED_MSG_TYPE, apply_recalls, mark_recalled};
use super::run::{SyncResult, SyncedConversation, SyncedMessage};
use crate::error::{Error, Result};
use crate::session::{data_dir, write_private};

/// Directory inside the data directory.
pub const HISTORY_DIR: &str = "history";
const FILE_VERSION: u32 = 1;

/// One conversation as stored.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredConversation {
    pub version: u32,
    pub group: bool,
    /// The peer uid or group id.
    pub thread_id: String,
    pub partition: String,
    #[serde(default)]
    pub global_id: String,
    pub last_ts: u64,
    /// When the last sync wrote it (ms).
    pub synced_at: u64,
    /// The phone's `respondedByMe` for the conversation: the account wrote in it. 1-1 chats with
    /// non-friends that the account never answered go to the strangers row of the chat list.
    /// `false` in files written before it was stored.
    #[serde(default)]
    pub responded_by_me: bool,
    /// Oldest first.
    pub messages: Vec<SyncedMessage>,
}

zalo_redact::redacted_debug!(struct StoredConversation { version, group, last_ts, synced_at, responded_by_me });

impl StoredConversation {
    /// As a [`SyncedConversation`] (for [`super::to_group_msg`]).
    pub fn to_synced(&self) -> SyncedConversation {
        SyncedConversation {
            partition: self.partition.clone(),
            global_id: self.global_id.clone(),
            group: self.group,
            thread_id: Some(self.thread_id.clone()),
            last_ts: self.last_ts,
            last_msg_id: self
                .messages
                .last()
                .map_or_else(|| "0".to_owned(), |m| m.msg_id.clone()),
            responded_by_me: self.responded_by_me,
            messages: self.messages.clone(),
        }
    }
}

/// Removes what was made from a conversation's file (the app's search signature beside it):
/// it must not outlive what is taken out of the file.
fn drop_signature(path: &Path) {
    drop(fs::remove_file(path.with_extension("idx")));
}

/// Writes a conversation's file anew.
fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    drop_signature(path);
    write_private(path, bytes)
}

/// The synced conversations of one account.
#[derive(Debug, Clone)]
pub struct HistoryStore {
    dir: PathBuf,
}

/// A file-name-safe form of an id: kept as is when it is `[A-Za-z0-9-]`, else hex.
fn safe(id: &str) -> String {
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        id.to_owned()
    } else {
        id.bytes().fold("x".to_owned(), |mut out, b| {
            use std::fmt::Write as _;
            let _ = write!(out, "{b:02x}");
            out
        })
    }
}

impl HistoryStore {
    /// The store in `dir`.
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// `<data_dir>/history/<uid>`.
    pub fn default_dir(uid: &str) -> Result<PathBuf> {
        Ok(Self::dir_in(&data_dir()?, uid))
    }

    /// `<root>/history/<uid>`.
    pub fn dir_in(root: &Path, uid: &str) -> PathBuf {
        root.join(HISTORY_DIR).join(safe(uid))
    }

    pub fn at_default_path(uid: &str) -> Result<Self> {
        Ok(Self::open(Self::default_dir(uid)?))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, group: bool, thread_id: &str) -> PathBuf {
        let prefix = if group { "g" } else { "u" };
        self.dir.join(format!("{prefix}_{}.json", safe(thread_id)))
    }

    /// The stored conversation, if any.
    pub fn load(&self, group: bool, thread_id: &str) -> Result<Option<StoredConversation>> {
        let path = self.path(group, thread_id);
        match fs::read(&path) {
            Ok(bytes) => {
                let mut c: StoredConversation = serde_json::from_slice(&bytes)?;
                // Files written before recalls were applied still hold their text.
                apply_recalls(&mut c.messages);
                Ok((c.version == FILE_VERSION).then_some(c))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Every stored conversation, newest activity first. Unreadable files are skipped.
    pub fn list(&self) -> Result<Vec<StoredConversation>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match fs::read(&path)
                .map_err(Error::from)
                .and_then(|b| serde_json::from_slice::<StoredConversation>(&b).map_err(Error::from))
            {
                Ok(mut c) if c.version == FILE_VERSION => {
                    apply_recalls(&mut c.messages);
                    out.push(c);
                }
                Ok(_) => {}
                Err(e) => log::warn!(
                    "sync2: skipping unreadable history file: {}",
                    zalo_redact::scrub(&e.to_string())
                ),
            }
        }
        out.sort_by_key(|c| std::cmp::Reverse(c.last_ts));
        Ok(out)
    }

    /// Merges the resolved conversations of `result` into the store. Returns how many
    /// conversations were written and how many messages were new.
    pub fn save(&self, result: &SyncResult, now_ms: u64) -> Result<(usize, usize)> {
        let mut written = 0;
        let mut added = 0;
        for conv in &result.conversations {
            let Some(thread_id) = &conv.thread_id else {
                continue;
            };
            let mut stored = self
                .load(conv.group, thread_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| StoredConversation {
                    version: FILE_VERSION,
                    group: conv.group,
                    thread_id: thread_id.clone(),
                    partition: conv.partition.clone(),
                    global_id: conv.global_id.clone(),
                    last_ts: 0,
                    synced_at: 0,
                    responded_by_me: false,
                    messages: Vec::new(),
                });
            let mut by_key: BTreeMap<String, SyncedMessage> =
                stored.messages.drain(..).map(|m| (m.key(), m)).collect();
            for m in &conv.messages {
                match by_key.get_mut(&m.key()) {
                    // A recall is final: a later copy of the original does not undo it.
                    Some(old) if old.msg_type == RECALLED_MSG_TYPE => {}
                    Some(old) => old.clone_from(m),
                    None => {
                        by_key.insert(m.key(), m.clone());
                        added += 1;
                    }
                }
            }
            stored.messages = by_key.into_values().collect();
            stored
                .messages
                .sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.key().cmp(&b.key())));
            // A recall synced now may point at a message stored by an earlier sync.
            apply_recalls(&mut stored.messages);
            stored.partition.clone_from(&conv.partition);
            stored.global_id.clone_from(&conv.global_id);
            stored.last_ts = stored
                .last_ts
                .max(conv.last_ts)
                .max(stored.messages.last().map_or(0, |m| m.ts));
            stored.synced_at = now_ms;
            stored.responded_by_me |= conv.responded_by_me;
            if stored.messages.is_empty() && stored.last_ts == 0 {
                continue;
            }
            let bytes = serde_json::to_vec(&stored)?;
            replace(&self.path(conv.group, thread_id), &bytes)?;
            written += 1;
        }
        Ok((written, added))
    }

    /// Drops the messages no newer than `until_ms` from every conversation; a file left with
    /// nothing that new goes. A file that is no conversation (a damaged one, what an
    /// interrupted write left) goes when it was last written by then.
    pub fn forget_until(&self, until_ms: u64) -> Result<()> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let until = std::time::UNIX_EPOCH + std::time::Duration::from_millis(until_ms);
        for entry in entries {
            let path = entry?.path();
            // A search signature is made again from what is kept. It may be gone already:
            // rewriting its conversation removes it.
            if path.extension().is_some_and(|e| e == "idx") {
                drop(fs::remove_file(&path));
                continue;
            }
            let conversation = path
                .extension()
                .is_some_and(|e| e == "json")
                .then(|| fs::read(&path))
                .transpose()?
                .and_then(|bytes| serde_json::from_slice::<StoredConversation>(&bytes).ok());
            let Some(mut stored) = conversation else {
                if fs::symlink_metadata(&path)?.modified()? <= until {
                    fs::remove_file(&path)?;
                }
                continue;
            };
            let before = stored.messages.len();
            stored.messages.retain(|m| m.ts > until_ms);
            if stored.messages.is_empty() && stored.last_ts <= until_ms {
                drop_signature(&path);
                fs::remove_file(&path)?;
            } else if stored.messages.len() < before {
                replace(&path, &serde_json::to_vec(&stored)?)?;
            }
        }
        // Stays while something is in it.
        let _ = fs::remove_dir(&self.dir);
        Ok(())
    }

    /// Drops the stored messages that disappeared: those whose `meta.ttl` (disappearing messages,
    /// milliseconds) has run out at `now_ms` (the PC's `filterDBMessage`, which compares
    /// `ttl + time` with the clock on every read), and those named in `ids` (message keys) when
    /// given. Returns how many were removed. Only a conversation that changed is rewritten.
    pub fn prune_vanished(
        &self,
        group: bool,
        thread_id: &str,
        ids: &[String],
        now_ms: u64,
    ) -> Result<usize> {
        let Some(mut stored) = self.load(group, thread_id)? else {
            return Ok(0);
        };
        let before = stored.messages.len();
        stored.messages.retain(|m| !m.vanished(ids, now_ms));
        let removed = before - stored.messages.len();
        if removed > 0 {
            replace(&self.path(group, thread_id), &serde_json::to_vec(&stored)?)?;
        }
        Ok(removed)
    }

    /// Forgets what the message with `key` held, after it was recalled (`recalled`: its line
    /// stays, as a recalled one) or deleted for this account (the line goes). Returns whether
    /// anything changed.
    pub fn retract(&self, group: bool, thread_id: &str, key: &str, recalled: bool) -> Result<bool> {
        let Some(mut stored) = self.load(group, thread_id)? else {
            return Ok(false);
        };
        let Some(at) = stored.messages.iter().position(|m| m.key() == key) else {
            return Ok(false);
        };
        if !recalled {
            stored.messages.remove(at);
        } else if stored.messages[at].msg_type == RECALLED_MSG_TYPE {
            return Ok(false);
        } else {
            mark_recalled(&mut stored.messages[at]);
        }
        replace(&self.path(group, thread_id), &serde_json::to_vec(&stored)?)?;
        Ok(true)
    }

    /// [`Self::prune_vanished`] on every stored conversation.
    pub fn prune_all_vanished(&self, now_ms: u64) -> Result<usize> {
        let mut removed = 0;
        for c in self.list()? {
            removed += self.prune_vanished(c.group, &c.thread_id, &[], now_ms)?;
        }
        Ok(removed)
    }

    /// Drops the stored messages named in `ids` (message keys) and those sent up to `up_to`
    /// (ms): what was recalled or deleted must not stay on the disk. Returns how many went.
    pub fn remove(
        &self,
        group: bool,
        thread_id: &str,
        ids: &[String],
        up_to: u64,
    ) -> Result<usize> {
        let Some(mut stored) = self.load(group, thread_id)? else {
            return Ok(0);
        };
        let before = stored.messages.len();
        stored
            .messages
            .retain(|m| m.ts > up_to && !ids.contains(&m.key()));
        let removed = before - stored.messages.len();
        if removed > 0 {
            replace(&self.path(group, thread_id), &serde_json::to_vec(&stored)?)?;
        }
        Ok(removed)
    }

    /// Deletes the account's stored history (logout).
    pub fn clear(&self) -> Result<()> {
        match fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}
