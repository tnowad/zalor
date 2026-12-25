//! zalor's own archive: what it may hold, how it is packed and the optional password on it.
//!
//! A password seals the archive with AES-256-GCM and a key Argon2id derives from the password.
//! Layout: [`MAGIC`], a 16-byte salt, a 12-byte nonce, then the sealed archive. The password is
//! never stored, so a forgotten one cannot be recovered.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use argon2::Argon2;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use serde::de::{DeserializeSeed, Deserializer, Error as _, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;
use std::cell::Cell;
use zalor_ui::account_prefs::FIELDS;

use super::{
    CACHE_DIR, CACHE_FILE, DRAFTS_DIR, HISTORY_DIR, HISTORY_FILE, MESSAGES_DIR, MY_STICKERS_DIR,
    OWN_STICKERS_DIR, WRITING_DIR,
};

const ARCHIVE_FORMAT: &str = "zalor-backup";
const ARCHIVE_VERSION: u32 = 1;
/// The most a restored archive may unpack to.
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

/// Which directory a file of the archive belongs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Data,
    Config,
}

/// The fixed files an archive may hold, besides the per-account chat caches ([`place_of`]).
const ARCHIVE_FILES: &[(&str, Place)] = &[
    (CACHE_FILE, Place::Data),
    (HISTORY_FILE, Place::Data),
    ("settings.json", Place::Config),
];
/// Says that the account had an app lock; the lock itself is never in an archive.
pub const LOCK_NOTE: &str = "app-lock-note.json";
/// The settings a move's file takes along (`zalor_ui::move_prefs::Portable`).
pub const MOVE_PREFS: &str = "move-prefs.json";
/// The parts a move's file could not take, for the other device to say.
pub const MOVE_UNREAD: &str = "move-unread.json";
/// The accounts' own preferences in the config directory.
const PREFS_DIR: &str = zalor_ui::account_prefs::DIR;

/// Where an archive entry goes, or `None` for a name that is not allowed. Nothing else is ever
/// written or read, so the session and other secrets in the data directory stay out, and a
/// hostile archive cannot name a path (a cache name is `chat-cache/<plain id>.json` only).
pub fn place_of(name: &str) -> Option<Place> {
    if name == LOCK_NOTE || name == MOVE_PREFS || name == MOVE_UNREAD {
        return Some(Place::Config);
    }
    if let Some((_, place)) = ARCHIVE_FILES.iter().find(|(n, _)| *n == name) {
        return Some(*place);
    }
    // A picture of a draft: `drafts/<uid>/<hash>.png`.
    if let Some((uid, picture)) = name
        .strip_prefix(DRAFTS_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.split_once('/'))
    {
        crate::cache::path_for(Path::new(""), uid)?;
        let hash = picture.strip_suffix(".png")?;
        let hex = !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_hexdigit());
        return hex.then_some(Place::Data);
    }
    let prefs = name.starts_with(PREFS_DIR);
    let uid = name
        .strip_prefix(CACHE_DIR)
        .or_else(|| name.strip_prefix(PREFS_DIR))
        .or_else(|| name.strip_prefix(DRAFTS_DIR))
        .or_else(|| name.strip_prefix(WRITING_DIR))
        .or_else(|| name.strip_prefix(HISTORY_DIR))
        .or_else(|| name.strip_prefix(MY_STICKERS_DIR))
        .or_else(|| name.strip_prefix(OWN_STICKERS_DIR))
        .or_else(|| name.strip_prefix(MESSAGES_DIR))?
        .strip_prefix('/')?
        .strip_suffix(".json")?;
    crate::cache::path_for(Path::new(""), uid)?;
    Some(if prefs { Place::Config } else { Place::Data })
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("not a zalor backup")]
    NotArchive,
    #[error("this backup is from a newer version of zalor (format {0})")]
    Newer(u32),
    #[error("the backup is damaged: {0}")]
    Damaged(String),
    #[error("the backup is too large")]
    TooLarge,
}

