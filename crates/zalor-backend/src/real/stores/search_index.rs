//! The persistent message search index, one file per account: `search-index/<uid>.json` under
//! the data directory (docs/re/cache-system.md §3.11, work item 10).
//!
//! The official client keeps `ftsm_<uid>.db`, an `SQLite` FTS5 table
//! `searchIndex(msgId, content, msgKey, msgType, ts, fromUid)` with the default `unicode61`
//! tokenizer, filled by `indexSearch` / `searchIndexQueue.queueIdxs` whenever messages are
//! stored (live, or restored from a backup or sync) and queried by `searchGlobalMessagesIPC`.
//! It indexes messages only: contacts and groups are searched in memory by name.
//!
//! Deviations: the workspace has no `SQLite` (bundling the C library for one table is heavy and
//! would not build for wasm), so this is a small inverted index in JSON, with the same shape of
//! row (message key, text, ts). Terms are folded with [`fold_vietnamese`] (which also folds
//! `đ`, unlike `unicode61`) and split on non-alphanumerics; a query word matches the terms that
//! contain it, and [`Query::score`] then decides, so results equal the full scan's. The file
//! holds message text in clear, like `ftsm_<uid>.db`, and is removed on sign-out (the original
//! keeps its databases).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};
use zalor_model::search::Query;
use zalor_model::text::fold_vietnamese;

const VERSION: u32 = 1;

/// One indexed message.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::real) struct Doc {
    /// The store's message key (`SyncedMessage::key`).
    pub key: String,
    pub ts: u64,
    /// The searchable text.
    pub text: String,
}

zalo_redact::redacted_debug!(struct Doc { ts });

/// What is known of one conversation: the stored copy it was built from, and its messages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ConvEntry {
    /// `(synced_at, last_ts, message count)` of the stored conversation; a change rebuilds it.
    sig: (u64, u64, usize),
    docs: Vec<Doc>,
}

/// A message the index found.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::real) struct Found {
    pub group: bool,
    pub thread: String,
    pub key: String,
    pub ts: u64,
}

zalo_redact::redacted_debug!(struct Found { group, ts });

#[derive(Debug, Default, Serialize, Deserialize)]
pub(in crate::real) struct SearchIndex {
    version: u32,
    /// Keyed `g:<id>` / `u:<id>`.
    convs: BTreeMap<String, ConvEntry>,
    #[serde(skip)]
    terms: BTreeMap<String, Vec<u32>>,
    /// Posting ids: (conversation key, position in its docs).
    #[serde(skip)]
    flat: Vec<(String, u32)>,
    #[serde(skip)]
    dirty: bool,
}

/// The key of a conversation in the index.
pub(in crate::real) fn conv_key(group: bool, thread: &str) -> String {
    format!("{}:{thread}", if group { 'g' } else { 'u' })
}

