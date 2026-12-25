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

/// What the sealed form of a file gives. Each reader has to say what it does with all three.
#[must_use]
#[derive(Debug, Default, PartialEq, Eq)]
pub enum Sealed {
    Content(Vec<u8>),
    #[default]
    Nothing,
    /// There, and not to be opened now: the key is missing, late or another. It is never
    /// written over, and nothing may report it as taken care of.
    Unreadable,
}

/// What is stored of one file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// What the plain file holds.
    pub plain: Option<Vec<u8>>,
    /// What the sealed file holds.
    pub sealed: Sealed,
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

fn open_sealed(root: &Path, uid: &str, context: &str, sealed: &Path) -> io::Result<Sealed> {
    let Some(file) = read(sealed)? else {
        return Ok(Sealed::Nothing);
    };
    Ok(match open_blob(root, uid, context, file) {
        Blob::Bytes {
            bytes,
            sealed: true,
        } => Sealed::Content(bytes),
        Blob::Locked => Sealed::Unreadable,
        Blob::Bytes { .. } | Blob::Damaged => {
            let mut aside = sealed.as_os_str().to_owned();
            aside.push(".damaged");
            fs::rename(sealed, aside)?;
            Sealed::Nothing
        }
    })
}

/// Reads both forms. A damaged sealed one is set aside (`.damaged`).
pub fn load(root: &Path, uid: &str, context: &str, plain: &Path) -> io::Result<Kept> {
    Ok(Kept {
        sealed: open_sealed(root, uid, context, &sealed_path(plain))?,
        plain: read(plain)?,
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
    // Without the key, or over what it does not open: beside, never over.
    if key(root, uid).is_none()
        || open_sealed(root, uid, context, &sealed_path(plain))? == Sealed::Unreadable
    {
        return write(plain, bytes);
    }
    let changing = plain.exists();
    if changing {
        write(plain, bytes)?;
    }
    let sealed = sealed_path(plain);
    write(&sealed, &seal_blob(root, uid, context, bytes)?)?;
    if changing {
        // Read back before the old one goes.
        let back = fs::read(&sealed)?;
        if !matches!(open_blob(root, uid, context, back), Blob::Bytes { bytes: b, .. } if b == bytes)
        {
            return Err(io::Error::other("the sealed copy differs"));
        }
        gone(plain)?;
    }
    Ok(())
}

/// Removes it: the sealed form only when it can be opened, so that what was never seen is not
/// dropped by whoever believes the file empty.
pub fn remove(root: &Path, uid: &str, context: &str, plain: &Path) -> io::Result<()> {
    let sealed = sealed_path(plain);
    if open_sealed(root, uid, context, &sealed)? != Sealed::Unreadable {
        gone(&sealed)?;
    }
    gone(plain)
}