#[derive(Serialize, Deserialize)]
struct ArchiveFile {
    format: String,
    version: u32,
    created_ms: i64,
    files: BTreeMap<String, String>,
}

/// Packs `files` (name, bytes) into an archive. Names outside [`ARCHIVE_FILES`] are left out.
pub fn write_archive(files: &[(String, Vec<u8>)], created_ms: i64) -> io::Result<Vec<u8>> {
    let archive = ArchiveFile {
        format: ARCHIVE_FORMAT.to_owned(),
        version: ARCHIVE_VERSION,
        created_ms,
        files: files
            .iter()
            .filter(|(name, _)| place_of(name).is_some())
            .map(|(name, data)| (name.clone(), STANDARD.encode(data)))
            .collect(),
    };
    let json = serde_json::to_vec(&archive).map_err(io::Error::other)?;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&json)?;
    gz.finish()
}

/// Unpacks an archive into `(name, bytes)` of the files [`place_of`] allows.
pub fn read_archive(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
    let mut json = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(MAX_ARCHIVE_BYTES + 1)
        .read_to_end(&mut json)
        .map_err(|_| ArchiveError::NotArchive)?;
    if json.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(ArchiveError::TooLarge);
    }
    let archive: ArchiveFile =
        serde_json::from_slice(&json).map_err(|_| ArchiveError::NotArchive)?;
    if archive.format != ARCHIVE_FORMAT {
        return Err(ArchiveError::NotArchive);
    }
    if archive.version > ARCHIVE_VERSION {
        return Err(ArchiveError::Newer(archive.version));
    }
    let mut files = Vec::new();
    for (name, data) in archive.files {
        // Unknown names are ignored, not trusted.
        if place_of(&name).is_none() {
            continue;
        }
        let data = STANDARD
            .decode(data)
            .map_err(|e| ArchiveError::Damaged(format!("{name}: {e}")))?;
        files.push((name, data));
    }
    Ok(files)
}

/// [`write_archive`] with one file at a time turned into text, straight into the compressor:
/// the same format, without a second copy of everything in memory.
pub fn write_archive_in_pieces(
    files: impl IntoIterator<Item = io::Result<(String, Vec<u8>)>>,
    created_ms: i64,
) -> io::Result<Vec<u8>> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    write!(
        gz,
        r#"{{"format":"{ARCHIVE_FORMAT}","version":{ARCHIVE_VERSION},"created_ms":{created_ms},"files":{{"#
    )?;
    let mut comma = "";
    for file in files {
        let (name, data) = file?;
        if place_of(&name).is_none() {
            continue;
        }
        let name = serde_json::to_string(&name).map_err(io::Error::other)?;
        write!(gz, "{comma}{name}:\"")?;
        let mut text = base64::write::EncoderWriter::new(&mut gz, &STANDARD);
        text.write_all(&data)?;
        text.finish()?;
        drop(text);
        gz.write_all(b"\"")?;
        comma = ",";
    }
    gz.write_all(b"}}")?;
    gz.finish()
}

/// Counts what is read, and stops an entry that grows past its limit before it is all in memory.
struct Capped<'a, R> {
    inner: R,
    since: &'a Cell<u64>,
    most: u64,
}

impl<R: Read> Read for Capped<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(out)?;
        let since = self.since.get() + n as u64;
        if since > self.most {
            return Err(io::Error::from(io::ErrorKind::FileTooLarge));
        }
        self.since.set(since);
        Ok(n)
    }
}

/// What takes the files of an archive as they are read.
pub type Each<'a> = dyn FnMut(&str, Vec<u8>) -> io::Result<()> + 'a;

struct Files<'a, 'b> {
    each: &'a mut Each<'b>,
    since: &'a Cell<u64>,
    part: u64,
}