/// The terms of `text`: folded words.
fn terms_of(text: &str) -> Vec<String> {
    fold_vietnamese(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

impl SearchIndex {
    pub fn new() -> Self {
        Self {
            version: VERSION,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.convs.values().map(|c| c.docs.len()).sum()
    }

    /// Whether the conversation must be (re)indexed from this stored copy.
    pub fn is_stale(&self, group: bool, thread: &str, sig: (u64, u64, usize)) -> bool {
        self.convs
            .get(&conv_key(group, thread))
            .is_none_or(|c| c.sig != sig)
    }

    /// Replaces the conversation's messages.
    pub fn set_conv(&mut self, group: bool, thread: &str, sig: (u64, u64, usize), docs: Vec<Doc>) {
        self.convs
            .insert(conv_key(group, thread), ConvEntry { sig, docs });
        self.dirty = true;
    }

    /// Drops the text of the messages `gone` names by key and time; returns whether any was
    /// there.
    pub fn remove(&mut self, group: bool, thread: &str, gone: impl Fn(&str, u64) -> bool) -> bool {
        let Some(entry) = self.convs.get_mut(&conv_key(group, thread)) else {
            return false;
        };
        let before = entry.docs.len();
        entry.docs.retain(|d| !gone(&d.key, d.ts));
        let removed = entry.docs.len() != before;
        if removed {
            self.reindex();
        }
        removed
    }

    /// Drops conversations that are no longer stored.
    pub fn retain(&mut self, keep: &HashSet<String>) {
        let before = self.convs.len();
        self.convs.retain(|k, _| keep.contains(k));
        self.dirty |= self.convs.len() != before;
    }

    /// Whether something changed since the last call.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Rebuilds the postings from the messages.
    pub fn reindex(&mut self) {
        self.terms.clear();
        self.flat.clear();
        for (k, c) in &self.convs {
            for (i, d) in c.docs.iter().enumerate() {
                let id = u32::try_from(self.flat.len()).unwrap_or(u32::MAX);
                self.flat.push((k.clone(), u32::try_from(i).unwrap_or(0)));
                let mut seen = terms_of(&d.text);
                seen.sort();
                seen.dedup();
                for t in seen {
                    self.terms.entry(t).or_default().push(id);
                }
            }
        }
    }

    /// The messages that match `q`, newest first, at most `limit`, with their text. Candidates
    /// come from the terms (every word of the query occurs in some term); [`Query::score`]
    /// has the last word.
    pub fn search(&self, q: &Query, limit: usize) -> Vec<(Found, &str)> {
        let words: Vec<&str> = q
            .tokens()
            .iter()
            .flat_map(|t| t.split(|c: char| !c.is_alphanumeric()))
            .filter(|w| !w.is_empty())
            .collect();
        let mut candidates: Option<HashSet<u32>> = None;
        for w in words {
            let mut ids: HashSet<u32> = HashSet::new();
            for (_, posting) in self.terms.iter().filter(|(t, _)| t.contains(w)) {
                ids.extend(posting.iter().copied());
            }
            let next = match candidates {
                Some(prev) => prev.intersection(&ids).copied().collect(),
                None => ids,
            };
            if next.is_empty() {
                return Vec::new();
            }
            candidates = Some(next);
        }
        let mut out: Vec<(Found, &str)> = Vec::new();
        for id in candidates.unwrap_or_default() {
            let Some((k, i)) = self.flat.get(id as usize) else {
                continue;
            };
            let Some(doc) = self
                .convs
                .get(k)
                .and_then(|c| c.docs.get(*i as usize))
                .filter(|d| q.score(&d.text).is_some())
            else {
                continue;
            };
            let (kind, thread) = k.split_at(2);
            out.push((
                Found {
                    group: kind == "g:",
                    thread: thread.to_owned(),
                    key: doc.key.clone(),
                    ts: doc.ts,
                },
                doc.text.as_str(),
            ));
        }
        out.sort_by(|a, b| b.0.ts.cmp(&a.0.ts).then_with(|| a.0.key.cmp(&b.0.key)));
        out.truncate(limit);
        out
    }
}

/// `<root>/search-index/<uid>.json`; `None` for a uid that is not a plain id (never a path).
pub(in crate::real) fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join("search-index").join(format!("{uid}.json")))
}

/// The stored index; an empty one when the file is missing, unreadable or of another version.
pub(in crate::real) fn load(root: &Path, uid: &str) -> SearchIndex {
    let Some(path) = path(root, uid) else {
        return SearchIndex::new();
    };
    let mut index = match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<SearchIndex>(&bytes) {
            Ok(i) if i.version == VERSION => i,
            Ok(_) => SearchIndex::new(),
            Err(e) => {
                log::warn!(
                    "the search index {} is not valid: {}",
                    zalo_redact::file_label(&path),
                    zalo_redact::scrub(&e.to_string())
                );
                SearchIndex::new()
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => SearchIndex::new(),
        Err(e) => {
            log::warn!(
                "cannot read the search index {}: {e}",
                zalo_redact::file_label(&path)
            );
            SearchIndex::new()
        }
    };
    index.reindex();
    index
}

pub(in crate::real) fn save(root: &Path, uid: &str, index: &SearchIndex) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let result = serde_json::to_vec(index)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!(
            "cannot write the search index {}: {e}",
            zalo_redact::file_label(&path)
        );
    }
}

