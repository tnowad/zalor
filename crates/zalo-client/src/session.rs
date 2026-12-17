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

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::hosts::HostMap;
use crate::http::StoredCookie;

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
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("uid", &self.uid)
            .field("imei", &self.imei)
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
}

/// Non-secret fields in a file, secrets in a [`SecretBackend`]. If the
/// backend fails on save (no keyring daemon, size limit), everything goes to
/// the file instead.
#[derive(Debug, Clone)]
pub struct SplitSessionStore<B> {
    file: FileSessionStore,
    backend: B,
}

impl<B: SecretBackend> SplitSessionStore<B> {
    pub fn new(file: FileSessionStore, backend: B) -> Self {
        Self { file, backend }
    }

    fn account(uid: &str) -> String {
        format!("session:{uid}")
    }
}

impl<B: SecretBackend> SessionStore for SplitSessionStore<B> {
    fn load(&self) -> Result<Option<Session>> {
        let Some(f) = self.file.read()? else {
            return Ok(None);
        };
        let mut session = f.session;
        if f.secrets_in == SecretLocation::Keyring {
            let raw = self
                .backend
                .get(&Self::account(&session.uid))?
                .ok_or_else(|| Error::Storage("session secrets missing from keyring".into()))?;
            session.put_secrets(serde_json::from_str(&raw)?);
        }
        Ok(Some(session))
    }

    fn save(&self, session: &Session) -> Result<()> {
        let mut public = session.clone();
        let secrets = public.take_secrets();
        let account = Self::account(&session.uid);
        if self
            .backend
            .set(&account, &serde_json::to_string(&secrets)?)
            .is_ok()
        {
            self.file.write(&public, SecretLocation::Keyring)
        } else {
            self.file.write(session, SecretLocation::File)
        }
    }

    fn clear(&self) -> Result<()> {
        if let Some(f) = self.file.read().ok().flatten() {
            // Best effort: the entry may not exist.
            let _ = self.backend.delete(&Self::account(&f.session.uid));
        }
        self.file.remove()
    }
}

/// [`SecretBackend`] on the OS keyring (Secret Service, Keychain, Credential
/// Manager).
#[cfg(feature = "keyring")]
#[derive(Debug, Clone)]
pub struct KeyringBackend {
    service: String,
}

#[cfg(feature = "keyring")]
impl KeyringBackend {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, account: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(&self.service, account).map_err(|e| Error::Storage(e.to_string()))
    }
}

#[cfg(feature = "keyring")]
impl Default for KeyringBackend {
    fn default() -> Self {
        Self::new(KEYRING_SERVICE)
    }
}

#[cfg(feature = "keyring")]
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

/// The default store at the default path: keyring-backed with the `keyring`
/// feature, plain file otherwise.
pub fn default_store() -> Result<Box<dyn SessionStore>> {
    let file = FileSessionStore::at_default_path()?;
    #[cfg(feature = "keyring")]
    {
        Ok(Box::new(SplitSessionStore::new(
            file,
            KeyringBackend::default(),
        )))
    }
    #[cfg(not(feature = "keyring"))]
    {
        Ok(Box::new(file))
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
}
