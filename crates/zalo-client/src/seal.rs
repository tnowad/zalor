//! Sealing private files with a key that never leaves the phone's key store.
//!
//! The desktop keeps secrets in the OS keyring. Android has none, so the app installs a
//! [`Sealer`] backed by the Android Keystore, and then:
//!
//! - [`SealedSecrets`], the [`SecretBackend`] that stands where the keyring does (the session
//!   secrets and the E2EE store's key), keeps one sealed file per entry in `<data>/sealed/`;
//! - [`read_private`] and [`write_secret`] seal the other files that hold private keys
//!   (`trust.json`, `sync2.json`).
//!
//! Without a sealer (the desktop) they are plain 0600 files, as before.
//!
//! A file replaces what it held only after the sealed bytes were opened again and compared, by
//! an atomic rename, so an interrupted write leaves the old file or the new one. A file whose key
//! is lost is renamed to `<name>.unreadable` ([`set_aside`]); a key store that only fails for the
//! moment leaves every file as it is.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::error::{Error, Result};
use crate::login::trust::TRUST_FILE;
use crate::session::{SecretBackend, data_dir, write_private};
use crate::sync2::IDENTITY_FILE;

/// The start of a sealed file.
const MAGIC: &[u8] = b"zalor-sealed-1\n";
/// `<data_dir>/sealed`: the entries of [`SealedSecrets`].
const SEALED_DIR: &str = "sealed";
/// The waits before the key store is asked again after a failure that may pass.
const RETRIES: [Duration; 2] = [Duration::from_millis(100), Duration::from_millis(400)];

/// Why a [`Sealer`] failed. The text is for the log: it names no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealError {
    /// What was sealed cannot be opened, now or later: the key is gone or the bytes are wrong.
    Lost(String),
    /// The key store does not work at the moment.
    Unavailable(String),
}

/// Authenticated encryption under a device-bound key. `context` is authenticated but not stored:
/// bytes sealed for one file do not open as another.
pub trait Sealer: Send + Sync {
    fn seal(&self, context: &str, plain: &[u8]) -> std::result::Result<Vec<u8>, SealError>;
    fn open(&self, context: &str, sealed: &[u8]) -> std::result::Result<Vec<u8>, SealError>;
}

static SEALER: OnceLock<Arc<dyn Sealer>> = OnceLock::new();

/// Makes every later read and write of the secrets go through `sealer`. Call once, before
/// anything reads them.
pub fn install(sealer: Arc<dyn Sealer>) {
    let _ = SEALER.set(sealer);
}

fn installed() -> Option<&'static Arc<dyn Sealer>> {
    SEALER.get()
}

/// Decodes a key store bridge's reply: one status byte (0 done, 1 lost, 2 unavailable), then
/// the result or a short reason.
pub fn decode_reply(reply: &[u8]) -> std::result::Result<Vec<u8>, SealError> {
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    match reply.split_first() {
        Some((0, rest)) => Ok(rest.to_vec()),
        Some((1, rest)) => Err(SealError::Lost(text(rest))),
        Some((_, rest)) => Err(SealError::Unavailable(text(rest))),
        None => Err(SealError::Unavailable("no reply".into())),
    }
}

fn retried(
    mut call: impl FnMut() -> std::result::Result<Vec<u8>, SealError>,
) -> std::result::Result<Vec<u8>, SealError> {
    for wait in RETRIES {
        match call() {
            Err(SealError::Unavailable(_)) => std::thread::sleep(wait),
            done => return done,
        }
    }
    call()
}

fn storage(e: &SealError) -> Error {
    Error::Storage(match e {
        SealError::Lost(why) => {
            format!("the phone's key store can no longer open this file ({why})")
        }
        SealError::Unavailable(why) => format!(
            "the phone's key store does not answer ({why}); restart zalor or the phone, or sign \
             in again"
        ),
    })
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// The names [`set_aside`] uses after `<name>`: the first file ever set aside, and the latest.
pub const ASIDE_SUFFIXES: [&str; 2] = [".unreadable", ".unreadable.last"];

/// Renames `path` to `<name>.unreadable`, so that nothing is written over it. At most two are
/// kept: the first, and the latest in `<name>.unreadable.last`.
pub fn set_aside(path: &Path) -> io::Result<()> {
    let [first, last] = ASIDE_SUFFIXES.map(|suffix| with_suffix(path, suffix));
    fs::rename(path, if first.exists() { last } else { first })
}

/// Flushes the rename itself, which syncing the file does not.
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Seals `plain` into `path`, after checking that the sealed bytes open to it again.
fn write_sealed(sealer: &dyn Sealer, path: &Path, context: &str, plain: &[u8]) -> Result<()> {
    let blob = retried(|| sealer.seal(context, plain)).map_err(|e| storage(&e))?;
    let back = retried(|| sealer.open(context, &blob)).map_err(|e| storage(&e))?;
    if back != plain {
        return Err(Error::Storage(
            "what the key store sealed reads back differently".into(),
        ));
    }
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&blob);
    write_private(path, &bytes)?;
    sync_dir(path);
    Ok(())
}

/// A file's content, and whether it was stored in the clear.
type Content = (Vec<u8>, bool);

/// Reads `path`, sealed or plain, without changing anything.
fn open_file(
    sealer: &dyn Sealer,
    path: &Path,
    context: &str,
) -> Result<Option<std::result::Result<Content, SealError>>> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    Ok(Some(match bytes.strip_prefix(MAGIC) {
        Some(blob) => retried(|| sealer.open(context, blob)).map(|p| (p, false)),
        None => Ok((bytes, true)),
    }))
}