impl<'de> DeserializeSeed<'de> for Files<'_, '_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Files<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the files")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(name) = map.next_key::<String>()? {
            self.since.set(0);
            let text = map.next_value::<String>()?;
            if place_of(&name).is_none() {
                continue;
            }
            let data = STANDARD.decode(text).map_err(A::Error::custom)?;
            if data.len() as u64 > self.part {
                return Err(A::Error::custom("a part is too large"));
            }
            (self.each)(&name, data).map_err(A::Error::custom)?;
        }
        self.since.set(0);
        Ok(())
    }
}

struct Whole<'a, 'b>(Files<'a, 'b>);

impl<'de> Visitor<'de> for Whole<'_, '_> {
    type Value = (String, u32);

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a backup")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(String, u32), A::Error> {
        let (mut format, mut version) = (String::new(), 0);
        let mut files = Some(self.0);
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "format" => format = map.next_value()?,
                "version" => version = map.next_value()?,
                "files" => match files.take() {
                    Some(files) => map.next_value_seed(files)?,
                    None => return Err(A::Error::custom("the files twice")),
                },
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok((format, version))
    }
}

/// Unpacks a compressed archive one file at a time, none longer than `part`. What `each` took is
/// only good once this returns without an error.
pub fn read_archive_in_pieces(
    compressed: impl Read,
    part: u64,
    each: &mut Each<'_>,
) -> Result<(), ArchiveError> {
    let since = Cell::new(0);
    let unpacked = Capped {
        inner: flate2::read::GzDecoder::new(compressed).take(MAX_ARCHIVE_BYTES + 1),
        since: &since,
        // The text of the longest part, and its name.
        most: part / 3 * 4 + 16 * 1024,
    };
    let mut json = serde_json::Deserializer::from_reader(io::BufReader::new(unpacked));
    let files = Files {
        each,
        since: &since,
        part,
    };
    let (format, version) = (&mut json)
        .deserialize_map(Whole(files))
        .map_err(|_| ArchiveError::NotArchive)?;
    json.end().map_err(|_| ArchiveError::NotArchive)?;
    if format != ARCHIVE_FORMAT {
        return Err(ArchiveError::NotArchive);
    }
    if version > ARCHIVE_VERSION {
        return Err(ArchiveError::Newer(version));
    }
    Ok(())
}

/// Where zalor keeps its files.
#[derive(Clone, Debug)]
pub struct Dirs {
    pub data: Option<PathBuf>,
    pub config: Option<PathBuf>,
}

impl Dirs {
    fn of(&self, place: Place) -> Option<&Path> {
        match place {
            Place::Data => self.data.as_deref(),
            Place::Config => self.config.as_deref(),
        }
    }
}

/// The per-account folders an archive holds, and where each keeps the file of `uid`.
pub fn account_files(uid: &str) -> [String; 6] {
    [
        CACHE_DIR,
        DRAFTS_DIR,
        HISTORY_DIR,
        MY_STICKERS_DIR,
        OWN_STICKERS_DIR,
        WRITING_DIR,
    ]
    .map(|dir| format!("{dir}/{uid}.json"))
}

/// The account's own preferences, in the config directory.
pub fn prefs_file(uid: &str) -> String {
    format!("{PREFS_DIR}/{uid}.json")
}

/// `settings.json` without what is other accounts'. `None` when it cannot be read, as it cannot
/// then be told apart.
pub fn own_settings(bytes: &[u8], uid: &str) -> Option<Vec<u8>> {
    let mut settings: Value = serde_json::from_slice(bytes).ok()?;
    let fields = settings.as_object_mut()?;
    // What an earlier version kept for every account together.
    for field in FIELDS {
        fields.remove(field);
    }
    fields.remove("app_lock");
    if let Some(handled) = fields.get_mut("sync_handled").and_then(Value::as_array_mut) {
        handled.retain(|owner| owner.as_str() == Some(uid));
    }
    serde_json::to_vec_pretty(&settings).ok()
}

