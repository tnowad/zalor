//! A small file that is written whole, kept plain (`<name>`) or sealed (`<name>.s`). A version
//! of zalor that does not know sealed files finds none, and leaves it alone.
//!
//! A plain file beside a sealed one is the newer of the two: it was written without the key, or
//! by an older zalor. At every point of a write that leaves both, the plain one is what was
//! last written.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{Blob, key, open_blob, seal_blob};
use crate::session::write_private_with;

/// Where the sealed form of `plain` is.
pub fn sealed_path(plain: &Path) -> PathBuf {
    let mut name = plain.as_os_str().to_owned();
    name.push(".s");
    PathBuf::from(name)
}

/// What is stored of one file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// What the plain file holds.
    pub plain: Option<Vec<u8>>,
    /// What the sealed file holds.
    pub sealed: Option<Vec<u8>>,
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn gone(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Reads both forms. `PermissionDenied` when the sealed one cannot be opened now: it is left as
/// it is, and must not be written over. A damaged one is set aside (`.damaged`).
pub fn load(root: &Path, uid: &str, context: &str, plain: &Path) -> io::Result<Kept> {
    let sealed = sealed_path(plain);
    let opened = match read(&sealed)? {
        None => None,
        Some(file) => match open_blob(root, uid, context, file) {
            Blob::Bytes {
                bytes,
                sealed: true,
            } => Some(bytes),
            Blob::Locked => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "sealed, and no key",
                ));
            }
            Blob::Bytes { .. } | Blob::Damaged => {
                let mut aside = sealed.clone().into_os_string();
                aside.push(".damaged");
                fs::rename(&sealed, aside)?;
                None
            }
        },
    };
    Ok(Kept {
        plain: read(plain)?,
        sealed: opened,
    })
}

/// Writes `bytes`, sealed when there is a key. `sync` as for [`write_private_with`].
pub fn save(
    root: &Path,
    uid: &str,
    context: &str,
    plain: &Path,
    bytes: &[u8],
    sync: bool,
) -> io::Result<()> {
    let write =
        |path: &Path, bytes: &[u8]| write_private_with(path, bytes, sync).map_err(io::Error::other);
    if key(root, uid).is_none() {
        return write(plain, bytes);
    }
    let changing = plain.exists();
    if changing {
        write(plain, bytes)?;
    }
    write(&sealed_path(plain), &seal_blob(root, uid, context, bytes)?)?;
    if changing {
        gone(plain)?;
    }
    Ok(())
}

/// Removes it: the sealed form only with the key at hand.
pub fn remove(root: &Path, uid: &str, plain: &Path) -> io::Result<()> {
    if key(root, uid).is_some() {
        gone(&sealed_path(plain))?;
    }
    gone(plain)
}
