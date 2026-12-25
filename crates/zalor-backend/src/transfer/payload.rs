//! What a move takes: named kinds only, so the sign-in, the keys of encrypted chats, the app
//! lock and the cached secrets have no way in. Hidden chats are left out unless asked for.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use rand_core::{OsRng, RngCore as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zalor_model::Snapshot;
use zalor_ui::SharedModel;
use zalor_ui::move_api::{Failure, Parts, SendOptions, What};

use super::wire::VERSION;
use crate::backup::{HISTORY_BUDGET, HISTORY_DIR, MY_STICKERS_DIR, OWN_STICKERS_DIR, WRITING_DIR};
use crate::real::download_index;

/// The most files of one move.
const MAX_FILES: usize = 20_000;
/// The longest address a file is known by.
pub(super) const MAX_URL: usize = 4096;
/// The largest single file.
pub(super) const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;
/// The largest part that is held in memory on the other side.
pub(super) const MAX_PART: u64 = 200 * 1024 * 1024;
/// The most one move carries.
pub(super) const MAX_TOTAL: u64 = 16 * 1024 * 1024 * 1024;
/// The largest list of what comes.
pub(super) const MAX_MANIFEST: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Kind {
    /// The chat list, names, starred messages, folders, notes.
    Snapshot,
    /// The message history.
    History,
    /// Messages imported from a Zalo PC backup.
    Imported,
    Drafts,
    /// Own quick messages, planned messages and words.
    Writing,
    OwnStickers,
    MyStickers,
    Prefs,
    /// A downloaded file.
    File,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Item {
    pub kind: Kind,
    pub size: u64,
    /// [`Kind::File`]: the address it was downloaded from.
    #[serde(default)]
    pub url: String,
    /// [`Kind::File`]: its name. Never a path on the other side.
    #[serde(default)]
    pub name: String,
    /// [`Kind::File`]: the user saved it, so it does not expire.
    #[serde(default)]
    pub saved: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Manifest {
    pub version: u32,
    /// One per collection: parts of one are never completed with another's.
    #[serde(default)]
    pub id: String,
    pub uid: String,
    pub cut: bool,
    pub items: Vec<Item>,
    /// The parts that could not be read and so are not among them.
    #[serde(default)]
    pub unread: Vec<Kind>,
}

impl Manifest {
    pub(super) fn total(&self) -> u64 {
        self.items.iter().map(|i| i.size).sum()
    }

    /// Whether what another device announced is within the limits.
    pub(super) fn sound(&self, uid: &str) -> bool {
        let mut single = HashSet::new();
        let mut total = 0u64;
        self.version == VERSION
            && self.uid == uid
            && self.items.len() <= MAX_FILES + 16
            && self.items.iter().all(|i| {
                total = total.saturating_add(i.size);
                let size = if i.kind == Kind::File {
                    !i.url.is_empty() && i.url.len() <= MAX_URL && i.size <= MAX_FILE
                } else {
                    // Once each.
                    single.insert(i.kind as u8) && i.size <= MAX_PART
                };
                size && i.name.len() <= 1024
            })
            && total <= MAX_TOTAL
    }
}

pub(super) enum Source {
    Bytes(Vec<u8>),
    File(PathBuf),
}

impl Source {
    /// The bytes at `offset`, exactly `len` of them.
    pub(super) fn read(&self, offset: u64, len: u64) -> io::Result<Vec<u8>> {
        let out_of_range = || io::Error::from(io::ErrorKind::UnexpectedEof);
        let len = usize::try_from(len).map_err(|_| out_of_range())?;
        match self {
            Self::Bytes(bytes) => {
                let start = usize::try_from(offset).map_err(|_| out_of_range())?;
                let end = start.checked_add(len).ok_or_else(out_of_range)?;
                Ok(bytes.get(start..end).ok_or_else(out_of_range)?.to_vec())
            }
            Self::File(path) => {
                let mut file = fs::File::open(path)?;
                file.seek(SeekFrom::Start(offset))?;
                let mut out = vec![0; len];
                file.read_exact(&mut out)?;
                Ok(out)
            }
        }
    }
}

pub(super) struct Payload {
    /// The manifest as it is sent.
    pub manifest: Vec<u8>,
    pub list: Manifest,
    pub sources: Vec<Source>,
    /// The hidden chats that were left out.
    pub hidden: Hidden,
}

/// What names a hidden chat: its conversation id, and the person's id in a 1-1 chat.
pub(super) struct Hidden {
    chats: HashSet<String>,
    /// Only where a person is meant: the same number as a sender in a group is not the chat.
    people: HashSet<String>,
}

impl Hidden {
    pub(super) fn new<'a>(ids: impl IntoIterator<Item = &'a str>) -> Self {
        let chats: HashSet<String> = ids.into_iter().map(str::to_owned).collect();
        let people = chats
            .iter()
            .filter_map(|id| id.strip_prefix("u:").map(str::to_owned))
            .collect();
        Self { chats, people }
    }

    fn is_empty(&self) -> bool {
        self.chats.is_empty()
    }

    fn names(&self, value: &Value) -> bool {
        value.as_str().is_some_and(|s| self.chats.contains(s))
    }

    fn is_person(&self, value: &Value) -> bool {
        value.as_str().is_some_and(|s| self.people.contains(s))
    }

    /// [`Self::scrub`] on a JSON file; one that is not JSON is left out whole.
    pub(super) fn scrub_bytes(&self, bytes: Vec<u8>) -> Vec<u8> {
        if self.is_empty() {
            return bytes;
        }
        serde_json::from_slice::<Value>(&bytes).map_or_else(
            |_| b"{}".to_vec(),
            |mut value| {
                self.scrub(&mut value);
                value.to_string().into_bytes()
            },
        )
    }

    /// Takes out of `value` everything that is about a hidden chat: entries keyed by one, list
    /// entries that are one, and records that have one in a field. Written over the JSON so that
    /// a part added later does not slip through by being forgotten here.
    pub(super) fn scrub(&self, value: &mut Value) {
        if self.is_empty() {
            return;
        }
        match value {
            Value::Object(fields) => {
                fields.retain(|key, _| !self.chats.contains(key) && !self.people.contains(key));
                fields.values_mut().for_each(|v| self.scrub(v));
            }
            Value::Array(list) => {
                list.retain(|entry| match entry {
                    Value::Object(o) => {
                        !o.values().any(|v| self.names(v))
                            && !o.get("user_id").is_some_and(|v| self.is_person(v))
                    }
                    Value::Array(pair) => !pair.first().is_some_and(|v| self.names(v)),
                    other => !self.names(other),
                });
                for v in list.iter_mut() {
                    self.scrub(v);
                }
            }
            _ => {}
        }
    }
}

/// Every text in `value` that could be a file's address.
fn addresses(value: &Value, out: &mut HashSet<String>) {
    match value {
        Value::String(s) if s.len() <= MAX_URL && s.contains("://") => {
            out.insert(s.clone());
        }
        Value::Array(list) => list.iter().for_each(|v| addresses(v, out)),
        Value::Object(fields) => fields.values().for_each(|v| addresses(v, out)),
        _ => {}
    }
}

/// A part that is there and cannot be read.
pub(crate) struct Unreadable;

/// The one place a move reads a part from the disk, as JSON; `None` when there is none. A part
/// the backend keeps in another form (sealed, say) is read through its own function here.
pub(crate) fn stored(data: &Path, uid: &str, kind: Kind) -> Result<Option<Vec<u8>>, Unreadable> {
    let dir = match kind {
        Kind::Drafts => {
            // Sealed drafts are opened here; `None` says the plain file has it all.
            return match crate::real::draft_export(data, uid).map_err(|_| Unreadable)? {
                Some((json, _)) => Ok(Some(one_each(json))),
                None => crate::real::stored_drafts(data, uid)
                    .map(|found| found.map(one_each))
                    .map_err(|_| Unreadable),
            };
        }
        Kind::Imported => HISTORY_DIR,
        Kind::OwnStickers => OWN_STICKERS_DIR,
        Kind::MyStickers => MY_STICKERS_DIR,
        _ => return Ok(None),
    };
    match fs::read(data.join(dir).join(format!("{uid}.json"))) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .map(|_| Some(bytes))
            .map_err(|_| Unreadable),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(Unreadable),
    }
}