/// Reads from `dirs` the files of account `uid` an archive holds. Missing files are left out; a
/// file that is there and cannot be read is an error, so that no backup is silently incomplete.
/// Nothing of another account is read, nor the files of earlier versions that name no account.
pub fn collect_files(dirs: &Dirs, uid: &str) -> io::Result<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    if crate::cache::path_for(Path::new(""), uid).is_none() {
        return Ok(files);
    }
    if let Some(data) = &dirs.data {
        for name in account_files(uid) {
            if name.starts_with(DRAFTS_DIR) {
                collect_drafts(data, uid, &name, &mut files)?;
                continue;
            }
            // The chat cache is a folder; the archive holds it as one document.
            let bytes = if name.starts_with("chat-cache/") {
                export_cache(data, uid)?
            } else {
                read_if_there(&data.join(&name))?
            };
            if let Some(bytes) = bytes {
                files.push((name, bytes));
            }
        }
    }
    let mut locked = zalor_ui::restored_lock::has(uid);
    if let Some(config) = &dirs.config {
        if let Some(bytes) = read_if_there(&config.join("settings.json"))? {
            locked |= settings_lock(&bytes, uid);
            let own = own_settings(&bytes, uid).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "settings.json cannot be read")
            })?;
            files.push(("settings.json".to_owned(), own));
        }
        let name = prefs_file(uid);
        if let Some(bytes) = read_if_there(&config.join(&name))? {
            files.push((name, bytes));
        }
    }
    if locked && !files.is_empty() {
        files.push((LOCK_NOTE.to_owned(), b"true".to_vec()));
    }
    Ok(files)
}

/// The drafts and their pictures, opened: the archive's own password is all that reads them.
/// An error when some are there and cannot be read now.
fn collect_drafts(
    data: &Path,
    uid: &str,
    name: &str,
    files: &mut Vec<(String, Vec<u8>)>,
) -> io::Result<()> {
    let (json, pictures) = match crate::real::draft_export(data, uid)? {
        Some(found) => found,
        // Nothing sealed: the file as it is, also one this version cannot make sense of.
        None => (
            match read_if_there(&data.join(name))? {
                Some(bytes) => bytes,
                None => return Ok(()),
            },
            Vec::new(),
        ),
    };
    files.push((name.to_owned(), json));
    for (picture, png) in pictures {
        files.push((format!("{DRAFTS_DIR}/{uid}/{picture}"), png));
    }
    Ok(())
}

/// Whether `settings.json` holds a lock of `uid`: earlier versions put it into backups.
fn settings_lock(bytes: &[u8], uid: &str) -> bool {
    serde_json::from_slice::<Value>(bytes)
        .is_ok_and(|s| s.get("app_lock").and_then(|l| l.get(uid)).is_some())
}

/// Whether the backup holding `files` was made where `uid` had an app lock.
pub fn had_app_lock(files: &[(String, Vec<u8>)], uid: &str) -> bool {
    files.iter().any(|(name, data)| {
        name == LOCK_NOTE || (name == "settings.json" && settings_lock(data, uid))
    })
}

/// The account's chat cache as one document; `None` when it has none. One that is there and
/// gives nothing is an error.
fn export_cache(data: &Path, uid: &str) -> io::Result<Option<Vec<u8>>> {
    if crate::cache::waiting(data, uid) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "part of the chat cache is encrypted and not joined yet",
        ));
    }
    if let Some(bytes) = crate::cache::export(data, uid) {
        return Ok(Some(bytes));
    }
    let Some(folder) = crate::cache::path_for(data, uid) else {
        return Ok(None);
    };
    let single = folder.with_extension("json");
    for path in [folder, single] {
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} cannot be read", path.display()),
                ));
            }
        }
    }
    Ok(None)
}

/// The bytes of `path`; `None` when there is no such file.
fn read_if_there(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
    }
}

