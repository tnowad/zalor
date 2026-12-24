//! zalor's own backups: the archive format ([`archive`]) and the backups made on a schedule
//! ([`auto`]). The desktop's import of Zalo PC backups and its manual export stay in
//! `apps/zalor`.

pub mod archive;
pub mod auto;

/// The imported history of earlier versions, which has no owner, in the data directory.
pub const HISTORY_FILE: &str = "imported-history.json";
/// The imported histories by account.
pub const HISTORY_DIR: &str = "imported-history";
/// The chat cache's file name of earlier versions ([`crate::cache`]).
pub const CACHE_FILE: &str = "chat-cache.json";
/// The per-account chat caches' directory in the data directory ([`crate::cache::path_for`]).
pub const CACHE_DIR: &str = "chat-cache";
/// The per-account composer drafts: unlike the derived caches they cannot be rebuilt, so the
/// archive holds them.
pub const DRAFTS_DIR: &str = "drafts";
/// The person's GIF favourites, hidden sticker sets and the like, and the pictures of the
/// stickers they made (`real/composer/my_stickers.rs`): neither can be rebuilt.
pub const MY_STICKERS_DIR: &str = "my-stickers";
pub const OWN_STICKERS_DIR: &str = "own-stickers";
/// The message history's name in an archive (`message-history/<uid>.json`). On disk it is a
/// folder of its own, so this entry is read and restored through [`crate::cache::history`].
pub const MESSAGES_DIR: &str = "message-history";

/// The newest message history a backup holds at most, in bytes: the archive is built in memory
/// and restoring one unpacks no more than 512 MB.
pub const HISTORY_BUDGET: usize = 128 * 1024 * 1024;