/// The other device takes one draft a chat: an older one that still waits to be taken over or
/// discarded is moved as more text of it.
fn one_each(json: Vec<u8>) -> Vec<u8> {
    let Ok(mut map) = serde_json::from_slice::<BTreeMap<String, zalor_model::StoredDraft>>(&json)
    else {
        return json;
    };
    if map.values().all(|d| d.older.is_none()) {
        return json;
    }
    for draft in map.values_mut() {
        if let Some(older) = draft.older.take() {
            let text = format!("{}\n{}", draft.text.text, older.text.text);
            text.trim().clone_into(&mut draft.text.text);
        }
    }
    serde_json::to_vec(&map).unwrap_or(json)
}

/// The parts `unread` names, as the card says them.
pub(super) fn parts(unread: &[Kind]) -> Parts {
    Parts {
        history: unread.contains(&Kind::History),
        imported: unread.contains(&Kind::Imported),
        drafts: unread.contains(&Kind::Drafts),
        stickers: unread
            .iter()
            .any(|k| matches!(k, Kind::OwnStickers | Kind::MyStickers)),
        files: 0,
    }
}

/// The parts kept in files of their own, each without the hidden chats or as unreadable.
fn kept(data: &Path, uid: &str, hidden: &Hidden) -> Vec<(Kind, Result<Vec<u8>, Unreadable>)> {
    // Stickers are not about a chat.
    let none = Hidden::new([]);
    [
        (Kind::Imported, hidden),
        (Kind::Drafts, hidden),
        (Kind::OwnStickers, &none),
        (Kind::MyStickers, &none),
    ]
    .into_iter()
    .filter_map(|(kind, hidden)| {
        let bytes = match stored(data, uid, kind) {
            Ok(bytes) => without(&bytes?, hidden).ok_or(Unreadable),
            Err(e) => Err(e),
        };
        Some((kind, bytes))
    })
    .collect()
}

