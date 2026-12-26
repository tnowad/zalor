//! What a platform does for the automatic backups, and the desktop's way.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use zalo_client::session::SecretBackend;

/// What the platform does for the backups. The folder is a path on the desktop and a document
/// tree's address on Android. Every method may block: none is called on the UI thread but
/// [`Self::choose_folder`].
pub trait Host: Send + Sync {
    /// The names of the files in `folder`.
    fn list(&self, folder: &str) -> io::Result<Vec<String>>;
    fn read(&self, folder: &str, name: &str) -> io::Result<Vec<u8>>;
    /// Writes a new file.
    fn write(&self, folder: &str, name: &str, bytes: &[u8]) -> io::Result<()>;
    fn remove(&self, folder: &str, name: &str) -> io::Result<()>;
    /// Renames a file of `folder`; an error where the folder cannot.
    fn rename(&self, folder: &str, from: &str, to: &str) -> io::Result<()>;
    /// Where the backup key may be kept: the desktop's keyring or the phone's Keystore. `None`
    /// where there is none, and the key then stays in memory only.
    fn secrets(&self) -> Option<Arc<dyn SecretBackend>> {
        None
    }
    /// Opens the system's folder picker, which answers with [`zalor_ui::auto_backup::Request::Folder`].
    fn choose_folder(&self) {}
    /// Whether the network is an unmetered Wi-Fi; `None` where that cannot be told.
    fn unmetered_wifi(&self) -> Option<bool> {
        None
    }
    fn charging(&self) -> Option<bool> {
        None
    }
    /// A backup made by itself failed: tell the user.
    fn failed(&self) {}
    /// A backup or a restore began (`Some`) or ended (`None`). Called on the job's thread.
    fn working(&self, _work: Option<Work>) {}
}

/// A job that can take a while, as [`Host::working`] is told of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Backup,
    Restore,
}

/// The folder as a directory: the desktop.
#[derive(Default)]
pub struct FsHost {
    /// Told when a scheduled backup fails.
    pub on_failed: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Host for FsHost {
    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        fs::read_dir(folder)?
            .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
            .collect()
    }

    fn read(&self, folder: &str, name: &str) -> io::Result<Vec<u8>> {
        fs::read(Path::new(folder).join(name))
    }

    fn write(&self, folder: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
        // A folder that went (an unplugged disk) is not made anew.
        if !Path::new(folder).is_dir() {
            return Err(io::ErrorKind::NotFound.into());
        }
        zalo_client::session::write_private_with(&Path::new(folder).join(name), bytes, true)
            // The kind says whether there was no room.
            .map_err(|e| match e {
                zalo_client::Error::Io(e) => e,
                e => io::Error::other(e),
            })
    }

    fn remove(&self, folder: &str, name: &str) -> io::Result<()> {
        fs::remove_file(Path::new(folder).join(name))
    }

    fn rename(&self, folder: &str, from: &str, to: &str) -> io::Result<()> {
        fs::rename(Path::new(folder).join(from), Path::new(folder).join(to))
    }

    /// The keyring the login uses: none while it is switched off.
    #[cfg(not(target_os = "android"))]
    fn secrets(&self) -> Option<Arc<dyn SecretBackend>> {
        zalo_client::session::keyring_enabled()
            .then(|| Arc::new(zalo_client::session::KeyringBackend::default()) as _)
    }

    /// Linux: on mains power, or a machine without a battery.
    fn charging(&self) -> Option<bool> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let supplies = fs::read_dir("/sys/class/power_supply").ok()?;
        let mut battery = false;
        for supply in supplies.flatten() {
            let read = |file| fs::read_to_string(supply.path().join(file)).unwrap_or_default();
            // A mouse's battery is not the computer's.
            if read("scope").trim() == "Device" {
                continue;
            }
            match read("type").trim() {
                "Battery" => battery = true,
                _ if read("online").trim() == "1" => return Some(true),
                _ => {}
            }
        }
        Some(!battery)
    }

    fn failed(&self) {
        if let Some(on_failed) = &self.on_failed {
            on_failed();
        }
    }
}
