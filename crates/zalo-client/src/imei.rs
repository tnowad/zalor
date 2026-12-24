//! The device id (`imei`, `z_uuid` in the official client).
//!
//! Format: `<uuid v4>-<md5_hex(user agent)>`, e.g.
//! `1b4e28ba-2fa1-41d2-883f-0016d3cca427-<32 hex>`. Zalo PC builds it in
//! `getZaloClientID()` (`docs/re/pc-network.md` §2.1); zca-js has the same
//! recipe in `generateZaloUUID` (`zca-js/src/utils.ts`, MIT, `© 2024-2025
//! RFS-ADRENO, truong9c2208, JustKemForFun`). The md5 binds the id to the user
//! agent, so the two are generated and persisted together and must be sent
//! together.
//!
//! The user agent of Zalo PC's login and main windows is
//! `ZaloPC-${process.platform}-${zpw_type}v${zpw_ver}`, e.g.
//! `ZaloPC-linux-25v698`, with no browser tokens
//! (`docs/re/capture-2026-12-06-qr-login.md` §2.5); see [`zalo_pc_user_agent`].
//! Whether the official imei hashes exactly that string is not verified yet
//! (the capture redacts the imei).

use std::fs;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::http::{ClientInfo, DEFAULT_ZPW_VER, native_zpw_type};
use crate::login::qr::ServerHints;
use crate::session::{Session, data_dir, write_private};

/// File name of the device id inside the data directory.
pub const DEVICE_FILE: &str = "device.json";

/// Node's `process.platform` for this OS (`linux`, `darwin`, `win32`).
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    }
}

/// `ZaloPC-${platform}-${zpw_type}v${zpw_ver}`, the user agent of Zalo PC's
/// login and main windows (main.js template; `ZaloPC-linux-25v698` on the
/// wire).
pub fn zalo_pc_user_agent(platform: &str, zpw_type: u32, zpw_ver: u32) -> String {
    format!("ZaloPC-{platform}-{zpw_type}v{zpw_ver}")
}

/// [`zalo_pc_user_agent`] for this OS, the given `zpw_type` and
/// [`DEFAULT_ZPW_VER`].
pub fn default_user_agent(zpw_type: u32) -> String {
    zalo_pc_user_agent(platform(), zpw_type, DEFAULT_ZPW_VER)
}

/// `25` from `ZaloPC-linux-25v698`; `None` for other user agents.
pub fn zpw_type_from_user_agent(ua: &str) -> Option<u32> {
    let last = ua.strip_prefix("ZaloPC-")?.rsplit('-').next()?;
    last.split_once('v')?.0.parse().ok()
}

/// A device identity: the imei, the user agent it was derived from, the
/// `computer_name` sent at login, and the `getServerInfo` hints stored for
/// this device.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceId {
    pub imei: String,
    pub user_agent: String,
    pub computer_name: String,
    /// `sp_mtn` / `bkt` from the last `getServerInfo` answer (-1/-1 until
    /// one is stored, as on a fresh official profile).
    #[serde(default)]
    pub server_hints: ServerHints,
}

zalo_redact::redacted_debug!(
    struct DeviceId {}
);

/// What [`DeviceId::for_user_agent`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceStatus {
    /// The stored identity matches the user agent and is used as is.
    Existing,
    /// There was none; a new one was generated.
    Created,
    /// The stored identity was derived from another user agent (the imei
    /// embeds md5(UA)), so a new one replaced it: the device id changed.
    Replaced { previous_user_agent: String },
}

impl DeviceStatus {
    /// Whether the identity has to be saved.
    pub fn is_new(&self) -> bool {
        !matches!(self, Self::Existing)
    }
}

impl DeviceId {
    /// The identity a stored session was made with: `stored` when its imei is
    /// the session's, else the session's imei with this OS's
    /// [`default_user_agent`] and host name (the device file was replaced or
    /// lost; the imei still has to match the session).
    pub fn for_session(stored: Option<Self>, session: &Session) -> Self {
        stored
            .filter(|d| d.imei == session.imei)
            .unwrap_or_else(|| Self {
                imei: session.imei.clone(),
                user_agent: default_user_agent(native_zpw_type()),
                computer_name: host_name(),
                server_hints: ServerHints::default(),
            })
    }

    /// The [`ClientInfo`] for this device: its imei and computer name, and
    /// the `zpw_type` its user agent names (this OS's otherwise).
    pub fn client_info(&self) -> ClientInfo {
        let mut info = ClientInfo::new(&self.imei, &self.computer_name);
        info.zpw_type = zpw_type_from_user_agent(&self.user_agent).unwrap_or_else(native_zpw_type);
        info
    }

    /// A fresh identity.
    pub fn generate(user_agent: &str, computer_name: &str) -> Result<Self> {
        Ok(Self {
            imei: generate_imei(user_agent)?,
            user_agent: user_agent.to_owned(),
            computer_name: computer_name.to_owned(),
            server_hints: ServerHints::default(),
        })
    }

