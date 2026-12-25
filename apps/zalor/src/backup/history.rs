//! The history imported from a Zalo PC backup: its files, one per account.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zalo_backup::BackupError;
use zalo_backup::messages::Extracted;
use zalor_model::{
    ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId,
    Reactions, Timestamp, UserId,
};
use zalor_ui::BackupOutcome;

use super::{HISTORY_DIR, HISTORY_FILE};

/// Messages per `HistoryLoaded` event when the history is put into the model.
const CHUNK: usize = 500;

// ---- imported history ------------------------------------------------------------------------

/// One imported message.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: String,
    pub sender: String,
    pub ts_ms: i64,
    pub text: String,
}

zalo_redact::redacted_debug!(struct StoredMessage { ts_ms });

/// The messages imported from backups, by conversation id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub version: u32,
    pub conversations: BTreeMap<String, Vec<StoredMessage>>,
}

impl History {
    /// Adds what a backup holds; messages already there (same id) are kept once. Returns how
    /// many were new.
    pub fn merge(&mut self, found: &Extracted) -> usize {
        self.version = 1;
        let mut added = 0;
        for message in &found.messages {
            let list = self
                .conversations
                .entry(message.conversation.clone())
                .or_default();
            if list.iter().any(|m| m.id == message.id) {
                continue;
            }
            list.push(StoredMessage {
                id: message.id.clone(),
                sender: message.sender.clone(),
                ts_ms: message.ts_ms,
                text: message.text.clone(),
            });
            added += 1;
        }
        for list in self.conversations.values_mut() {
            list.sort_by(|a, b| (a.ts_ms, &a.id).cmp(&(b.ts_ms, &b.id)));
        }
        added
    }

    /// Adds the messages of `other` that are not here yet.
    pub fn absorb(&mut self, other: &Self) {
        self.version = 1;
        for (conversation, messages) in &other.conversations {
            let list = self.conversations.entry(conversation.clone()).or_default();
            let known: BTreeSet<&str> = list.iter().map(|m| m.id.as_str()).collect();
            let new: Vec<StoredMessage> = messages
                .iter()
                .filter(|m| !known.contains(m.id.as_str()))
                .cloned()
                .collect();
            list.extend(new);
            list.sort_by(|a, b| (a.ts_ms, &a.id).cmp(&(b.ts_ms, &b.id)));
        }
    }

    /// The account the messages were imported from, when they show it beyond doubt. In a
    /// 1-1 chat the other person writes under the chat's own id, so anyone else writing there
    /// is the account; group ids are never senders. `None` when no chat shows it, or two
    /// accounts do.
    pub fn owner(&self) -> Option<String> {
        let mut found = BTreeSet::new();
        for (conversation, messages) in &self.conversations {
            if messages.iter().any(|m| m.sender == *conversation) {
                found.extend(
                    messages
                        .iter()
                        .map(|m| m.sender.as_str())
                        // Zalo writes "0" for "me" in places: that names nobody.
                        .filter(|s| *s != conversation && !s.is_empty() && *s != "0"),
                );
            }
        }
        (found.len() == 1)
            .then(|| found.pop_first().map(str::to_owned))
            .flatten()
    }

    pub fn message_count(&self) -> usize {
        self.conversations.values().map(Vec::len).sum()
    }

    /// The events that put this history into a model: the conversations it does not know, then
    /// the messages, in chunks.
    pub fn events(&self, known_name: impl Fn(&str) -> String) -> Vec<ClientEvent> {
        let mut events = Vec::new();
        let conversations: Vec<Conversation> = self
            .conversations
            .keys()
            .map(|id| {
                Conversation::new(
                    ConvId::new(id.as_str()),
                    ConversationKind::Direct {
                        peer: UserId::new(id.as_str()),
                    },
                    known_name(id),
                )
            })
            .collect();
        events.push(ClientEvent::ConversationsDiscovered(conversations));
        for (id, list) in &self.conversations {
            for chunk in list.chunks(CHUNK) {
                events.push(ClientEvent::HistoryLoaded {
                    conv: ConvId::new(id.as_str()),
                    messages: chunk.iter().map(incoming).collect(),
                    has_older: false,
                });
            }
        }
        events
    }
}

