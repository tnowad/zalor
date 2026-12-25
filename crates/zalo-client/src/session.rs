//! The persisted login session and where it is stored.
//!
//! The official client keeps `zpw_sek` in its cookie store, the refresh token
//! (`zpw_kt`) in a local table and fetches `zpw_enk` again on every start
//! (`docs/re/pc-network.md` §5). zalor persists all of them so a restart does
//! not need a new QR scan. Secrets go to the OS keyring when the `keyring`
//! feature is on and a keyring is reachable; otherwise they stay in the
//! session file, which is created with mode 0600 on Unix.

use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::hosts::HostMap;
use crate::http::StoredCookie;
use crate::roster::Roster;
use crate::seal::SealedSecrets;

/// File name of the session inside the data directory.
pub const SESSION_FILE: &str = "session.json";
/// Keyring service name.
pub const KEYRING_SERVICE: &str = "zalor";

/// A logged-in session.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// Account id (64-bit, kept as a string).
    pub uid: String,
    /// Device id the session is bound to.
    pub imei: String,
    /// Base64 session AES key from `getLoginInfo`. Secret.
    pub zpw_enk: String,
    /// Cookie jar contents, including `zpw_sek`. Secret.
    pub cookies: Vec<StoredCookie>,
    /// `zpw_kt` from the QR confirm, used by `/api/exta/rnw`. Secret.
    pub refresh_token: Option<String>,
    pub hosts: HostMap,
    /// Unix milliseconds.
    pub created_at: u64,
    /// `settings.features.socket` of `getLoginInfo` (else `getServerInfo`'s
    /// `setttings`), kept for the realtime ping interval
    /// ([`crate::realtime::config_from_session`]). Not secret. Absent in
    /// sessions saved before it was stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket_settings: Option<Value>,
    /// `send2me_id` of `getLoginInfo`: the "My Documents" (send to me) pseudo account, which
    /// the chat list always shows. Not secret. Absent in sessions saved before it was stored
    /// (a new `zalor login` fills it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send2me_id: Option<String>,
    /// `extra_ver` of `getLoginInfo`: the server's list versions at login
    /// ([`crate::versions::ServerVersions`]). Not secret. Only believed for a short time after
    /// the login ([`crate::versions::EXTRA_VER_TRUST_MS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_ver: Option<Value>,
    /// `settings.features.task_setting` of `getLoginInfo` (else `getServerInfo`): the To-do
    /// feature's switch (`enable_feature`, 1 = on) and timings. The PC client's default is off
    /// (`enable_feature: 0`) until the server turns it on, and it asks nothing of the board
    /// while off (`getAllTodos`). Not secret. Absent in sessions saved before it was stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_setting: Option<Value>,
    /// `settings.features.important_msg_config`: whether messages may be marked important or
    /// urgent (`enable_mark_urgency`, the PC's default is off) and their limits. Not secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub important_msg_config: Option<Value>,
    /// How many conversations may be pinned ([`PinLimits`]). Not secret. Absent in sessions
    /// saved before it was stored: the client then leaves the limit to the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_limits: Option<PinLimits>,
}

/// The pinned-conversation limits of the two chat-list tabs, from the sign-in settings
/// (`settings.common.limit_pin_messages`, `settings.features.pin_setting.maxPinOther`; 5 each
/// when unset, as the PC client).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinLimits {
    pub focused: u32,
    pub other: u32,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("uid", &self.uid)
            .field("imei", &"<redacted>")
            .field("zpw_enk", &"<redacted>")
            .field("cookies", &format_args!("<{} cookies>", self.cookies.len()))
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("hosts", &self.hosts)
            .field("created_at", &self.created_at)
            .field("socket_settings", &self.socket_settings)
            .field("send2me_id", &self.send2me_id.as_ref().map(|_| "<set>"))
            .field("extra_ver", &self.extra_ver)
            .field("task_setting", &self.task_setting)
            .field("important_msg_config", &self.important_msg_config)
            .field("pin_limits", &self.pin_limits)
            .finish()
    }
}

/// The secret part of a [`Session`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSecrets {
    pub zpw_enk: String,
    pub cookies: Vec<StoredCookie>,
    pub refresh_token: Option<String>,
}

impl Session {
    /// Moves the secrets out, leaving empty values behind.
    pub fn take_secrets(&mut self) -> SessionSecrets {
        SessionSecrets {
            zpw_enk: std::mem::take(&mut self.zpw_enk),
            cookies: std::mem::take(&mut self.cookies),
            refresh_token: self.refresh_token.take(),
        }
    }

