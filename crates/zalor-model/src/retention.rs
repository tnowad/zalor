//! How long Zalo's servers keep a sent file for an account without paid cloud storage: 14 days,
//! and 7 for one over 100 MiB. Both clients apply the same rule to the send time (Zalo PC
//! `isValidFile` and `big_file_expire_limit`, Android's `ROLLED_MEDIA_THRESHOLD` and
//! `ROLLED_LARGE_MEDIA_THRESHOLD` defaults). The server can configure other values, which zalor
//! does not read, so this only words a warning and never blocks a download. Files of My
//! Documents are not subject to it.

use crate::ids::Timestamp;

/// Days a file is kept.
pub const KEEP_DAYS: u64 = 14;
/// Days a file over [`LARGE_FILE_BYTES`] is kept.
pub const LARGE_KEEP_DAYS: u64 = 7;
pub const LARGE_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// How many days a file of `size` bytes is kept.
pub fn keep_days(size: u64) -> u64 {
    if size > LARGE_FILE_BYTES {
        LARGE_KEEP_DAYS
    } else {
        KEEP_DAYS
    }
}

/// When a file of `size` bytes sent at `sent` stops being served.
pub fn expires_at(sent: Timestamp, size: u64) -> Timestamp {
    let kept = i64::try_from(keep_days(size) * 86_400_000).unwrap_or(i64::MAX);
    Timestamp(sent.millis().saturating_add(kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_files_are_kept_half_as_long() {
        let day = 86_400_000;
        assert_eq!(
            expires_at(Timestamp(0), LARGE_FILE_BYTES),
            Timestamp(14 * day)
        );
        assert_eq!(
            expires_at(Timestamp(0), LARGE_FILE_BYTES + 1),
            Timestamp(7 * day)
        );
    }

    #[test]
    fn downloads_of_earlier_sessions_are_reported_as_on_the_device() {
        let mut s = crate::State::new();
        s.apply(crate::ClientEvent::FilesOnDevice {
            files: vec![("https://f/a".into(), "/tmp/a".into())],
        });
        assert_eq!(s.downloaded_path("https://f/a"), Some("/tmp/a"));
    }
}