/// `bytes` without the hidden chats.
fn without(bytes: &[u8], hidden: &Hidden) -> Option<Vec<u8>> {
    let mut value: Value = serde_json::from_slice(bytes).ok()?;
    hidden.scrub(&mut value);
    serde_json::to_vec(&value).ok()
}

/// What is kept for writing. Planned messages of hidden chats are left out like the rest of
/// those chats; earlier versions of drafts stay here.
fn writing_part(path: &Path, hidden: &Hidden) -> Result<Option<Vec<u8>>, Failure> {
    let bytes = match fs::read(path) {
        Ok(bytes) => without(&bytes, hidden).ok_or(Failure::Damaged)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Failure::Disk),
    };
    let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| Failure::Damaged)?;
    if let Some(file) = value.as_object_mut() {
        file.remove("versions");
    }
    serde_json::to_vec(&value)
        .map(Some)
        .map_err(|_| Failure::Damaged)
}

/// The history's records, a JSON line each, without the hidden chats'.
fn history_lines(lines: &[u8], hidden: &Hidden, seen: &mut HashSet<String>) -> Vec<u8> {
    let mut out = Vec::with_capacity(lines.len());
    for line in lines.split_inclusive(|b| *b == b'\n') {
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if record.get("c").is_some_and(|c| hidden.names(c)) {
            continue;
        }
        addresses(&record, seen);
        out.extend_from_slice(line);
    }
    out
}