/// [`open_file`]; a file whose key is lost is set aside and reads as missing.
fn read_sealed(sealer: &dyn Sealer, path: &Path, context: &str) -> Result<Option<Content>> {
    match open_file(sealer, path, context)? {
        None => Ok(None),
        Some(Ok(found)) => Ok(Some(found)),
        Some(Err(e @ SealError::Lost(_))) => {
            log::warn!("{context}: {}; the file is kept aside", storage(&e));
            set_aside(path)?;
            Ok(None)
        }
        Some(Err(e)) => Err(storage(&e)),
    }
}

fn context_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_private_with(sealer: &dyn Sealer, path: &Path) -> Result<Option<Vec<u8>>> {
    let context = context_of(path);
    let Some((bytes, plain)) = read_sealed(sealer, path, &context)? else {
        return Ok(None);
    };
    if plain {
        // Written by an earlier version: sealed now, and left as it is if that fails.
        match write_sealed(sealer, path, &context, &bytes) {
            Ok(()) => {}
            Err(e) => log::warn!("{context} stays unsealed: {e}"),
        }
    }
    Ok(Some(bytes))
}

fn write_secret_with(sealer: &dyn Sealer, path: &Path, bytes: &[u8]) -> Result<()> {
    let context = context_of(path);
    match write_sealed(sealer, path, &context, bytes) {
        Ok(()) => Ok(()),
        // As on a desktop whose keyring fails: a private file rather than a lost key.
        Err(e) => {
            log::warn!("{context} is saved unsealed: {e}");
            write_private(path, bytes)
        }
    }
}

/// The content of a private file, `None` when there is none (or its key is lost, and it was set
/// aside). A plain file is sealed on the way when there is a sealer. An error means that the file
/// is there and must not be written over.
pub fn read_private(path: &Path) -> Result<Option<Vec<u8>>> {
    match installed() {
        Some(sealer) => read_private_with(sealer.as_ref(), path),
        None => match fs::read(path) {
            Ok(b) if b.starts_with(MAGIC) => Err(Error::Storage("the file is sealed".into())),
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        },
    }
}

/// [`read_private`] that changes nothing: for asking whose a file is.
pub fn peek_private(path: &Path) -> Option<Vec<u8>> {
    match installed() {
        Some(sealer) => open_file(sealer.as_ref(), path, &context_of(path))
            .ok()??
            .ok()
            .map(|(bytes, _)| bytes),
        None => fs::read(path).ok().filter(|b| !b.starts_with(MAGIC)),
    }
}

/// Whether the file is there and cannot be opened now: its owner is then unknown.
pub fn is_unopenable(path: &Path) -> bool {
    path.exists() && peek_private(path).is_none()
}

/// Writes a private file that holds keys, sealed when there is a sealer.
pub fn write_secret(path: &Path, bytes: &[u8]) -> Result<()> {
    match installed() {
        Some(sealer) => write_secret_with(sealer.as_ref(), path, bytes),
        None => write_private(path, bytes),
    }
}

/// The files of the data directory `root` that hold keys and are sealed in place.
const KEY_FILES: [&str; 2] = [TRUST_FILE, IDENTITY_FILE];

fn seal_key_files_with(sealer: &dyn Sealer, root: &Path) {
    for name in KEY_FILES {
        // What an interrupted plain save left is a copy of the keys.
        let _ = fs::remove_file(with_suffix(&root.join(name), ".tmp"));
        if let Err(e) = read_private_with(sealer, &root.join(name)) {
            log::warn!("{name} is left as it is: {e}");
        }
    }
}

/// Seals what an earlier version left plain, without waiting for the next login or sync to read
/// it. The session and the E2EE store move when the app signs in with them.
pub fn seal_key_files() {
    if let (Some(sealer), Ok(root)) = (installed(), data_dir()) {
        seal_key_files_with(sealer.as_ref(), &root);
    }
}

/// The [`SecretBackend`] of a phone: each entry a sealed file.
#[derive(Clone)]
pub struct SealedSecrets {
    dir: PathBuf,
    sealer: Arc<dyn Sealer>,
}

impl SealedSecrets {
    pub fn new(dir: impl Into<PathBuf>, sealer: Arc<dyn Sealer>) -> Self {
        Self {
            dir: dir.into(),
            sealer,
        }
    }

    /// The entries in the data directory, when a sealer was installed.
    pub fn installed() -> Result<Option<Self>> {
        match installed() {
            Some(sealer) => Ok(Some(Self::new(
                data_dir()?.join(SEALED_DIR),
                sealer.clone(),
            ))),
            None => Ok(None),
        }
    }

    /// The file of `account` and the context it is sealed for.
    fn entry(&self, account: &str) -> Result<(PathBuf, String)> {
        let name = account.replacen(':', "-", 1);
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(Error::Storage("not a secret's name".into()));
        }
        Ok((self.dir.join(format!("{name}.bin")), name))
    }
}

impl SecretBackend for SealedSecrets {
    fn get(&self, account: &str) -> Result<Option<String>> {
        let (path, context) = self.entry(account)?;
        let Some((bytes, plain)) = read_sealed(self.sealer.as_ref(), &path, &context)? else {
            return Ok(None);
        };
        // Only sealed bytes were ever written here.
        if plain {
            set_aside(&path)?;
            return Ok(None);
        }
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| Error::Storage("a sealed secret is not text".into()))
    }

    fn set(&self, account: &str, secret: &str) -> Result<()> {
        let (path, context) = self.entry(account)?;
        write_sealed(self.sealer.as_ref(), &path, &context, secret.as_bytes())
    }

    fn delete(&self, account: &str) -> Result<()> {
        let (path, _) = self.entry(account)?;
        for path in [with_suffix(&path, ".tmp"), path] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    /// The key never comes back once it is gone, unlike a keyring that is locked or another's.
    fn loss_is_final(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "seal_tests.rs"]
mod tests;