fn incoming(m: &StoredMessage) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("zdb:{}", m.id)),
        local_id: None,
        sender: UserId::new(m.sender.as_str()),
        ts: Timestamp(m.ts_ms),
        body: MessageBody::Text(m.text.clone()),
        reactions: Reactions::default(),
    }
}

/// `<data dir>/imported-history.json`.
pub fn history_path(data_dir: &Path) -> PathBuf {
    data_dir.join(HISTORY_FILE)
}

/// The imported history of earlier versions, when its messages show it is not `account`'s:
/// whose it is and its file, for Settings, Data & storage ([`zalor_backend::storage`]).
pub fn others_old_history(data_dir: &Path, account: &str) -> Option<(String, PathBuf)> {
    let path = history_path(data_dir);
    let owner = load_history(&path).ok()?.owner()?;
    (owner != account && account_history_path(data_dir, &owner).is_some()).then_some((owner, path))
}

/// `<data dir>/imported-history/<uid>.json`; `None` for a uid that is not a plain id.
pub fn account_history_path(data_dir: &Path, uid: &str) -> Option<PathBuf> {
    crate::cache::path_for(Path::new(""), uid)?;
    Some(data_dir.join(HISTORY_DIR).join(format!("{uid}.json")))
}

/// Reads an imported history: empty when there is none. A file that cannot be read is an error,
/// so that nothing is written over it.
pub fn load_history(path: &Path) -> io::Result<History> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
            io::Error::other(format!(
                "not an imported history: {}",
                zalo_redact::scrub(&e.to_string())
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(History::default()),
        Err(e) => Err(e),
    }
}

pub fn save_history(path: &Path, history: &History) -> io::Result<()> {
    let bytes = serde_json::to_vec(history).map_err(io::Error::other)?;
    // Synced: moving a history removes the old file next, and this is then its only copy.
    zalo_client::session::write_private_with(path, &bytes, true).map_err(io::Error::other)
}

/// Moves the history without an owner into that of `uid`: removed only once saved there.
pub(super) fn adopt_unowned(data_dir: &Path, uid: &str) -> io::Result<()> {
    let unowned = history_path(data_dir);
    let Some(path) = account_history_path(data_dir, uid) else {
        return Err(io::Error::other("not an account id"));
    };
    let mut history = load_history(&path)?;
    history.absorb(&load_history(&unowned)?);
    save_history(&path, &history)?;
    fs::remove_file(unowned)
}