/// The chat list, names, stars, folders and notes of the running app.
#[expect(
    clippy::default_trait_access,
    reason = "emptying fields whose types are not all exported"
)]
fn snapshot(
    model: &SharedModel,
    what: What,
    hidden_chats: bool,
) -> Result<(Snapshot, Vec<String>), Failure> {
    let core = model.lock();
    let state = core.state();
    if state.hidden_withheld() {
        return Err(Failure::HiddenUnknown);
    }
    let messages = if what == What::Settings { 0 } else { 68 };
    let mut snapshot = state.snapshot(messages).ok_or(Failure::NotSignedIn)?;
    // "Show chats anyway" shows them without knowing which are hidden: nothing can be left out
    // then, so nothing goes unless hidden chats were asked for.
    if snapshot.hidden.is_none() && !hidden_chats {
        return Err(Failure::HiddenUnknown);
    }
    let hidden: Vec<String> = snapshot
        .hidden
        .iter()
        .flatten()
        .map(|c| c.as_str().to_owned())
        .collect();
    if what == What::Settings {
        snapshot.conversations.clear();
        snapshot.profiles.clear();
        snapshot.messages.clear();
        snapshot.mentions.clear();
        snapshot.unencrypted.clear();
        snapshot.starred.clear();
        snapshot.notices = Default::default();
        snapshot.segments = Default::default();
        snapshot.unshown.clear();
        snapshot.vanish = Default::default();
    }
    Ok((snapshot, hidden))
}

/// Adds the downloaded files that are still as they were saved; with `only`, those it names.
fn downloads(
    data: &Path,
    uid: &str,
    only: Option<&HashSet<String>>,
    alive: &dyn Fn() -> Result<(), Failure>,
    items: &mut Vec<Item>,
    sources: &mut Vec<Source>,
) -> Result<(), Failure> {
    let mut total: u64 = items.iter().map(|i| i.size).sum();
    for (url, entry) in download_index::load(data, uid).entries() {
        if items.len() >= MAX_FILES {
            break;
        }
        alive()?;
        if url.len() > MAX_URL || only.is_some_and(|seen| !seen.contains(url)) {
            continue;
        }
        let path = PathBuf::from(&entry.path);
        let there = fs::metadata(&path)
            .is_ok_and(|m| m.is_file() && m.len() == entry.size && entry.size <= MAX_FILE);
        let name = path.file_name().and_then(|n| n.to_str());
        // What would be more than the other side takes stays behind.
        let fits = total.saturating_add(entry.size) <= MAX_TOTAL;
        if let Some(name) = name.filter(|_| there && fits) {
            items.push(Item {
                kind: Kind::File,
                size: entry.size,
                url: url.to_owned(),
                name: name.to_owned(),
                saved: entry.saved,
            });
            sources.push(Source::File(path));
            total += entry.size;
        }
    }
    Ok(())
}

