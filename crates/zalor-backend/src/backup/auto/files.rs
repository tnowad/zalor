//! The backups in the folder: their names, how one is written so that an interrupted one never
//! counts, which are whole, and which go.
//!
//! A backup is written under a temporary name (`….zalorbak.part`), read back, and then renamed.
//! Where the folder cannot rename (some providers of Android's picker), an empty `….part.ok`
//! beside it marks it as finished instead.

use std::io;

use chrono::{DateTime, NaiveDateTime, Utc};

use super::Host;

const PREFIX: &str = "zalor-auto-";
const SUFFIX: &str = ".zalorbak";
const PART: &str = ".part";
pub(super) const OK: &str = ".ok";
const STAMP: &str = "%Y%m%d-%H%M%S%3f";
/// A temporary file older than this belongs to no run that could still finish it.
const STALE_MS: i64 = 24 * 60 * 60 * 1000;

/// A whole backup in the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub file: String,
    /// When it was made, as its name says.
    pub at: i64,
}

/// The start of the names of `uid`'s backups: it must not name the account.
pub(super) fn name_prefix(uid: &str) -> String {
    use md5::{Digest, Md5};
    let hash = Md5::digest(uid.as_bytes());
    let tag = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    format!("{PREFIX}{tag:08x}-")
}

/// Whether `name` is that of a temporary file [`write`] makes, of any account.
pub(super) fn is_temp_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(tag, rest)| {
            tag.len() == 8
                && tag.bytes().all(|b| b.is_ascii_hexdigit())
                && rest.strip_suffix(PART).and_then(made_at).is_some()
        })
}

/// The name of `uid`'s backup of `now`, and the one it is written under.
pub(super) fn names(uid: &str, now: DateTime<Utc>) -> (String, String) {
    let name = format!("{}{}{SUFFIX}", name_prefix(uid), now.format(STAMP));
    let temp = format!("{name}{PART}");
    (name, temp)
}

/// The time in what follows the prefix, if it is a name made here. A copy a sync tool or the
/// user made of a backup is not one, and is never removed.
fn made_at(rest: &str) -> Option<i64> {
    let time = rest.strip_suffix(SUFFIX)?;
    let digits = time.len() == 18
        && time.bytes().enumerate().all(|(i, b)| {
            if i == 8 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !digits {
        return None;
    }
    let at = NaiveDateTime::parse_from_str(time, STAMP).ok()?;
    Some(at.and_utc().timestamp_millis())
}

/// The whole backups of `uid` among `names`, the newest first.
pub(super) fn finished(names: &[String], uid: &str) -> Vec<Found> {
    let prefix = name_prefix(uid);
    let mut found: Vec<Found> = names
        .iter()
        .filter_map(|file| {
            let rest = file.strip_prefix(&prefix)?;
            let rest = match rest.strip_suffix(PART) {
                Some(rest) => names.contains(&format!("{file}{OK}")).then_some(rest)?,
                None => rest,
            };
            Some(Found {
                file: file.clone(),
                at: made_at(rest)?,
            })
        })
        .collect();
    found.sort_unstable_by(|a, b| b.at.cmp(&a.at).then_with(|| b.file.cmp(&a.file)));
    found
}

/// What runs that did not finish left of `uid`'s backups, and markers without a file.
fn leftovers(names: &[String], uid: &str, now: i64) -> Vec<String> {
    let prefix = name_prefix(uid);
    names
        .iter()
        .filter(|file| {
            let Some(rest) = file.strip_prefix(&prefix) else {
                return false;
            };
            if let Some(marked) = file.strip_suffix(OK) {
                return rest.strip_suffix(OK).is_some_and(|r| r.ends_with(PART))
                    && !names.iter().any(|n| n == marked);
            }
            rest.strip_suffix(PART)
                .and_then(made_at)
                .is_some_and(|at| now - at >= STALE_MS)
                && !names.contains(&format!("{file}{OK}"))
        })
        .cloned()
        .collect()
}

/// Why a backup was not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unwritten {
    Folder,
    Verify,
}

/// Writes `bytes` as `uid`'s backup of `now` in `folder`: under a temporary name, checked by
/// `check` on what reads back, then given its name. Returns the file that now holds it.
pub(super) fn write(
    host: &dyn Host,
    folder: &str,
    uid: &str,
    now: DateTime<Utc>,
    bytes: &[u8],
    check: impl FnOnce(&[u8]) -> bool,
) -> Result<String, Unwritten> {
    let (name, temp) = names(uid, now);
    let failed = |e: io::Error| {
        log::warn!("cannot write the backup: {}", e.kind());
        let _ = host.remove(folder, &temp);
        Unwritten::Folder
    };
    host.write(folder, &temp, bytes).map_err(failed)?;
    // The restore test: what is in the folder opens and holds what was put in.
    if !host.read(folder, &temp).is_ok_and(|back| check(&back)) {
        let _ = host.remove(folder, &temp);
        return Err(Unwritten::Verify);
    }
    let renamed = host.rename(folder, &temp, &name);
    let names = host.list(folder).map_err(failed)?;
    if renamed.is_ok() && names.contains(&name) {
        return Ok(name);
    }
    if !names.contains(&temp) {
        return Err(failed(io::Error::other("the folder renamed it otherwise")));
    }
    host.write(folder, &format!("{temp}{OK}"), &[])
        .map_err(failed)?;
    Ok(temp)
}

/// Removes a backup that [`write`] made.
pub(super) fn discard(host: &dyn Host, folder: &str, file: &str) {
    let marker = file.ends_with(PART).then(|| format!("{file}{OK}"));
    for file in marker.iter().map(String::as_str).chain([file]) {
        if let Err(e) = host.remove(folder, file) {
            log::warn!("the backup is not removed: {}", e.kind());
        }
    }
}

/// Removes `uid`'s backups beyond the `keep` newest, and old leftovers. `new`, the one just
/// written, counts among those kept and is never removed, even where a clock that was wrong left
/// names that sort after it.
pub(super) fn prune(host: &dyn Host, folder: &str, uid: &str, new: &str, keep: usize, now: i64) {
    let names = match host.list(folder) {
        Ok(names) => names,
        Err(e) => {
            log::warn!("old backups are not removed: {}", e.kind());
            return;
        }
    };
    let mut gone = leftovers(&names, uid, now);
    let older = finished(&names, uid).into_iter().filter(|f| f.file != new);
    for old in older.skip(keep.saturating_sub(1)) {
        if old.file.ends_with(PART) {
            gone.push(format!("{}{OK}", old.file));
        }
        gone.push(old.file);
    }
    for file in gone {
        if let Err(e) = host.remove(folder, &file) {
            log::warn!("an old backup is not removed: {}", e.kind());
        }
    }
}
