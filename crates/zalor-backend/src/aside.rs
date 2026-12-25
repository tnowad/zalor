//! What zalor can no longer use and never deletes by itself: moved to `kept/<uid>/<when>/`
//! under the path it had. Sign-out and "Delete history" remove it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const DIR: &str = "kept";

/// Where what is set aside of `uid` is; `None` for a uid that is not a plain id.
pub(crate) fn dir(data: &Path, uid: &str) -> Option<PathBuf> {
    zalo_client::session::is_account_id(uid).then(|| data.join(DIR).join(uid))
}

/// The name of one setting aside: the day (UTC) and the millisecond.
pub(crate) fn stamp() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let days = i64::try_from(ms / 86_400_000).unwrap_or(0);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}-{ms}")
}

/// Moves `path`, which is below `data`, among what is kept of `uid`.
pub(crate) fn keep(data: &Path, uid: &str, stamp: &str, path: &Path) -> io::Result<()> {
    let under = path.strip_prefix(data).map_err(io::Error::other)?;
    let target = dir(data, uid)
        .ok_or_else(|| io::Error::other("not an account"))?
        .join(stamp)
        .join(under);
    if let Some(parent) = target.parent() {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(parent)?;
    }
    fs::rename(path, target)
}