    pub fn put_secrets(&mut self, s: SessionSecrets) {
        self.zpw_enk = s.zpw_enk;
        self.cookies = s.cookies;
        self.refresh_token = s.refresh_token;
    }
}

/// Loads and saves a [`Session`].
///
/// Implementations do blocking I/O (files, the OS keyring); from async code
/// call them through `tokio::task::spawn_blocking`.
pub trait SessionStore: Send + Sync {
    fn load(&self) -> Result<Option<Session>>;
    fn save(&self, session: &Session) -> Result<()>;
    /// Removes the stored session (logout).
    fn clear(&self) -> Result<()>;
}

/// Where the secrets of a stored session are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretLocation {
    File,
    Keyring,
}

#[derive(Serialize, Deserialize)]
struct SessionFile {
    version: u32,
    secrets_in: SecretLocation,
    session: Session,
}

const FILE_VERSION: u32 = 1;

/// zalor's data directory (`directories::ProjectDirs`), e.g.
/// `~/.local/share/zalor` on Linux.
pub fn data_dir() -> Result<PathBuf> {
    directories::ProjectDirs::from("", "", "zalor")
        .map(|d| d.data_dir().to_path_buf())
        .ok_or_else(|| Error::Storage("no home directory".into()))
}

/// `<data_dir>/signed-out/<uid>`: files of a signed-out account still to be removed.
pub const SIGNED_OUT_DIR: &str = "signed-out";

/// A plain account id: letters, digits and `_`, so it can name a file but never a path.
pub fn is_account_id(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Notes below the data directory `root` that the files of `uid` are to be removed: the app
/// does it (at once on its own sign-out, else when it next starts) and takes the note away.
pub fn note_signed_out(root: &Path, uid: &str) -> Result<()> {
    if !is_account_id(uid) {
        return Ok(());
    }
    // Tells one sign-out from an earlier one whose note could not be removed.
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let id = format!("{at}-{}", std::process::id());
    write_private_with(&root.join(SIGNED_OUT_DIR).join(uid), id.as_bytes(), false)
}

/// Writes `bytes` to `path` atomically, readable only by the owner on Unix.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_private_with(path, bytes, true)
}

/// [`write_private`]; `sync` flushes the file to disk before the rename.
pub fn write_private_with(path: &Path, bytes: &[u8], sync: bool) -> Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    {
        let mut f = opts.open(&tmp)?;
        // The file may predate us with wider permissions.
        #[cfg(unix)]
        f.set_permissions(
            <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600),
        )?;
        f.write_all(bytes)?;
        if sync {
            f.sync_all()?;
        }
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Stores the whole session, secrets included, in one JSON file (0600).
#[derive(Debug, Clone)]
pub struct FileSessionStore {
    path: PathBuf,
}