/// Writes unpacked archive files into `dirs`. Own stickers and what is kept with them are
/// added to what is there, never written over it.
pub fn write_files(dirs: &Dirs, files: &[(String, Vec<u8>)]) -> io::Result<()> {
    for (name, data) in files {
        // Not a file there: see [`MESSAGES_DIR`].
        let Some(place) = place_of(name)
            .filter(|_| !name.starts_with(MESSAGES_DIR) && name != LOCK_NOTE && name != MOVE_PREFS)
        else {
            continue;
        };
        let Some(dir) = dirs.of(place) else {
            continue;
        };
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap_or(dir))?;
        let own = name.starts_with(OWN_STICKERS_DIR);
        if own || name.starts_with(MY_STICKERS_DIR) {
            crate::real::restore_stickers(&path, own, data)?;
            continue;
        }
        if let Some(uid) = name
            .strip_prefix(WRITING_DIR)
            .and_then(|n| n.strip_prefix('/')?.strip_suffix(".json"))
        {
            // Added, never written over: planned messages arrive switched off.
            crate::real::restore_writing(dir, uid, data)?;
            continue;
        }
        zalo_client::session::write_private_with(&path, data, true).map_err(io::Error::other)?;
    }
    Ok(())
}

// ---- the password ----------------------------------------------------------------------------

const MAGIC: &[u8] = b"ZALORBK1";

const SALT: usize = 16;

const NONCE: usize = 12;

const TAG: usize = 16;

/// Whether `bytes` is a password-protected archive.
pub fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// A key derived from a passphrase, kept instead of the passphrase itself so that archives can
/// be sealed unattended. The passphrase alone opens them ([`open`]).
#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    pub salt: [u8; SALT],
    pub key: [u8; 32],
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

impl Key {
    /// The key of `password` under `salt`; `None` if the system cannot.
    pub fn derive(password: &str, salt: [u8; SALT]) -> Option<Self> {
        let mut key = [0u8; 32];
        Argon2::default()
            .hash_password_into(password.as_bytes(), &salt, &mut key)
            .ok()?;
        Some(Self { salt, key })
    }

    /// [`Self::derive`] with a new random salt.
    pub fn new(password: &str) -> Option<Self> {
        let mut salt = [0u8; SALT];
        OsRng.try_fill_bytes(&mut salt).ok()?;
        Self::derive(password, salt)
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new((&self.key).into())
    }

    /// Seals `archive`; `None` if the system gives no randomness.
    pub fn seal(&self, archive: &[u8]) -> Option<Vec<u8>> {
        let mut nonce = [0u8; NONCE];
        OsRng.try_fill_bytes(&mut nonce).ok()?;
        let mut body = archive.to_vec();
        let tag = self
            .cipher()
            .encrypt_inout_detached(&Nonce::from(nonce), MAGIC, body.as_mut_slice().into())
            .ok()?;
        Some([MAGIC, &self.salt, &nonce, &body, &tag].concat())
    }

    /// The archive inside `sealed`, if this key sealed it.
    pub fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let rest = sealed.strip_prefix(MAGIC)?;
        let (_, rest) = rest.split_at_checked(SALT)?;
        let (nonce, rest) = rest.split_at_checked(NONCE)?;
        let (body, tag) = rest.split_at_checked(rest.len().checked_sub(TAG)?)?;
        let mut body = body.to_vec();
        let nonce: [u8; NONCE] = nonce.try_into().ok()?;
        let tag: [u8; TAG] = tag.try_into().ok()?;
        self.cipher()
            .decrypt_inout_detached(
                &Nonce::from(nonce),
                MAGIC,
                body.as_mut_slice().into(),
                &Tag::from(tag),
            )
            .ok()?;
        Some(body)
    }
}

/// Seals `archive` with `password`; `None` if the system cannot.
pub fn seal(archive: &[u8], password: &str) -> Option<Vec<u8>> {
    Key::new(password)?.seal(archive)
}

