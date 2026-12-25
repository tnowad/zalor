//! How a history's files are kept: plain, or sealed with the account's key
//! ([`zalo_client::at_rest`]). Sealed files have names of their own, so that a version of zalor
//! that does not know them neither reads nor rewrites them (it still removes them with their
//! folder on "Delete history" and sign-out).

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use zalo_client::at_rest::{DataKey, HEADER, Opened};

use super::super::store::{read_file, write_file};

/// The extension of a segment, and of its search signature, plain and sealed.
const PLAIN: (&str, &str) = ("seg", "idx");
const SEALED: (&str, &str) = ("sseg", "sidx");
pub(super) const META: &str = "meta";
pub(super) const SEALED_META: &str = "meta.s";

#[derive(Clone, Default)]
pub(crate) struct Codec(pub(super) Option<Arc<DataKey>>);

/// What a file holds.
pub(super) struct Content {
    pub bytes: Vec<u8>,
    /// Where an append goes: what follows is what an interrupted one left.
    pub len: u64,
    /// Part of it did not open.
    pub damaged: bool,
}

/// What a sealed file is bound to: its folder and name.
fn context(path: &Path) -> String {
    let name = |p: Option<&Path>| {
        p.and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    format!("messages/{}/{}", name(path.parent()), name(Some(path)))
}

fn sealed(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x == SEALED.0 || x == SEALED.1)
        || path.file_name().is_some_and(|n| n == SEALED_META)
}

/// The signature file of the segment at `path`.
pub(super) fn signature_path(segment: &Path) -> std::path::PathBuf {
    let extension = if sealed(segment) { SEALED.1 } else { PLAIN.1 };
    segment.with_extension(extension)
}

/// The segment a signature file belongs to; `None` for another file.
pub(super) fn signed_segment(path: &Path) -> Option<std::path::PathBuf> {
    let extension = path.extension()?;
    [PLAIN, SEALED]
        .into_iter()
        .find(|pair| extension == pair.1)
        .map(|pair| path.with_extension(pair.0))
}

/// Whether the conversation folder has plain or sealed history files.
pub(super) fn holds(dir: &Path, sealed_ones: bool) -> bool {
    let (extension, meta) = if sealed_ones {
        (SEALED.0, SEALED_META)
    } else {
        (PLAIN.0, META)
    };
    fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            let name = e.file_name();
            name == meta || Path::new(&name).extension().is_some_and(|x| x == extension)
        })
    })
}

impl Codec {
    /// With the key of `uid`, when it is at hand.
    pub(crate) fn of(root: &Path, uid: &str) -> Self {
        Self(zalo_client::at_rest::key(root, uid))
    }

    pub(crate) fn has_key(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn meta(&self) -> &'static str {
        if self.0.is_some() { SEALED_META } else { META }
    }

    pub(super) fn segment(&self, number: u64) -> String {
        let extension = if self.0.is_some() { SEALED.0 } else { PLAIN.0 };
        format!("{number:010}.{extension}")
    }

    /// The number of the segment file `name`, when it is one of this kind.
    pub(super) fn number(&self, name: &str) -> Option<u64> {
        let extension = if self.0.is_some() { SEALED.0 } else { PLAIN.0 };
        name.strip_suffix(extension)?
            .strip_suffix('.')?
            .parse()
            .ok()
    }

    /// What the file at `path` holds. An error for one sealed under a key that is not at hand:
    /// it is left as it is.
    pub(super) fn read(&self, path: &Path) -> io::Result<Content> {
        let file = read_file(path)?;
        if !sealed(path) {
            let len = file.len() as u64;
            return Ok(Content {
                bytes: file,
                len,
                damaged: false,
            });
        }
        let locked = || io::Error::new(io::ErrorKind::PermissionDenied, "sealed, and no key");
        match self
            .0
            .as_ref()
            .ok_or_else(locked)?
            .open(&context(path), &file)
        {
            Opened::Records {
                bytes,
                len,
                damaged,
            } => Ok(Content {
                bytes,
                len,
                damaged,
            }),
            Opened::WrongKey => Err(locked()),
            Opened::NotSealed => Ok(Content {
                bytes: Vec::new(),
                len: 0,
                damaged: true,
            }),
        }
    }

    /// [`Self::read`] of a file that was written whole: anything short of all of it is damage.
    pub(super) fn read_whole(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        let content = self.read(path)?;
        let whole =
            !content.damaged && (!sealed(path) || fs::symlink_metadata(path)?.len() == content.len);
        Ok(whole.then_some(content.bytes))
    }

    /// The bytes of a whole new file holding `plain`.
    pub(super) fn encode(&self, path: &Path, plain: Vec<u8>) -> io::Result<Vec<u8>> {
        match &self.0 {
            Some(key) if sealed(path) => key.seal(&context(path), &plain),
            _ => Ok(plain),
        }
    }

    /// The bytes that add `plain` to the file of `len` bytes.
    pub(super) fn appended(&self, path: &Path, len: u64, plain: Vec<u8>) -> io::Result<Vec<u8>> {
        match &self.0 {
            Some(key) if sealed(path) => {
                let at = usize::try_from(len)
                    .ok()
                    .filter(|&at| at >= HEADER)
                    .ok_or_else(|| io::Error::other("not a sealed file"))?;
                key.record(&context(path), at, &plain)
            }
            _ => Ok(plain),
        }
    }

    /// Replaces the file at `path` with `plain`, sealed when the name says so.
    pub(super) fn write(&self, path: &Path, plain: Vec<u8>) -> io::Result<u64> {
        let bytes = self.encode(path, plain)?;
        write_file(path, &bytes)?;
        Ok(bytes.len() as u64)
    }
}