    /// The identity to use with `user_agent`: `stored` if its imei was
    /// derived from that user agent, otherwise a fresh one (with fresh
    /// server hints, like a new official profile). Nothing is written; save
    /// the result when [`DeviceStatus::is_new`].
    pub fn for_user_agent(
        stored: Option<Self>,
        user_agent: &str,
        computer_name: &str,
    ) -> Result<(Self, DeviceStatus)> {
        match stored {
            Some(d) if d.matches_user_agent(user_agent) => Ok((
                Self {
                    user_agent: user_agent.to_owned(),
                    ..d
                },
                DeviceStatus::Existing,
            )),
            Some(d) => Ok((
                Self::generate(user_agent, computer_name)?,
                DeviceStatus::Replaced {
                    previous_user_agent: d.user_agent,
                },
            )),
            None => Ok((
                Self::generate(user_agent, computer_name)?,
                DeviceStatus::Created,
            )),
        }
    }

    /// [`DeviceId::for_user_agent`] on the identity at `path`, saving it when
    /// it is new. Migrates identities made for another user agent (such as
    /// the browser-style UA older zalor versions used).
    pub fn load_for_user_agent(
        path: &Path,
        user_agent: &str,
        computer_name: &str,
    ) -> Result<(Self, DeviceStatus)> {
        let (id, status) = Self::for_user_agent(Self::load(path)?, user_agent, computer_name)?;
        if status.is_new() {
            id.save(path)?;
        }
        Ok((id, status))
    }

    /// Reads the identity at `path`, or creates and saves one. A stored
    /// identity always wins, whatever its user agent; use
    /// [`DeviceId::load_for_user_agent`] to keep the imei and the UA in step.
    pub fn load_or_create(path: &Path, user_agent: &str, computer_name: &str) -> Result<Self> {
        if let Some(id) = Self::load(path)? {
            return Ok(id);
        }
        let id = Self::generate(user_agent, computer_name)?;
        id.save(path)?;
        Ok(id)
    }

    /// Reads the identity at `path`; `None` if there is none yet.
    pub fn load(path: &Path) -> Result<Option<Self>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let id: Self = serde_json::from_slice(&bytes)?;
        if !is_valid_imei(&id.imei) {
            return Err(Error::Storage(format!(
                "invalid imei in {}",
                path.display()
            )));
        }
        Ok(Some(id))
    }

    /// Writes the identity to `path` (0600 on Unix), replacing any old one.
    pub fn save(&self, path: &Path) -> Result<()> {
        write_private(path, &serde_json::to_vec_pretty(self)?)
    }

    /// Whether the imei's md5 suffix was derived from `user_agent`.
    pub fn matches_user_agent(&self, user_agent: &str) -> bool {
        self.imei
            .rsplit('-')
            .next()
            .is_some_and(|h| h == md5_hex(user_agent.as_bytes()))
    }

    /// `<data_dir>/device.json`.
    pub fn default_path() -> Result<PathBuf> {
        Ok(data_dir()?.join(DEVICE_FILE))
    }

    /// [`DeviceId::load_for_user_agent`] at the default path with this
    /// OS's [`default_user_agent`] and host name.
    pub fn load_or_create_default() -> Result<(Self, DeviceStatus)> {
        Self::load_for_user_agent(
            &Self::default_path()?,
            &default_user_agent(native_zpw_type()),
            &host_name(),
        )
    }
}

/// `uuid_v4 + "-" + md5_hex(user_agent)`.
pub fn generate_imei(user_agent: &str) -> Result<String> {
    Ok(format!("{}-{}", uuid_v4()?, md5_hex(user_agent.as_bytes())))
}

/// Checks the `<8>-<4>-<4>-<4>-<12>-<32>` lower-case hex shape.
pub fn is_valid_imei(imei: &str) -> bool {
    let parts: Vec<&str> = imei.split('-').collect();
    let lens = [8, 4, 4, 4, 12, 32];
    parts.len() == lens.len()
        && parts
            .iter()
            .zip(lens)
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// The host name (`os.hostname()`), or `"zalor"` when it cannot be read.
pub fn host_name() -> String {
    let from_env = ["HOSTNAME", "COMPUTERNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok());
    from_env
        .or_else(|| fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "zalor".to_owned())
}

fn uuid_v4() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).map_err(|e| Error::Storage(format!("getrandom: {e}")))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex(&b);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    ))
}