/// [`open`] in the memory the sealed file is in.
pub fn open_in_place(mut sealed: Vec<u8>, password: &str) -> Option<Vec<u8>> {
    let salt = sealed.strip_prefix(MAGIC)?.get(..SALT)?.try_into().ok()?;
    let key = Key::derive(password, salt)?;
    let start = MAGIC.len() + SALT + NONCE;
    let end = sealed.len().checked_sub(TAG).filter(|end| *end >= start)?;
    let nonce: [u8; NONCE] = sealed[MAGIC.len() + SALT..start].try_into().ok()?;
    let tag: [u8; TAG] = sealed[end..].try_into().ok()?;
    sealed.truncate(end);
    key.cipher()
        .decrypt_inout_detached(
            &Nonce::from(nonce),
            MAGIC,
            (&mut sealed[start..]).into(),
            &Tag::from(tag),
        )
        .ok()?;
    sealed.drain(..start);
    Some(sealed)
}

/// The archive inside `sealed`; `None` for a wrong password or a damaged file.
pub fn open(sealed: &[u8], password: &str) -> Option<Vec<u8>> {
    let salt = sealed.strip_prefix(MAGIC)?.get(..SALT)?.try_into().ok()?;
    Key::derive(password, salt)?.open(sealed)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zalor-archive-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn archives_round_trip_and_keep_secrets_out() {
        let files = vec![
            ("chat-cache.json".to_owned(), br#"{"version":1}"#.to_vec()),
            ("settings.json".to_owned(), b"{}".to_vec()),
            // Not on the list: dropped on the way in...
            ("session.json".to_owned(), b"SECRET COOKIES".to_vec()),
            ("../../etc/passwd".to_owned(), b"x".to_vec()),
        ];
        let archive = write_archive(&files, 1_700_000_000_000).unwrap();
        assert!(!archive.windows(14).any(|w| w == b"SECRET COOKIES"));
        let back = read_archive(&archive).unwrap();
        let names: Vec<_> = back.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["chat-cache.json", "settings.json"]);
        assert_eq!(back[0].1, br#"{"version":1}"#);
    }

    #[test]
    fn per_account_caches_are_archived_and_nothing_else_is_named() {
        for ok in [
            "chat-cache/123.json",
            "chat-cache/a_b.json",
            "chat-cache.json",
            "drafts/123.json",
        ] {
            assert_eq!(place_of(ok), Some(Place::Data), "{ok}");
        }
        for bad in [
            "chat-cache/../session.json",
            "chat-cache/a/b.json",
            "chat-cache/.json",
            "chat-cache/x.txt",
            "drafts/../session.json",
            "drafts/x.txt",
            "drafts.json",
            "list-cache/123.json",
            "download-index/123.json",
            "/chat-cache/123.json",
        ] {
            assert_eq!(place_of(bad), None, "{bad}");
        }
        let root = temp("percache");
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: None,
        };
        let data = dirs.data.as_ref().unwrap();
        fs::create_dir_all(data.join("chat-cache")).unwrap();
        fs::write(data.join("chat-cache/1.json"), b"one").unwrap();
        fs::write(data.join("chat-cache/2.json"), b"two").unwrap();
        fs::write(data.join("chat-cache/notes.txt"), b"skip").unwrap();
        fs::create_dir_all(data.join("list-cache")).unwrap();
        fs::write(data.join("list-cache/1.json"), b"derived").unwrap();
        // Drafts cannot be rebuilt, so they are archived.
        fs::create_dir_all(data.join("drafts")).unwrap();
        fs::write(data.join("drafts/1.json"), b"draft").unwrap();
        let files = collect_files(&dirs, "1").unwrap();
        let names: Vec<_> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["chat-cache/1.json", "drafts/1.json"]);
        let back = read_archive(&write_archive(&files, 1).unwrap()).unwrap();
        assert_eq!(back, files);
        // Restoring into an empty data directory recreates the per-account files.
        let fresh = Dirs {
            data: Some(root.join("fresh")),
            config: None,
        };
        write_files(&fresh, &back).unwrap();
        let fresh_data = fresh.data.as_ref().unwrap();
        assert!(!fresh_data.join("chat-cache/2.json").exists());
        assert_eq!(
            fs::read(fresh_data.join("drafts/1.json")).unwrap(),
            b"draft"
        );
        assert!(!fresh_data.join("list-cache").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    /// Messages waiting to be sent stay where they are: no backup takes them, and no archive,
    /// whoever made it, can put a queue back.
    #[test]
    fn the_send_queue_is_neither_backed_up_nor_restored() {
        let root = temp("queue");
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: None,
        };
        let queue = [
            "outbox/1.json",
            "outbox/1.times.json",
            "outbox/files/1/photo.jpg",
        ];
        for name in queue {
            let path = root.join("data").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"waiting").unwrap();
            assert_eq!(place_of(name), None, "{name}");
        }
        assert_eq!(collect_files(&dirs, "1").unwrap(), []);
        let old = queue.map(|n| (n.to_owned(), b"old".to_vec()));
        write_files(&dirs, &old).unwrap();
        for name in queue {
            assert_eq!(fs::read(root.join("data").join(name)).unwrap(), b"waiting");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn foreign_and_newer_archives_are_refused() {
        assert!(matches!(
            read_archive(b"hello"),
            Err(ArchiveError::NotArchive)
        ));
        let gz = |json: &str| {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            enc.write_all(json.as_bytes()).unwrap();
            enc.finish().unwrap()
        };
        assert!(matches!(
            read_archive(&gz(
                r#"{"format":"other","version":1,"created_ms":0,"files":{}}"#
            )),
            Err(ArchiveError::NotArchive)
        ));
        assert!(matches!(
            read_archive(&gz(
                r#"{"format":"zalor-backup","version":9,"created_ms":0,"files":{}}"#
            )),
            Err(ArchiveError::Newer(9))
        ));
        // A hostile archive naming a path outside the list gets nothing written for it.
        let hostile = gz(
            r#"{"format":"zalor-backup","version":1,"created_ms":0,"files":{"../x":"aGk=","settings.json":"e30="}}"#,
        );
        let files = read_archive(&hostile).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "settings.json");
        assert!(matches!(
            read_archive(&gz(
                r#"{"format":"zalor-backup","version":1,"created_ms":0,"files":{"settings.json":"***"}}"#
            )),
            Err(ArchiveError::Damaged(_))
        ));
    }

    #[test]
    fn only_the_password_opens_an_untouched_archive() {
        let sealed = seal(b"the chats", "mật khẩu").unwrap();
        assert!(is_sealed(&sealed));
        assert!(!sealed.windows(9).any(|w| w == b"the chats"));
        assert_eq!(open(&sealed, "mật khẩu").unwrap(), b"the chats");
        assert!(open(&sealed, "wrong").is_none());
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(open(&bent, "mật khẩu").is_none());
        assert!(open(&sealed[..20], "mật khẩu").is_none());
    }

    /// Collections, notes about people and the reminder choices are kept on this device only:
    /// they go into the backup with the account's chat cache.
    #[test]
    fn the_organizer_is_part_of_the_accounts_backup() {
        let dir = temp("organizer");
        let mut state = zalor_model::State::default();
        state.apply(zalor_model::ClientEvent::LoggedIn(zalor_model::Account {
            user_id: zalor_model::UserId::new("123"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        state.organize(|o| {
            o.birthday_days_before = 3;
            o.set_note(&zalor_model::UserId::new("7"), "likes tea")
        });
        let folder = crate::cache::path_for(&dir, "123").expect("a uid");
        crate::cache::save(&folder, &state.snapshot(10).expect("signed in")).unwrap();
        let dirs = Dirs {
            data: Some(dir.clone()),
            config: None,
        };
        let files = collect_files(&dirs, "123").unwrap();
        let (_, data) = files
            .iter()
            .find(|(name, _)| name.starts_with("chat-cache/"))
            .expect("the cache");
        let back: zalor_model::Snapshot = serde_json::from_slice(data).unwrap();
        assert_eq!(back.organizer, *state.organizer());
        fs::remove_dir_all(&dir).unwrap();
    }
}
