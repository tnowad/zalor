//! What an upload reads its chunks from: bytes in memory, or a file too big to hold there
//! (the ciphertext of an encrypted attachment, `docs/re/e2ee.md` §5.4).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, PoisonError};

use crate::error::{Error, Result};

/// The bytes of an upload.
#[derive(Clone)]
pub enum UploadData {
    Memory(Arc<[u8]>),
    /// An open file and its length. The file may already be deleted: the handle keeps it.
    File {
        file: Arc<Mutex<File>>,
        len: u64,
        /// What changes in the bytes on their way out.
        patch: Option<Patch>,
    },
}

/// Changes a piece of a file as it is read for an upload, given the piece's offset in the file.
/// An error stops the upload.
pub type Patch = Arc<dyn Fn(u64, &mut [u8]) -> std::io::Result<()> + Send + Sync>;

impl UploadData {
    /// Reads from `file`, whole.
    pub fn from_file(file: File) -> std::io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self::File {
            file: Arc::new(Mutex::new(file)),
            len,
            patch: None,
        })
    }

    /// The first `len` bytes of `file`, each piece changed by `patch`.
    pub fn patched(file: File, len: u64, patch: Patch) -> Self {
        Self::File {
            file: Arc::new(Mutex::new(file)),
            len,
            patch: Some(patch),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Memory(b) => b.len(),
            Self::File { len, .. } => usize::try_from(*len).unwrap_or(usize::MAX),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes `[start, end)`.
    pub fn read(&self, start: usize, end: usize) -> Result<Arc<[u8]>> {
        match self {
            Self::Memory(b) => Ok(b[start..end].into()),
            Self::File { file, patch, .. } => {
                let mut out = vec![0u8; end - start];
                let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
                file.seek(SeekFrom::Start(start as u64))
                    .and_then(|_| file.read_exact(&mut out))
                    .and_then(|()| match patch {
                        Some(patch) => patch(start as u64, &mut out),
                        None => Ok(()),
                    })
                    .map_err(|e| Error::Storage(format!("cannot read the upload: {e}")))?;
                Ok(out.into())
            }
        }
    }
}

impl From<Arc<[u8]>> for UploadData {
    fn from(b: Arc<[u8]>) -> Self {
        Self::Memory(b)
    }
}

impl From<Vec<u8>> for UploadData {
    fn from(b: Vec<u8>) -> Self {
        Self::Memory(b.into())
    }
}