fn md5_hex(data: &[u8]) -> String {
    hex(&Md5::digest(data))
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(HEX[usize::from(b >> 4)]));
        s.push(char::from(HEX[usize::from(b & 0x0f)]));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn user_agent_zpw_type() {
        assert_eq!(zpw_type_from_user_agent("ZaloPC-linux-25v698"), Some(25));
        assert_eq!(zpw_type_from_user_agent("ZaloPC-win32-24v698"), Some(24));
        assert_eq!(zpw_type_from_user_agent("Mozilla/5.0"), None);
    }

    #[test]
    fn device_for_a_stored_session() {
        let ua = zalo_pc_user_agent("linux", 30, 698);
        let device = DeviceId::generate(&ua, "box").unwrap();
        let session = Session {
            uid: "1".into(),
            imei: device.imei.clone(),
            zpw_enk: String::new(),
            cookies: Vec::new(),
            refresh_token: None,
            hosts: crate::HostMap::new(),
            created_at: 0,
            socket_settings: None,
            send2me_id: None,
            extra_ver: None,
            task_setting: None,
            important_msg_config: None,
            pin_limits: None,
        };
        let same = DeviceId::for_session(Some(device.clone()), &session);
        assert_eq!(same, device);
        assert_eq!(same.client_info().zpw_type, 30);
        assert_eq!(same.client_info().imei, device.imei);
        let other = DeviceId::generate(&ua, "box").unwrap();
        let rebuilt = DeviceId::for_session(Some(other), &session);
        assert_eq!(rebuilt.imei, session.imei);
        assert_eq!(rebuilt.client_info().zpw_type, native_zpw_type());
    }

    #[test]
    fn imei_shape_and_ua_binding() {
        let a = generate_imei("UA").unwrap();
        let b = generate_imei("UA").unwrap();
        assert!(is_valid_imei(&a), "{a}");
        assert_ne!(a, b);
        assert_eq!(a.len(), 69);
        assert_eq!(&a[37..], &md5_hex(b"UA"));
        assert_eq!(a.as_bytes()[14], b'4', "version nibble");
        assert!(
            matches!(a.as_bytes()[19], b'8' | b'9' | b'a' | b'b'),
            "variant"
        );
        assert!(!is_valid_imei("not-an-imei"));
    }

    #[test]
    fn md5_known_answer() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn persisted_id_is_stable() {
        let dir = TempDir::new("imei");
        let path = dir.path().join(DEVICE_FILE);
        let first = DeviceId::load_or_create(&path, "UA-1", "box").unwrap();
        let again = DeviceId::load_or_create(&path, "UA-2", "other").unwrap();
        assert_eq!(first, again);
        assert_eq!(again.user_agent, "UA-1");
        assert!(again.matches_user_agent("UA-1") && !again.matches_user_agent("UA-2"));
        assert_eq!(DeviceId::load(&path).unwrap(), Some(first));
        assert_eq!(DeviceId::load(&dir.path().join("none.json")).unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::write(
            &path,
            r#"{"imei":"x","user_agent":"u","computer_name":"c"}"#,
        )
        .unwrap();
        assert!(DeviceId::load_or_create(&path, "UA", "box").is_err());
    }

    #[test]
    fn official_user_agent() {
        assert_eq!(zalo_pc_user_agent("linux", 25, 698), "ZaloPC-linux-25v698");
        let ua = default_user_agent(23);
        assert!(ua.starts_with("ZaloPC-") && ua.ends_with("-23v698"), "{ua}");
        assert!(ua.contains(platform()));
    }

    #[test]
    fn identity_follows_the_user_agent() {
        let dir = TempDir::new("imei-ua");
        let path = dir.path().join(DEVICE_FILE);
        // A device.json from before server_hints existed, with the old
        // browser-style UA.
        let old_ua = "Mozilla/5.0 (X11; Linux x86_64) ZaloPC/26.11.20";
        let mut old = DeviceId::generate(old_ua, "box").unwrap();
        old.server_hints = ServerHints { sp_mtn: 0, bkt: 2 };
        let legacy = format!(
            r#"{{"imei":"{}","user_agent":"{old_ua}","computer_name":"box"}}"#,
            old.imei
        );
        fs::write(&path, legacy).unwrap();
        let loaded = DeviceId::load(&path).unwrap().unwrap();
        assert_eq!(loaded.server_hints, ServerHints::default());

        let (id, status) =
            DeviceId::load_for_user_agent(&path, "ZaloPC-linux-25v698", "box").unwrap();
        assert_eq!(
            status,
            DeviceStatus::Replaced {
                previous_user_agent: old_ua.into()
            }
        );
        assert_ne!(id.imei, old.imei);
        assert!(id.matches_user_agent("ZaloPC-linux-25v698"));
        assert_eq!(DeviceId::load(&path).unwrap().as_ref(), Some(&id));

        // Same UA again: kept, stored hints included.
        let mut stored = id.clone();
        stored.server_hints = ServerHints { sp_mtn: 0, bkt: 5 };
        stored.save(&path).unwrap();
        let (again, status) =
            DeviceId::load_for_user_agent(&path, "ZaloPC-linux-25v698", "other").unwrap();
        assert_eq!(status, DeviceStatus::Existing);
        assert_eq!(again, stored);

        // Not saved by for_user_agent itself.
        let (fresh, status) = DeviceId::for_user_agent(None, "UA", "box").unwrap();
        assert_eq!(status, DeviceStatus::Created);
        assert!(status.is_new() && fresh.matches_user_agent("UA"));
        assert_eq!(DeviceId::load(&path).unwrap(), Some(stored));
    }
}