/// Forgets the index of `uid` held in memory (sign-out: [`crate::real::files::sign_out`]
/// removes the file).
pub(in crate::real) fn forget(uid: &str) {
    loaded()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(uid);
}

/// The indexes loaded in this process, by account.
fn loaded() -> &'static Mutex<HashMap<String, SearchIndex>> {
    static LOADED: OnceLock<Mutex<HashMap<String, SearchIndex>>> = OnceLock::new();
    LOADED.get_or_init(Mutex::default)
}

/// Runs `f` on the account's index (loaded from disk on first use).
pub(in crate::real) fn with<R>(root: &Path, uid: &str, f: impl FnOnce(&mut SearchIndex) -> R) -> R {
    let mut all = loaded().lock().unwrap_or_else(PoisonError::into_inner);
    let index = all.entry(uid.to_owned()).or_insert_with(|| load(root, uid));
    f(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(key: &str, ts: u64, text: &str) -> Doc {
        Doc {
            key: key.into(),
            ts,
            text: text.into(),
        }
    }

    fn sample() -> SearchIndex {
        let mut i = SearchIndex::new();
        i.set_conv(
            false,
            "u1",
            (1, 30, 2),
            vec![
                doc("a", 10, "Gửi anh báo cáo tháng"),
                doc("b", 30, "Đã nhận, cảm ơn"),
            ],
        );
        i.set_conv(true, "g1", (1, 20, 1), vec![doc("c", 20, "bao cao nam")]);
        i.reindex();
        i
    }

    #[test]
    fn finds_across_accents_newest_first() {
        let i = sample();
        let q = Query::new("báo cáo").unwrap();
        let keys: Vec<_> = i.search(&q, 10).into_iter().map(|(f, _)| f.key).collect();
        assert_eq!(keys, ["c", "a"]);
        let q = Query::new("da nhan").unwrap();
        assert_eq!(i.search(&q, 10)[0].0.thread, "u1");
        assert!(i.search(&Query::new("khong co").unwrap(), 10).is_empty());
        assert_eq!(i.search(&Query::new("bao").unwrap(), 1).len(), 1);
    }

    #[test]
    fn matches_inside_a_word_and_across_punctuation() {
        let mut i = SearchIndex::new();
        i.set_conv(
            false,
            "u1",
            (0, 0, 1),
            vec![doc("a", 1, "xem https://zalo.me/x")],
        );
        i.reindex();
        assert_eq!(i.search(&Query::new("zalo.me").unwrap(), 5).len(), 1);
        assert_eq!(i.search(&Query::new("alo").unwrap(), 5).len(), 1);
    }

    #[test]
    fn staleness_and_retain() {
        let mut i = sample();
        assert!(!i.is_stale(false, "u1", (1, 30, 2)));
        assert!(i.is_stale(false, "u1", (2, 30, 3)));
        assert!(i.is_stale(true, "g2", (0, 0, 0)));
        assert!(i.take_dirty());
        assert!(!i.take_dirty());
        i.retain(&HashSet::from([conv_key(true, "g1")]));
        i.reindex();
        assert_eq!(i.len(), 1);
        assert!(i.take_dirty());
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("zalor-search-{}", std::process::id()));
        let i = sample();
        save(&dir, "42", &i);
        let back = load(&dir, "42");
        assert_eq!(back.len(), 3);
        assert_eq!(back.search(&Query::new("bao cao").unwrap(), 10).len(), 2);
        assert_eq!(load(&dir, "43").len(), 0);
        assert_eq!(load(&dir, "../x").len(), 0);
        std::fs::remove_file(path(&dir, "42").unwrap()).unwrap();
        assert_eq!(load(&dir, "42").len(), 0);
        drop(fs::remove_dir_all(&dir));
    }
}