impl FileSessionStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// `<data_dir>/session.json`.
    pub fn at_default_path() -> Result<Self> {
        Ok(Self::new(data_dir()?.join(SESSION_FILE)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> Result<Option<SessionFile>> {
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let file: SessionFile = serde_json::from_slice(&bytes)?;
        if file.version != FILE_VERSION {
            return Err(Error::Storage(format!(
                "unsupported session file version {}",
                file.version
            )));
        }
        Ok(Some(file))
    }

    fn write(&self, session: &Session, secrets_in: SecretLocation) -> Result<()> {
        let file = SessionFile {
            version: FILE_VERSION,
            secrets_in,
            session: session.clone(),
        };
        write_private(&self.path, &serde_json::to_vec_pretty(&file)?)
    }

    /// The account id of the stored session, wherever its secrets are (the file always holds
    /// the uid). `None` without a readable session file.
    pub fn stored_uid(&self) -> Option<String> {
        self.read().ok().flatten().map(|f| f.session.uid)
    }

    fn remove(&self) -> Result<()> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

impl SessionStore for FileSessionStore {
    fn load(&self) -> Result<Option<Session>> {
        match self.read()? {
            None => Ok(None),
            Some(f) if f.secrets_in == SecretLocation::File => Ok(Some(f.session)),
            Some(_) => Err(Error::Storage(
                "session secrets are in the keyring; open it with the keyring store".into(),
            )),
        }
    }

    fn save(&self, session: &Session) -> Result<()> {
        self.write(session, SecretLocation::File)
    }

    fn clear(&self) -> Result<()> {
        self.remove()
    }
}

/// A place for secrets, keyed by account name.
pub trait SecretBackend: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>>;
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    fn delete(&self, account: &str) -> Result<()>;

    /// Whether an entry that is not there is gone for good, so that what it sealed is too. A
    /// keyring can be locked or be another user's; a phone's key store cannot.
    fn loss_is_final(&self) -> bool {
        false
    }
}

/// Whether new sessions go to the keyring (the "Store login in system keyring" setting). The
/// desktop app sets it at startup from `settings.json`; [`default_store`] reads it.
static KEYRING_ENABLED: AtomicBool = AtomicBool::new(true);
/// Where the secrets of the stored session were last seen: 0 unknown or no session, 1 file,
/// 2 keyring. Kept so the UI can show the status without touching the disk or the keyring.
static LOCATION: AtomicU8 = AtomicU8::new(0);
/// The keyring failed on the last attempt to use it (not running, locked, refused the write).
static KEYRING_FAILED: AtomicBool = AtomicBool::new(false);
/// Serialises session-store operations in this process (the UI toggling the setting must not
/// interleave with a save or load).
static STORE_LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sets the "use the keyring" preference for [`default_store`].
pub fn set_keyring_enabled(on: bool) {
    KEYRING_ENABLED.store(on, Ordering::Relaxed);
}

pub fn keyring_enabled() -> bool {
    KEYRING_ENABLED.load(Ordering::Relaxed)
}

/// Where the login secrets are, as last observed; `None` before a session was seen or after
/// logout.
pub fn login_location() -> Option<SecretLocation> {
    match LOCATION.load(Ordering::Relaxed) {
        1 => Some(SecretLocation::File),
        2 => Some(SecretLocation::Keyring),
        _ => None,
    }
}

/// The keyring was tried last and did not work (so the secrets are in the file).
pub fn keyring_failed() -> bool {
    KEYRING_FAILED.load(Ordering::Relaxed)
}

fn note_location(l: Option<SecretLocation>) {
    LOCATION.store(
        match l {
            None => 0,
            Some(SecretLocation::File) => 1,
            Some(SecretLocation::Keyring) => 2,
        },
        Ordering::Relaxed,
    );
}

/// What [`SplitSessionStore::migrate`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Migration {
    NoSession,
    /// Already where the preference wants it.
    Unchanged,
    /// Secrets moved from the file into the keyring and scrubbed from the file.
    ToKeyring,
    /// Secrets moved from the keyring back into the file and deleted from the keyring.
    ToFile,
    /// Nothing was changed, and the session is still readable as before.
    Skipped(String),
}

/// Non-secret fields in a file, secrets in a [`SecretBackend`].
///
/// Rules (a bug here logs the user out, so they are strict):
/// - a keyring write counts only if it reads back equal to what was written;
/// - the file is switched to "secrets in keyring" only after that, and the file copy of the
///   secrets is only removed by that same atomic rewrite;
/// - if the keyring does not work or `use_keyring` is off, everything goes to the 0600 file;
/// - nothing is ever deleted from the keyring before the file holds the secrets again.
#[derive(Debug, Clone)]
pub struct SplitSessionStore<B> {
    file: FileSessionStore,
    backend: B,
    use_keyring: bool,
}

impl<B: SecretBackend> SplitSessionStore<B> {
    pub fn new(file: FileSessionStore, backend: B) -> Self {
        Self {
            file,
            backend,
            use_keyring: true,
        }
    }

    /// Whether secrets go to the keyring (default) or stay in the file.
    #[must_use]
    pub fn with_keyring(mut self, on: bool) -> Self {
        self.use_keyring = on;
        self
    }

    /// Whether `uid` is also remembered beside this file ([`crate::roster`]).
    fn parked(&self, uid: &str) -> bool {
        self.file
            .path()
            .parent()
            .is_some_and(|root| Roster::new(root).contains(uid))
    }

    fn account(uid: &str) -> String {
        format!("session:{uid}")
    }

    /// Writes `secrets` to the keyring and reads them back; `Ok` only if identical.
    fn put_verified(&self, uid: &str, secrets: &SessionSecrets) -> Result<()> {
        let account = Self::account(uid);
        self.backend
            .set(&account, &serde_json::to_string(secrets)?)?;
        let back = self
            .backend
            .get(&account)?
            .ok_or_else(|| Error::Storage("keyring entry missing after write".into()))?;
        let back: SessionSecrets = serde_json::from_str(&back)?;
        if &back == secrets {
            Ok(())
        } else {
            Err(Error::Storage("keyring entry differs after write".into()))
        }
    }

    /// A `session.json.tmp` left by an interrupted write holds a whole copy of the file.
    fn forget_tmp(&self) {
        let mut tmp = self.file.path().as_os_str().to_owned();
        tmp.push(".tmp");
        let _ = fs::remove_file(PathBuf::from(tmp));
    }

    /// Brings the stored session to where the preference wants its secrets. Idempotent; safe
    /// to interrupt at any point (see the type docs). Never loses the secrets: on any doubt the
    /// session is left as it was.
    pub fn migrate(&self) -> Result<Migration> {
        let _guard = lock();
        let Some(f) = self.file.read()? else {
            note_location(None);
            // A first save that was interrupted holds the secrets with nothing to use them.
            self.forget_tmp();
            return Ok(Migration::NoSession);
        };
        note_location(Some(f.secrets_in));
        match (f.secrets_in, self.use_keyring) {
            (SecretLocation::File, true) => {
                let mut public = f.session.clone();
                let secrets = public.take_secrets();
                if secrets.zpw_enk.is_empty() && secrets.cookies.is_empty() {
                    return Ok(Migration::Skipped("the file holds no secrets".into()));
                }
                if let Err(e) = self.put_verified(&f.session.uid, &secrets) {
                    KEYRING_FAILED.store(true, Ordering::Relaxed);
                    return Ok(Migration::Skipped(e.to_string()));
                }
                KEYRING_FAILED.store(false, Ordering::Relaxed);
                self.file.write(&public, SecretLocation::Keyring)?;
                note_location(Some(SecretLocation::Keyring));
                self.forget_tmp();
                Ok(Migration::ToKeyring)
            }
            (SecretLocation::Keyring, false) => {
                let account = Self::account(&f.session.uid);
                let secrets: SessionSecrets = match self.backend.get(&account) {
                    Ok(Some(raw)) => serde_json::from_str(&raw)?,
                    Ok(None) => return Ok(Migration::Skipped("no keyring entry".into())),
                    Err(e) => return Ok(Migration::Skipped(e.to_string())),
                };
                let mut full = f.session;
                full.put_secrets(secrets);
                self.file.write(&full, SecretLocation::File)?;
                // Only now, with the file holding them again, is the keyring copy removed.
                let back = self.file.read()?;
                if back.is_some_and(|b| b.secrets_in == SecretLocation::File && b.session == full)
                    && self.backend.delete(&account).is_err()
                {
                    log::warn!("the keyring entry could not be removed");
                }
                note_location(Some(SecretLocation::File));
                Ok(Migration::ToFile)
            }
            (SecretLocation::Keyring, true) => {
                // A plain save that was interrupted before the move may still lie there.
                self.forget_tmp();
                Ok(Migration::Unchanged)
            }
            _ => Ok(Migration::Unchanged),
        }
    }
}

impl<B: SecretBackend> SessionStore for SplitSessionStore<B> {
    fn load(&self) -> Result<Option<Session>> {
        let _guard = lock();
        let Some(f) = self.file.read()? else {
            note_location(None);
            return Ok(None);
        };
        note_location(Some(f.secrets_in));
        let mut session = f.session;
        if f.secrets_in == SecretLocation::Keyring {
            let raw = self
                .backend
                .get(&Self::account(&session.uid))?
                .ok_or_else(|| {
                    Error::Storage(
                        "session secrets missing from keyring, or no longer readable: sign in \
                         again"
                            .into(),
                    )
                })?;
            session.put_secrets(serde_json::from_str(&raw)?);
        }
        Ok(Some(session))
    }

    fn save(&self, session: &Session) -> Result<()> {
        let _guard = lock();
        // The previous session's keyring item, if this replaces it.
        let previous = self
            .file
            .read()
            .ok()
            .flatten()
            .filter(|f| f.secrets_in == SecretLocation::Keyring)
            .map(|f| f.session.uid);
        let mut public = session.clone();
        let secrets = public.take_secrets();
        let in_keyring = self.use_keyring && {
            let ok = self.put_verified(&session.uid, &secrets).is_ok();
            KEYRING_FAILED.store(!ok, Ordering::Relaxed);
            ok
        };
        if in_keyring {
            self.file.write(&public, SecretLocation::Keyring)?;
            note_location(Some(SecretLocation::Keyring));
            self.forget_tmp();
        } else {
            self.file.write(session, SecretLocation::File)?;
            note_location(Some(SecretLocation::File));
        }
        // Housekeeping once the new state is committed: the stale entry of the replaced
        // account, or of this one when the secrets now live in the file.
        // A remembered account's file still refers to its entry.
        if let Some(old) = previous
            && ((old != session.uid && !self.parked(&old)) || (old == session.uid && !in_keyring))
        {
            let _ = self.backend.delete(&Self::account(&old));
        }
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        let _guard = lock();
        if let Some(f) = self.file.read().ok().flatten()
            && !self.parked(&f.session.uid)
            && let Err(e) = self.backend.delete(&Self::account(&f.session.uid))
        {
            // Logging out must still take effect.
            log::warn!("the keyring entry could not be removed: {e}");
        }
        note_location(None);
        self.file.remove()?;
        self.forget_tmp();
        Ok(())
    }
}

/// [`SecretBackend`] on the OS keyring (Secret Service, Keychain, Credential
/// Manager).
#[cfg(all(feature = "keyring", not(target_os = "android")))]
#[derive(Debug, Clone)]
pub struct KeyringBackend {
    service: String,
}

#[cfg(all(feature = "keyring", not(target_os = "android")))]
impl KeyringBackend {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, account: &str) -> Result<keyring::Entry> {
        crate::session_bus::required()?;
        keyring::Entry::new(&self.service, account).map_err(|e| Error::Storage(e.to_string()))
    }
}

