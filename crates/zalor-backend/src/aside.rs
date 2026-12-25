//! What zalor can no longer use and never deletes by itself: moved to `kept/<uid>/<when>/`
//! under the path it had. Sign-out and "Delete history" remove it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zalo_client::at_rest::{HEADER, account, is_sealed};
use zalo_client::session::SecretBackend;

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

/// Where `uid` has files that can be sealed.
fn sealed_places(data: &Path, uid: &str) -> Vec<PathBuf> {
    let mut places = vec![
        data.join("messages").join(uid),
        data.join(zalo_client::sync2::HISTORY_DIR).join(uid),
    ];
    for dir in ["chat-cache", "drafts", "outbox", "ocr-index"] {
        let entries = fs::read_dir(data.join(dir)).into_iter().flatten().flatten();
        places.extend(entries.filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            (name.split('.').next() == Some(uid)).then(|| e.path())
        }));
    }
    places
}

/// The start of a file, as far as a sealed one says under which key it is.
fn head(path: &Path) -> Vec<u8> {
    use std::io::Read as _;
    let mut head = Vec::new();
    if let Ok(file) = fs::File::open(path) {
        drop(file.take(HEADER as u64).read_to_end(&mut head));
    }
    head
}

/// Moves every sealed file under `path` that is not under `header`'s key.
fn keep_unopenable(
    data: &Path,
    uid: &str,
    stamp: &str,
    path: &Path,
    header: Option<&[u8]>,
) -> io::Result<usize> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(0);
    };
    let other = |head: &[u8]| is_sealed(head) && header != Some(head);
    // A cache folder is read as a whole: it goes as a whole.
    let cache = meta.is_dir()
        && path.parent() == Some(&data.join("chat-cache"))
        && other(&head(&path.join("index")));
    if cache || (meta.is_file() && other(&head(path))) {
        keep(data, uid, stamp, path)?;
        return Ok(1);
    }
    let mut moved = 0;
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            moved += keep_unopenable(data, uid, stamp, &entry?.path(), header)?;
        }
    }
    Ok(moved)
}

/// The user's answer to a key that is gone for good: what it sealed is set aside, never
/// deleted, and a new key is made. A store that does not answer changes nothing. Returns how
/// much was set aside; nothing is when the key turns out to be there after all.
pub(crate) fn start_over(data: &Path, uid: &str, store: &dyn SecretBackend) -> io::Result<usize> {
    let no_answer = || io::Error::other("the system's secret store is not answering");
    if account::open(data, uid, Some(store)).is_err() {
        // Without this, a locked store would read as a lost key.
        store
            .get(&zalo_client::at_rest::key_account(uid))
            .map_err(|_| no_answer())?;
    }
    let header = zalo_client::at_rest::key(data, uid).map(|k| k.header());
    let stamp = stamp();
    let mut moved = 0;
    for place in sealed_places(data, uid) {
        moved += keep_unopenable(data, uid, &stamp, &place, header.as_deref())?;
    }
    account::open(data, uid, Some(store)).map_err(|_| no_answer())?;
    Ok(moved)
}

#[cfg(test)]
mod tests;