/// Collects what `options` asks for of account `uid`. Blocks on the disk.
pub(super) fn collect(
    model: &SharedModel,
    data: &Path,
    uid: &str,
    options: &SendOptions,
    alive: &dyn Fn() -> Result<(), Failure>,
) -> Result<Payload, Failure> {
    let (snapshot, hidden_ids) = snapshot(model, options.what, options.hidden_chats)?;
    if snapshot.account.user_id.as_str() != uid {
        return Err(Failure::NotSignedIn);
    }
    let hidden = if options.hidden_chats {
        Hidden::new([])
    } else {
        Hidden::new(hidden_ids.iter().map(String::as_str))
    };
    let mut items = Vec::new();
    let mut sources = Vec::new();
    let mut add = |kind, bytes: Vec<u8>| {
        items.push(Item {
            kind,
            size: bytes.len() as u64,
            url: String::new(),
            name: String::new(),
            saved: false,
        });
        sources.push(Source::Bytes(bytes));
    };
    // The list of hidden chats itself goes along, so that they stay hidden there.
    let list = snapshot.hidden.clone();
    let mut value = serde_json::to_value(&snapshot).map_err(|_| Failure::Damaged)?;
    hidden.scrub(&mut value);
    if let Some(list) = list {
        value["hidden"] = serde_json::to_value(list).map_err(|_| Failure::Damaged)?;
    }
    let mut seen = HashSet::new();
    addresses(&value, &mut seen);
    add(
        Kind::Snapshot,
        serde_json::to_vec(&value).map_err(|_| Failure::Damaged)?,
    );

    if let Ok(Value::Object(mut prefs)) = serde_json::from_slice(&options.prefs) {
        for part in prefs.values_mut() {
            hidden.scrub(part);
        }
        add(
            Kind::Prefs,
            serde_json::to_vec(&prefs).map_err(|_| Failure::Damaged)?,
        );
    }

    let mut cut = false;
    let mut unread = Vec::new();
    if options.what != What::Settings {
        alive()?;
        // The history is not deleted by hand while a copy of it is made.
        let _history = zalor_model::storage::use_history(uid);
        match crate::cache::history::export(data, uid, HISTORY_BUDGET) {
            Ok(Some(history)) => {
                cut = history.cut;
                add(
                    Kind::History,
                    history_lines(&history.data, &hidden, &mut seen),
                );
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!("the history cannot be read: {}", e.kind());
                unread.push(Kind::History);
            }
        }
        for (kind, bytes) in kept(data, uid, &hidden) {
            match bytes {
                Ok(bytes) => {
                    if kind == Kind::Imported {
                        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                        addresses(&value, &mut seen);
                    }
                    add(kind, bytes);
                }
                Err(Unreadable) => unread.push(kind),
            }
        }
        // Planned messages that cannot be read must not be left behind without a word.
        let writing = data.join(WRITING_DIR).join(format!("{uid}.json"));
        if let Some(bytes) = writing_part(&writing, &hidden)? {
            add(Kind::Writing, bytes);
        }
    }
    if options.what == What::All {
        // With hidden chats left out, only the files of messages that do go.
        let only = (!hidden.is_empty()).then_some(&seen);
        downloads(data, uid, only, alive, &mut items, &mut sources)?;
    }
    let mut id = [0; 16];
    OsRng.try_fill_bytes(&mut id).map_err(|_| Failure::Disk)?;
    let list = Manifest {
        id: super::wire::hex(&id),
        unread,
        version: VERSION,
        uid: uid.to_owned(),
        cut,
        items,
    };
    let manifest = serde_json::to_vec(&list).map_err(|_| Failure::Damaged)?;
    Ok(Payload {
        manifest,
        list,
        sources,
        hidden,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_of_a_hidden_chat_stays_in_any_part() {
        let hidden = Hidden::new(["u:7", "g:9"]);
        let mut value = serde_json::json!({
            "conversations": [{"id": "u:7", "title": "SECRET"}, {"id": "u:8"}],
            "profiles": [{"user_id": "7", "name": "SECRET"}],
            "messages": [{"conv": "g:9", "messages": ["SECRET"]}],
            "mentions": ["g:9", "g:1"],
            "arrangement": {"archived": {"u:7": "SECRET"}, "folders": [{"chats": ["u:7", "u:8"]}]},
            "drafts": [["g:9", "SECRET"]],
        });
        hidden.scrub(&mut value);
        let text = value.to_string();
        for gone in ["SECRET", "u:7", "g:9", "\"7\""] {
            assert!(!text.contains(gone), "{gone} in {text}");
        }
        assert!(text.contains("u:8") && text.contains("g:1"));
        let mut seen = HashSet::new();
        let lines = concat!(
            "{\"c\":\"u:7\",\"m\":{\"url\":\"https://f/secret\"}}\n",
            "{\"c\":\"u:8\",\"m\":{\"url\":\"https://f/kept\"}}\n",
        );
        let kept = history_lines(lines.as_bytes(), &hidden, &mut seen);
        assert!(!String::from_utf8_lossy(&kept).contains("secret"));
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), ["https://f/kept"]);
    }
}