/// Removes the history of earlier versions that names no account; one that does stays.
pub(super) fn delete_unowned_history(data_dir: &Path) -> io::Result<()> {
    let path = history_path(data_dir);
    if load_history(&path)?.owner().is_some() {
        return Ok(());
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The history to show to `uid`, and whether there is one that nothing assigns to anybody.
pub(super) fn history_of(data_dir: &Path, uid: &str) -> (History, bool) {
    let warn = |e: io::Error| {
        log::warn!("cannot read the imported history: {e}");
        History::default()
    };
    let unowned = load_history(&history_path(data_dir)).unwrap_or_else(warn);
    let owner = unowned.owner();
    if owner.as_deref() == Some(uid)
        && let Err(e) = adopt_unowned(data_dir, uid)
    {
        log::warn!("cannot assign the imported history: {e}");
    }
    let own = account_history_path(data_dir, uid)
        .map(|path| load_history(&path).unwrap_or_else(warn))
        .unwrap_or_default();
    (own, owner.is_none() && unowned.message_count() > 0)
}

/// Reads a Zalo PC backup into `history`. Returns `(new messages, conversations touched,
/// whether a table was too long to be read whole)`.
pub fn import_zalo(
    bytes: &[u8],
    key: &str,
    history: &mut History,
    mut step: impl FnMut(&'static str, f32),
) -> Result<(usize, usize, bool), BackupOutcome> {
    step("backup.step_decrypt", 0.1);
    let found = zalo_backup::messages::extract_from_backup(bytes, key, |name| {
        log::debug!("backup: reading {name}");
    })
    .map_err(|e| match e {
        BackupError::BadMagic | BackupError::BadCiphertext => BackupOutcome::WrongKeyOrFile,
        BackupError::NoDatabase => BackupOutcome::NothingFound,
        BackupError::TooLarge { size, limit } => BackupOutcome::TooLarge { size, limit },
        other => BackupOutcome::Failed(other.to_string()),
    })?;
    step("backup.step_read", 0.6);
    if found.messages.is_empty() {
        return Err(BackupOutcome::NothingFound);
    }
    let conversations: BTreeSet<&str> = found
        .messages
        .iter()
        .map(|m| m.conversation.as_str())
        .collect();
    let touched = conversations.len();
    let added = history.merge(&found);
    Ok((added, touched, found.cut))
}

#[cfg(test)]
mod tests {
    use zalo_backup::Entry;

    use super::*;
    use crate::backup::testing::{backup_file, history, temp};

    #[test]
    fn importing_the_fixture_backup_reads_every_text_message() {
        let mut history = History::default();
        let mut steps = Vec::new();
        let (added, conversations, _) =
            import_zalo(&backup_file("secret"), "SECRET", &mut history, |s, f| {
                steps.push((s, f));
            })
            .unwrap();
        assert_eq!((added, conversations), (401, 2));
        assert_eq!(history.message_count(), 401);
        assert_eq!(history.conversations["g-77"].len(), 80);
        assert_eq!(history.conversations["1001"].len(), 321);
        // Steps run in order, as language keys, and the fraction only grows.
        assert_eq!(steps[0].0, "backup.step_decrypt");
        assert!(steps.windows(2).all(|w| w[0].1 <= w[1].1));
        // The same backup again adds nothing.
        let (again, _, _) =
            import_zalo(&backup_file("secret"), "secret", &mut history, |_, _| {}).unwrap();
        assert_eq!(again, 0);
        assert_eq!(history.message_count(), 401);
    }

    #[test]
    fn a_wrong_key_or_a_foreign_file_is_reported() {
        let mut history = History::default();
        let err =
            import_zalo(&backup_file("secret"), "other", &mut history, |_, _| {}).unwrap_err();
        assert_eq!(err, BackupOutcome::WrongKeyOrFile);
        let err =
            import_zalo(b"not a backup at all, no", "k", &mut history, |_, _| {}).unwrap_err();
        assert_eq!(err, BackupOutcome::WrongKeyOrFile);
        // A backup with no database in it.
        let empty = zalo_backup::build(
            &[Entry {
                name: "a.txt".into(),
                data: b"hi".to_vec(),
            }],
            "k",
        );
        let err = import_zalo(&empty, "k", &mut history, |_, _| {}).unwrap_err();
        assert_eq!(err, BackupOutcome::NothingFound);
        assert_eq!(history.message_count(), 0);
    }

    #[test]
    fn the_history_file_round_trips() {
        let dir = temp("history");
        let path = history_path(&dir);
        assert_eq!(load_history(&path).unwrap(), History::default());
        let mut history = History::default();
        import_zalo(&backup_file("k"), "k", &mut history, |_, _| {}).unwrap();
        save_history(&path, &history).unwrap();
        assert_eq!(load_history(&path).unwrap(), history);
        fs::write(&path, b"{ nope").unwrap();
        assert!(load_history(&path).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_owner_of_a_history_is_who_answers_in_its_direct_chats() {
        let owner = |chats| history(chats).owner();
        let mine = Some("7".to_owned());
        assert_eq!(owner(&[("1", &["1", "7"]), ("g", &["2", "3"])]), mine);
        // Nobody answered, "me" is written "0", or only a group: no telling.
        assert_eq!(owner(&[("1", &["1"])]), None);
        assert_eq!(owner(&[("1", &["1", "0", ""])]), None);
        assert_eq!(owner(&[("g", &["7", "3"])]), None);
        // Two accounts' imports mixed together.
        assert_eq!(owner(&[("1", &["1", "7"]), ("2", &["2", "8"])]), None);
    }

    #[test]
    fn only_a_history_nobody_can_be_told_to_own_is_deleted() {
        let root = temp("delete-unowned");
        let path = history_path(&root);
        save_history(&path, &history(&[("1", &["1", "7"])])).unwrap();
        delete_unowned_history(&root).unwrap();
        assert!(path.exists(), "it has an owner");
        save_history(&path, &history(&[("9", &["9"])])).unwrap();
        delete_unowned_history(&root).unwrap();
        delete_unowned_history(&root).unwrap();
        assert!(!path.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
