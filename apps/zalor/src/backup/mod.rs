//! Backup and restore inside the app (Settings, Sync & backup).
//!
//! Two things, both run on a thread of their own so the window never waits:
//!
//! 1. **Import a Zalo PC backup** (`ZDB4.0`, [`zalo_backup`]). The backup is decrypted with the
//!    private key the official app asks for, the text messages are read out of its databases
//!    ([`zalo_backup::messages`]), merged into the signed-in account's
//!    `imported-history/<uid>.json` in the data directory and shown in its conversations at once.
//!    The file is read again whenever that account is signed in
//!    ([`BackupRunner::follow_account`]), and for no other. Only text is imported.
//!    `imported-history.json`, which earlier versions wrote, does not say whose it is: it goes to
//!    the account its messages identify ([`History::owner`](history::History::owner)), else it stays hidden until a user
//!    claims it in Settings. It is never deleted unless its messages are first saved elsewhere.
//! 2. **Export and restore zalor's own data**, of the signed-in account only
//!    ([`scope`]): its chat cache (`chat-cache/<uid>.json`), imported history,
//!    composer drafts (`drafts/<uid>.json`), own stickers and what is kept with them
//!    (`own-stickers/<uid>.json`, `my-stickers/<uid>.json`), when asked the message history
//!    (`message-history/<uid>.json`, the newest [`HISTORY_BUDGET`] bytes), its mutes and the like (`accounts/<uid>.json`) and
//!    `settings.json` without other accounts' parts,
//!    in one gzip-compressed JSON file ([`write_archive`](archive::write_archive), [`read_archive`](archive::read_archive)). An archive of an
//!    earlier version, which holds every account, restores the signed-in one's part only. The login session and everything else in the data directory are never put
//!    in it. The other per-account caches (`list-cache`, `settings-cache`, `sticker-store`,
//!    `search-index`, `download-index`, `queues`, the media cache) are derived from the server or
//!    from this machine's files and are rebuilt by the next sign-in, so they stay out: restoring a
//!    stale copy would only delay their version checks, and the download index points at paths
//!    that do not exist on another computer.
//!
//! The pieces that touch no window or model ([`History`](history::History), the archive) are plain functions and
//! have their own tests.

mod archive;
mod history;
mod runner;
mod scope;

pub use archive::Dirs;
pub use history::{history_path, load_history, others_old_history};
pub use runner::BackupRunner;

/// The imported history of earlier versions, which has no owner, in the data directory.
pub const HISTORY_FILE: &str = "imported-history.json";
/// The imported histories by account.
pub(crate) const HISTORY_DIR: &str = "imported-history";
/// The chat cache's file name ([`crate::cache`]).
pub(crate) const CACHE_FILE: &str = "chat-cache.json";
/// The per-account chat caches' directory in the data directory ([`crate::cache::path_for`]).
pub(crate) const CACHE_DIR: &str = "chat-cache";
/// The per-account composer drafts ([`crate::real`]'s `draft_store`): unlike the derived caches
/// they cannot be rebuilt, so the archive holds them.
pub(crate) const DRAFTS_DIR: &str = "drafts";
/// The person's GIF favourites, hidden sticker sets and the like ([`crate::real`]'s
/// `my_stickers`), and the pictures of the stickers they made: neither can be rebuilt.
pub(crate) const MY_STICKERS_DIR: &str = "my-stickers";
pub(crate) const OWN_STICKERS_DIR: &str = "own-stickers";
/// The message history's name in an archive (`message-history/<uid>.json`). On disk it is a
/// folder of its own, so this entry is read and restored through [`crate::cache::history`].
pub(crate) const MESSAGES_DIR: &str = "message-history";
/// The most history an export takes, newest first; the archive is put together in memory.
pub(crate) const HISTORY_BUDGET: usize = 128 * 1024 * 1024;

/// What the backup tests share.
#[cfg(test)]
mod testing {
    use std::fs;
    use std::path::PathBuf;

    use zalo_backup::Entry;

    use super::history::{History, StoredMessage};

    /// The fixture `crates/zalo-backup/tests/fixtures/msg.db`: a `SQLite` file with 400 text
    /// messages (two conversations), one very long one and one blank one.
    pub(super) const FIXTURE: &[u8] =
        include_bytes!("../../../../crates/zalo-backup/tests/fixtures/msg.db");

    pub(super) fn backup_file(key: &str) -> Vec<u8> {
        zalo_backup::build(
            &[
                Entry {
                    name: "msg.db".into(),
                    data: FIXTURE.to_vec(),
                },
                Entry {
                    name: "readme.txt".into(),
                    data: b"x".to_vec(),
                },
            ],
            key,
        )
    }

    pub(super) fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zalor-backup-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    pub(super) fn message(id: &str, sender: &str) -> StoredMessage {
        StoredMessage {
            id: id.into(),
            sender: sender.into(),
            ts_ms: 1,
            text: "private".into(),
        }
    }

    pub(super) fn history(chats: &[(&str, &[&str])]) -> History {
        let conversations = chats.iter().map(|(chat, senders)| {
            let messages = senders.iter().enumerate();
            let messages = messages.map(|(n, s)| message(&format!("{chat}-{n}"), s));
            ((*chat).to_owned(), messages.collect())
        });
        History {
            version: 1,
            conversations: conversations.collect(),
        }
    }
}

#[cfg(test)]
mod tests;
