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
/// Own quick messages, planned messages and words (`real/stores/writing_store.rs`).
pub const WRITING_DIR: &str = "writing";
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

/// A backed-up chat cache without the snoozes that were over before `now`, which are not to
/// ring when it is restored. What cannot be read is left as it is.
pub fn without_old_snoozes(cache: &mut Vec<u8>, now: zalor_model::Timestamp) {
    let Ok(mut whole) = serde_json::from_slice::<serde_json::Value>(cache) else {
        return;
    };
    let Some(kept) = whole.get_mut("arrangement") else {
        return;
    };
    let read: Result<zalor_model::organizer::arrange::Arrangement, _> =
        serde_json::from_value(kept.take());
    let Ok(mut arrangement) = read else {
        return;
    };
    arrangement.drop_overdue(now);
    if let Ok(value) = serde_json::to_value(&arrangement) {
        *kept = value;
        if let Ok(bytes) = serde_json::to_vec(&whole) {
            *cache = bytes;
        }
    }
}

#[cfg(test)]
mod snooze_tests {
    use super::*;

    #[test]
    fn only_the_overdue_snoozes_leave_a_restored_cache() {
        let mut cache =
            br#"{"kept": 1, "arrangement": {"snoozed": {"u:a": 5, "u:b": 50}}}"#.to_vec();
        without_old_snoozes(&mut cache, zalor_model::Timestamp(10));
        let read: serde_json::Value = serde_json::from_slice(&cache).unwrap();
        assert_eq!(read["kept"], 1);
        assert!(read["arrangement"]["snoozed"].get("u:a").is_none());
        assert_eq!(read["arrangement"]["snoozed"]["u:b"], 50);
        let mut other = b"not a cache".to_vec();
        without_old_snoozes(&mut other, zalor_model::Timestamp(10));
        assert_eq!(other, b"not a cache");
    }
}
