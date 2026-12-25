//! Searching the copy the phone sync stored (`history/<uid>/`, one file per conversation),
//! with the same signatures beside its files as the history has beside its segments
//! ([`crate::cache::history::index`]). A file whose signature cannot match is not opened.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalo_client::at_rest::kept::sealed_path;
use zalo_client::sync2::{HistoryStore, plain_path, to_group_msg};
use zalo_realtime::ThreadKind;
use zalor_model::IncomingMessage;

use crate::cache::Pause;
use crate::cache::history::index::{
    Needs, Read, Signature, kept, newest_first, score, stamp, together, write_signature,
};
use crate::cache::history::{Codec, Match, Searched, Wanted};
use crate::real::map;

/// Removes the index zalor kept before, of every account: a copy of every synced text in one
/// file, and what an interrupted save of it left. Nothing else in that folder is touched.
pub(in crate::real) fn forget_legacy(root: &Path) {
    let Ok(entries) = fs::read_dir(root.join("search-index")) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let uid = name.to_str().and_then(|n| {
            n.strip_suffix(".json.tmp")
                .or_else(|| n.strip_suffix(".json"))
        });
        if uid.is_some_and(crate::cache::plain)
            && entry.file_type().is_ok_and(|t| t.is_file())
            && let Err(e) = fs::remove_file(entry.path())
        {
            log::warn!("cannot remove the old search index: {}", e.kind());
        }
    }
}

/// The index zalor kept before (a copy of every synced text in one file): removed when found.
pub(in crate::real) fn legacy_path(root: &Path, uid: &str) -> Option<PathBuf> {
    crate::cache::plain(uid).then(|| root.join("search-index").join(format!("{uid}.json")))
}

/// Removes the signatures of the synced copy and what is left of the old index.
pub(in crate::real) fn forget(root: &Path, uid: &str) -> io::Result<()> {
    let ignore_missing = |r: io::Result<()>| match r {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    if let Some(path) = legacy_path(root, uid) {
        ignore_missing(fs::remove_file(path.with_extension("json.tmp")))?;
        ignore_missing(fs::remove_file(path))?;
    }
    for extension in ["idx", "sidx"] {
        for path in files(root, uid, extension)? {
            ignore_missing(fs::remove_file(path))?;
        }
    }
    Ok(())
}

fn files(root: &Path, uid: &str, extension: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(HistoryStore::dir_in(root, uid)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == extension))
        .collect())
}

/// The stored conversations by their plain names, whether sealed or not.
fn conversations(root: &Path, uid: &str) -> io::Result<BTreeSet<PathBuf>> {
    let mut found: BTreeSet<PathBuf> = files(root, uid, "json")?.into_iter().collect();
    found.extend(files(root, uid, "s")?.iter().filter_map(|p| plain_path(p)));
    Ok(found)
}

/// Which file a conversation's signature is of, and what seals it. `None` for one that no
/// signature fits: sealed and out of reach, or in two files that are still to be joined.
fn signed(path: &Path, codec: &Codec) -> Option<(PathBuf, Codec)> {
    let sealed = sealed_path(path);
    match (path.exists(), sealed.exists()) {
        (true, false) => Some((path.to_owned(), Codec::default())),
        (false, true) if codec.has_key() => Some((sealed, codec.clone())),
        _ => None,
    }
}

/// Whether the file is of a group, and its conversation's id.
fn named(path: &Path) -> Option<(bool, &str)> {
    let stem = path.file_stem()?.to_str()?;
    let (kind, thread) = stem.split_once('_')?;
    Some((kind == "g", thread))
}

struct Loaded {
    conv: zalor_model::ConvId,
    /// With whether it has disappeared, and when it does (0: never).
    messages: Vec<(IncomingMessage, bool, i64)>,
}

/// The conversation's messages as the app shows them, each with whether it has disappeared by
/// `now`; `None` for a file that cannot be read.
fn load(store: &HistoryStore, path: &Path, uid: &str, now: u64) -> Option<Loaded> {
    let (group, thread) = named(path)?;
    let mut stored = store
        .load(group, thread)
        .inspect_err(|_| log::warn!("cannot read the synced history"))
        .ok()??;
    let messages = std::mem::take(&mut stored.messages);
    let synced = stored.to_synced();
    let kind = if group {
        ThreadKind::Group
    } else {
        ThreadKind::User
    };
    Some(Loaded {
        conv: map::conv_id(kind, &stored.thread_id),
        messages: messages
            .iter()
            .map(|m| {
                let message = map::incoming(&to_group_msg(&synced, m, uid), uid);
                let ttl = m.ttl_ms();
                let expires = if ttl > 0 {
                    message.ts.millis().saturating_add(ttl)
                } else {
                    0
                };
                (message, m.vanished(&[], now), expires)
            })
            .collect(),
    })
}