#[cfg(all(feature = "keyring", not(target_os = "android")))]
impl Default for KeyringBackend {
    fn default() -> Self {
        Self::new(KEYRING_SERVICE)
    }
}

#[cfg(all(feature = "keyring", not(target_os = "android")))]
impl SecretBackend for KeyringBackend {
    fn get(&self, account: &str) -> Result<Option<String>> {
        match self.entry(account)?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(Error::Storage(e.to_string())),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.entry(account)?
            .set_password(secret)
            .map_err(|e| Error::Storage(e.to_string()))
    }

    fn delete(&self, account: &str) -> Result<()> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(Error::Storage(e.to_string())),
        }
    }
}

/// The default store at the default path: keyring-backed (with a file fallback) when the
/// `keyring` feature is on and [`keyring_enabled`], plain file otherwise.
pub fn default_store() -> Result<Box<dyn SessionStore>> {
    store_at(FileSessionStore::at_default_path()?)
}

/// The store of account `uid`: the default one when it is the active account, else its parked
/// file ([`crate::roster`]), which stays where it is.
pub fn store_for(uid: &str) -> Result<Box<dyn SessionStore>> {
    let roster = Roster::new(data_dir()?);
    match roster.path(uid) {
        _ if roster.active_uid().as_deref() == Some(uid) => default_store(),
        Some(path) if roster.contains(uid) => store_at(FileSessionStore::new(path)),
        _ => Err(Error::Storage(
            "that account is not remembered on this computer".into(),
        )),
    }
}

/// Removes the login of one remembered account, active or not.
pub fn forget_account(uid: &str) -> Result<()> {
    let _guard = lock();
    let roster = Roster::new(data_dir()?);
    if let Some(sealed) = SealedSecrets::installed()? {
        return roster.forget(uid, Some(&sealed));
    }
    #[cfg(all(feature = "keyring", not(target_os = "android")))]
    {
        roster.forget(uid, Some(&KeyringBackend::default()))
    }
    #[cfg(any(not(feature = "keyring"), target_os = "android"))]
    {
        roster.forget(uid, None)
    }
}

fn store_at(file: FileSessionStore) -> Result<Box<dyn SessionStore>> {
    // A phone's sealed storage, whatever the preference says.
    if let Some(sealed) = SealedSecrets::installed()? {
        return Ok(Box::new(SplitSessionStore::new(file, sealed)));
    }
    #[cfg(all(feature = "keyring", not(target_os = "android")))]
    {
        Ok(Box::new(
            SplitSessionStore::new(file, KeyringBackend::default()).with_keyring(keyring_enabled()),
        ))
    }
    #[cfg(any(not(feature = "keyring"), target_os = "android"))]
    {
        Ok(Box::new(file))
    }
}

/// Moves the default session's secrets to where the preference wants them (see
/// [`SplitSessionStore::migrate`]). Blocking; call it off the UI thread.
pub fn migrate_default() -> Result<Migration> {
    if let Some(sealed) = SealedSecrets::installed()? {
        return SplitSessionStore::new(FileSessionStore::at_default_path()?, sealed).migrate();
    }
    #[cfg(all(feature = "keyring", not(target_os = "android")))]
    {
        SplitSessionStore::new(
            FileSessionStore::at_default_path()?,
            KeyringBackend::default(),
        )
        .with_keyring(keyring_enabled())
        .migrate()
    }
    #[cfg(any(not(feature = "keyring"), target_os = "android"))]
    {
        Ok(Migration::Unchanged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{MemorySecrets, TempDir};
    use serde_json::json;

    fn sample() -> Session {
        Session {
            uid: "123456789012345678".into(),
            imei: "1b4e28ba-2fa1-41d2-883f-0016d3cca427-0123456789abcdef0123456789abcdef".into(),
            zpw_enk: "c2VjcmV0a2V5MTIzNDU2Nw==".into(),
            cookies: vec![StoredCookie {
                name: "zpw_sek".into(),
                value: "SEK".into(),
                domain: "zaloapp.com".into(),
                host_only: false,
                path: "/".into(),
                secure: true,
                http_only: true,
                expires: Some(4_000_000_000),
            }],
            refresh_token: Some("KT".into()),
            hosts: HostMap::from_login(&json!({"zpw_service_map_v3": {"chat": ["https://c"]}})),
            created_at: 1_765_000_000_000,
            socket_settings: Some(json!({"ping_interval": 180_000})),
            send2me_id: None,
            extra_ver: None,
            task_setting: None,
            important_msg_config: None,
            pin_limits: None,
        }
    }

    #[test]
    fn debug_redacts_secrets() {
        let s = format!("{:?}", sample());
        assert!(!s.contains("SEK") && !s.contains("c2VjcmV0") && !s.contains("KT\""));
    }

    #[test]
    fn file_store_round_trip_and_permissions() {
        let dir = TempDir::new("file-store");
        let store = FileSessionStore::new(dir.path().join("nested").join(SESSION_FILE));
        assert_eq!(store.load().unwrap(), None);
        store.save(&sample()).unwrap();
        assert_eq!(store.load().unwrap(), Some(sample()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let dmode = fs::metadata(store.path().parent().unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(dmode & 0o777, 0o700);
        }
        store.clear().unwrap();
        assert_eq!(store.load().unwrap(), None);
        store.clear().unwrap();
    }

    #[test]
    fn split_store_keeps_secrets_out_of_the_file() {
        let dir = TempDir::new("split-store");
        let path = dir.path().join(SESSION_FILE);
        let secrets = MemorySecrets::default();
        let store = SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone());
        store.save(&sample()).unwrap();
        let on_disk = fs::read_to_string(&path).unwrap();
        assert!(on_disk.contains("\"keyring\""));
        assert!(
            !on_disk.contains("SEK")
                && !on_disk.contains("c2VjcmV0")
                && !on_disk.contains("\"KT\"")
        );
        assert_eq!(store.load().unwrap(), Some(sample()));
        // The plain file store refuses a keyring-backed file instead of
        // returning a session without secrets.
        assert!(FileSessionStore::new(&path).load().is_err());
        store.clear().unwrap();
        assert!(secrets.is_empty());
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn split_store_falls_back_to_file_when_backend_fails() {
        let dir = TempDir::new("split-fallback");
        let path = dir.path().join(SESSION_FILE);
        let secrets = MemorySecrets::failing();
        let store = SplitSessionStore::new(FileSessionStore::new(&path), secrets);
        store.save(&sample()).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("\"file\""));
        assert_eq!(store.load().unwrap(), Some(sample()));
        assert_eq!(FileSessionStore::new(&path).load().unwrap(), Some(sample()));
    }

    /// A keyring that can lie on reads, drop writes silently or refuse deletes.
    #[derive(Clone, Default)]
    struct Flaky {
        inner: MemorySecrets,
        /// `get` returns a different value than was stored.
        corrupt_reads: bool,
        /// `set` succeeds but stores nothing (a locked collection that swallows writes).
        drop_writes: bool,
        fail_delete: bool,
    }

    impl SecretBackend for Flaky {
        fn get(&self, account: &str) -> Result<Option<String>> {
            let v = self.inner.get(account)?;
            Ok(if self.corrupt_reads {
                v.map(|s| s.replace("SEK", "XXX"))
            } else {
                v
            })
        }
        fn set(&self, account: &str, secret: &str) -> Result<()> {
            if self.drop_writes {
                Ok(())
            } else {
                self.inner.set(account, secret)
            }
        }
        fn delete(&self, account: &str) -> Result<()> {
            if self.fail_delete {
                Err(Error::Storage("locked".into()))
            } else {
                self.inner.delete(account)
            }
        }
    }

    fn file_text(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn has_secrets(text: &str) -> bool {
        text.contains("SEK") || text.contains("c2VjcmV0")
    }

    #[cfg(unix)]
    fn assert_private(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    /// A session file that predates the keyring (secrets in the file).
    fn legacy(dir: &TempDir) -> PathBuf {
        let path = dir.path().join(SESSION_FILE);
        FileSessionStore::new(&path).save(&sample()).unwrap();
        path
    }

    const ACCOUNT: &str = "session:123456789012345678";

    #[test]
    fn migration_moves_secrets_to_the_keyring_and_scrubs_the_file() {
        let dir = TempDir::new("mig-ok");
        let path = legacy(&dir);
        let secrets = MemorySecrets::default();
        let store = SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone());
        assert!(has_secrets(&file_text(&path)));
        assert_eq!(store.migrate().unwrap(), Migration::ToKeyring);
        assert!(!has_secrets(&file_text(&path)));
        assert!(!secrets.is_empty());
        assert_eq!(store.load().unwrap(), Some(sample()));
        #[cfg(unix)]
        assert_private(&path);
        // Idempotent.
        assert_eq!(store.migrate().unwrap(), Migration::Unchanged);
        assert_eq!(store.load().unwrap(), Some(sample()));
    }

    #[test]
    fn migration_keeps_the_file_when_the_keyring_is_unavailable() {
        let dir = TempDir::new("mig-fail");
        let path = legacy(&dir);
        let before = file_text(&path);
        let store = SplitSessionStore::new(FileSessionStore::new(&path), MemorySecrets::failing());
        assert!(matches!(store.migrate().unwrap(), Migration::Skipped(_)));
        assert_eq!(file_text(&path), before);
        assert_eq!(store.load().unwrap(), Some(sample()));
    }

    #[test]
    fn migration_keeps_the_file_unless_the_keyring_reads_back_identically() {
        let dir = TempDir::new("mig-verify");
        let path = legacy(&dir);
        let before = file_text(&path);
        // Reads come back altered.
        let liar = Flaky {
            corrupt_reads: true,
            ..Flaky::default()
        };
        let store = SplitSessionStore::new(FileSessionStore::new(&path), liar);
        assert!(matches!(store.migrate().unwrap(), Migration::Skipped(_)));
        assert_eq!(file_text(&path), before);
        // Writes are swallowed: the read-back finds nothing.
        let dropper = Flaky {
            drop_writes: true,
            ..Flaky::default()
        };
        let store = SplitSessionStore::new(FileSessionStore::new(&path), dropper);
        assert!(matches!(store.migrate().unwrap(), Migration::Skipped(_)));
        assert_eq!(file_text(&path), before);
        assert_eq!(store.load().unwrap(), Some(sample()));
    }

    #[test]
    fn an_interrupted_migration_loses_nothing_and_resumes() {
        let dir = TempDir::new("mig-interrupted");
        let path = legacy(&dir);
        let secrets = MemorySecrets::default();
        // Interrupted after the keyring write, before the file was rewritten, with a stale
        // temporary file from a half-done rewrite.
        let mut copy = sample();
        let s = copy.take_secrets();
        secrets
            .set(ACCOUNT, &serde_json::to_string(&s).unwrap())
            .unwrap();
        fs::write(dir.path().join("session.json.tmp"), file_text(&path)).unwrap();
        let store = SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone());
        // Still fully readable from the file.
        assert_eq!(store.load().unwrap(), Some(sample()));
        // The next start finishes the job.
        assert_eq!(store.migrate().unwrap(), Migration::ToKeyring);
        assert!(!has_secrets(&file_text(&path)));
        assert!(!dir.path().join("session.json.tmp").exists());
        assert_eq!(store.load().unwrap(), Some(sample()));
        assert_eq!(store.migrate().unwrap(), Migration::Unchanged);
    }

    #[test]
    fn a_stale_keyring_entry_does_not_win_over_the_file() {
        let dir = TempDir::new("mig-stale");
        let path = legacy(&dir);
        let secrets = MemorySecrets::default();
        secrets
            .set(
                ACCOUNT,
                r#"{"zpw_enk":"old","cookies":[],"refresh_token":null}"#,
            )
            .unwrap();
        let store = SplitSessionStore::new(FileSessionStore::new(&path), secrets);
        assert_eq!(store.migrate().unwrap(), Migration::ToKeyring);
        assert_eq!(store.load().unwrap(), Some(sample()));
    }

    #[test]
    fn a_file_without_secrets_is_not_migrated() {
        let dir = TempDir::new("mig-empty");
        let path = dir.path().join(SESSION_FILE);
        let mut empty = sample();
        empty.take_secrets();
        FileSessionStore::new(&path).save(&empty).unwrap();
        let secrets = MemorySecrets::default();
        let store = SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone());
        assert!(matches!(store.migrate().unwrap(), Migration::Skipped(_)));
        assert!(secrets.is_empty());
    }

    #[test]
    fn migrating_without_a_session_does_nothing() {
        let dir = TempDir::new("mig-none");
        let store = SplitSessionStore::new(
            FileSessionStore::new(dir.path().join(SESSION_FILE)),
            MemorySecrets::default(),
        );
        assert_eq!(store.migrate().unwrap(), Migration::NoSession);
    }

    #[test]
    fn turning_the_keyring_off_moves_secrets_back_then_deletes_the_entry() {
        let dir = TempDir::new("mig-back");
        let path = dir.path().join(SESSION_FILE);
        let secrets = MemorySecrets::default();
        let on = SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone());
        on.save(&sample()).unwrap();
        assert!(!has_secrets(&file_text(&path)) && !secrets.is_empty());
        let off = SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone())
            .with_keyring(false);
        assert_eq!(off.migrate().unwrap(), Migration::ToFile);
        assert!(has_secrets(&file_text(&path)));
        assert!(secrets.is_empty());
        assert_eq!(FileSessionStore::new(&path).load().unwrap(), Some(sample()));
        assert_eq!(off.migrate().unwrap(), Migration::Unchanged);
        // A save while off keeps everything in the file.
        off.save(&sample()).unwrap();
        assert!(secrets.is_empty());
        assert_eq!(off.load().unwrap(), Some(sample()));
    }

    #[test]
    fn turning_the_keyring_off_with_the_entry_gone_keeps_the_file_as_is() {
        let dir = TempDir::new("mig-back-gone");
        let path = dir.path().join(SESSION_FILE);
        let secrets = MemorySecrets::default();
        SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone())
            .save(&sample())
            .unwrap();
        secrets.delete(ACCOUNT).unwrap();
        let off = SplitSessionStore::new(FileSessionStore::new(&path), secrets).with_keyring(false);
        assert!(matches!(off.migrate().unwrap(), Migration::Skipped(_)));
    }

    #[test]
    fn save_verifies_the_keyring_and_falls_back_to_the_private_file() {
        let dir = TempDir::new("save-verify");
        let path = dir.path().join(SESSION_FILE);
        for flaky in [
            Flaky {
                drop_writes: true,
                ..Flaky::default()
            },
            Flaky {
                corrupt_reads: true,
                ..Flaky::default()
            },
        ] {
            let store = SplitSessionStore::new(FileSessionStore::new(&path), flaky);
            store.save(&sample()).unwrap();
            assert!(file_text(&path).contains("\"file\""));
            assert_eq!(store.load().unwrap(), Some(sample()));
            #[cfg(unix)]
            assert_private(&path);
        }
    }

    #[test]
    fn a_keyring_that_stops_working_does_not_lose_a_refreshed_session() {
        let dir = TempDir::new("save-down");
        let path = dir.path().join(SESSION_FILE);
        let secrets = MemorySecrets::default();
        SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone())
            .save(&sample())
            .unwrap();
        let mut newer = sample();
        newer.refresh_token = Some("KT2".into());
        let store = SplitSessionStore::new(
            FileSessionStore::new(&path),
            Flaky {
                inner: secrets,
                drop_writes: true,
                ..Flaky::default()
            },
        );
        store.save(&newer).unwrap();
        assert_eq!(store.load().unwrap(), Some(newer));
    }

    #[test]
    fn logout_deletes_the_keyring_item_and_the_file() {
        let dir = TempDir::new("logout");
        let path = dir.path().join(SESSION_FILE);
        let secrets = MemorySecrets::default();
        let store = SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone());
        store.save(&sample()).unwrap();
        fs::write(dir.path().join("session.json.tmp"), "leftover").unwrap();
        store.clear().unwrap();
        assert!(secrets.is_empty());
        assert!(!path.exists() && !dir.path().join("session.json.tmp").exists());
        assert_eq!(store.load().unwrap(), None);
        // Twice is fine, and a locked keyring does not keep the user signed in.
        store.clear().unwrap();
        let locked = Flaky {
            fail_delete: true,
            ..Flaky::default()
        };
        let store = SplitSessionStore::new(FileSessionStore::new(&path), locked);
        store.save(&sample()).unwrap();
        store.clear().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn signing_in_as_another_account_removes_the_old_account_entry() {
        let dir = TempDir::new("switch");
        let path = dir.path().join(SESSION_FILE);
        let secrets = MemorySecrets::default();
        let store = SplitSessionStore::new(FileSessionStore::new(&path), secrets.clone());
        store.save(&sample()).unwrap();
        let mut other = sample();
        other.uid = "999".into();
        store.save(&other).unwrap();
        assert_eq!(secrets.get(ACCOUNT).unwrap(), None);
        assert!(secrets.get("session:999").unwrap().is_some());
        assert_eq!(store.load().unwrap(), Some(other));
    }
}