fn sign(loaded: &Loaded, stamp: (u64, u64)) -> Signature {
    let messages = loaded
        .messages
        .iter()
        .filter(|(m, ..)| !m.body.is_notice())
        .map(|(m, ..)| (&m.sender, m.ts.millis(), &m.body));
    Signature::of(messages, stamp)
}

/// A file of the synced copy that may be read.
struct Stored {
    path: PathBuf,
    /// The file the signature goes by.
    signed: Option<(PathBuf, Codec)>,
    signature: Option<Signature>,
}

fn read(
    history: &HistoryStore,
    uid: &str,
    wanted: &Wanted,
    needs: &Needs,
    file: &Stored,
    exact: bool,
) -> Read {
    if let Some(s) = &file.signature {
        if !needs.met_by(s) {
            return Read::default();
        }
        if exact && let Some(later) = Read::putting_off(needs, s) {
            return later;
        }
    }
    // Before the read: a sync that writes meanwhile leaves a signature that does not fit.
    let at = file
        .signed
        .as_ref()
        .and_then(|(f, codec)| Some((f, codec, stamp(f).ok()?)));
    let now = u64::try_from(wanted.now).unwrap_or(0);
    let Some(loaded) = load(history, &file.path, uid, now) else {
        return Read::default();
    };
    if file.signature.is_none()
        && let Some((signed, codec, at)) = at
    {
        write_signature(signed, &sign(&loaded, at), codec);
    }
    let mut found = Read::default();
    found.hits = loaded
        .messages
        .into_iter()
        .filter(|(_, vanished, _)| !vanished)
        .filter_map(|(message, _, expires)| {
            let score = score(wanted, &loaded.conv, &message)?;
            Some(Match {
                conv: loaded.conv.clone(),
                message,
                plain: false,
                score,
                expires,
            })
        })
        .collect();
    found
}

/// The synced messages that match, newest first. Missing signatures are made on the way.
pub(in crate::real) fn search(
    root: &Path,
    uid: &str,
    wanted: &Wanted,
    pause: Pause,
) -> io::Result<Searched> {
    let mut out = Searched::default();
    let store = HistoryStore::open(HistoryStore::dir_in(root, uid));
    let mut candidates = Vec::new();
    let codec = Codec::of(root, uid);
    for path in conversations(root, uid)? {
        let Some((group, thread)) = named(&path) else {
            continue;
        };
        let kind = if group {
            ThreadKind::Group
        } else {
            ThreadKind::User
        };
        if !wanted.filter.allows_conv(&map::conv_id(kind, thread)) {
            continue;
        }
        let signed = signed(&path, &codec);
        let signature = signed
            .as_ref()
            .and_then(|(f, codec)| kept(f, stamp(f).ok()?, codec));
        out.chats += 1;
        let newest = match &signature {
            Some(s) => {
                if s.span != (0, 0) {
                    out.oldest = Some(out.oldest.map_or(s.span.0, |o| o.min(s.span.0)));
                }
                s.span.1
            }
            // Unknown until it is read.
            None => i64::MAX,
        };
        candidates.push((
            newest,
            Stored {
                path,
                signed,
                signature,
            },
        ));
    }
    let needs = Needs::of(wanted);
    newest_first(
        wanted,
        &needs,
        candidates,
        &mut out,
        pause,
        |file, exact| read(&store, uid, wanted, &needs, file, exact),
    )?;
    Ok(out)
}

/// Makes the signatures the synced copy is missing. Returns how many were made.
pub(in crate::real) fn build(root: &Path, uid: &str, pause: Pause) -> io::Result<usize> {
    let store = HistoryStore::open(HistoryStore::dir_in(root, uid));
    let codec = Codec::of(root, uid);
    let missing: Vec<(PathBuf, PathBuf, Codec)> = conversations(root, uid)?
        .into_iter()
        .filter_map(|path| {
            let (file, codec) = signed(&path, &codec)?;
            let fresh = stamp(&file)
                .ok()
                .is_some_and(|at| kept(&file, at, &codec).is_none());
            fresh.then_some((path, file, codec))
        })
        .collect();
    // Two at a time: a conversation's file can be large.
    for batch in missing.chunks(2) {
        pause()?;
        together(batch, |(path, file, codec)| {
            let Ok(at) = stamp(file) else {
                return;
            };
            if let Some(loaded) = load(&store, path, uid, 0) {
                write_signature(file, &sign(&loaded, at), codec);
            }
        });
    }
    Ok(missing.len())
}

#[cfg(test)]
mod tests;
