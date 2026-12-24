//! A large file cleaned while it goes out: what changes is worked out from its headers
//! ([`zalor_video::scrub::plan_file`]) and made to each piece as it is read to be hashed,
//! encrypted or uploaded, so the file is never in memory whole.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use md5::{Digest, Md5};
use zalo_client::api::upload::UploadData;
use zalor_video::scrub::{CleanRead, Plan, plan_file};

pub(in crate::real) struct Stream {
    file: File,
    pub(in crate::real) len: u64,
    modified: Option<SystemTime>,
    plan: Arc<Plan>,
}

/// Fails when the file is not as it was when the plan was made: its details may no longer be
/// where the plan has them.
fn unchanged(file: &File, len: u64, modified: Option<SystemTime>) -> io::Result<()> {
    let now = file.metadata()?;
    if now.len() == len && now.modified().ok() == modified {
        Ok(())
    } else {
        Err(io::Error::other("the file changed while it was being sent"))
    }
}

/// A [`CleanRead`] that checks at the end that the file stayed as it was.
struct Checked {
    read: CleanRead<File>,
    file: File,
    len: u64,
    modified: Option<SystemTime>,
}

impl Read for Checked {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.read.read(buf)?;
        if n == 0 {
            unchanged(&self.file, self.len, self.modified)?;
        }
        Ok(n)
    }
}

impl Stream {
    /// Reads the headers of the file at `path`. `None` for a picture that is cleaned by writing
    /// it anew, which needs it whole. Blocking.
    pub(in crate::real) fn open(path: &Path) -> Result<Option<Self>, String> {
        let cannot = |e: io::Error| e.to_string();
        let mut file = File::open(path).map_err(cannot)?;
        let meta = file.metadata().map_err(cannot)?;
        let (len, modified) = (meta.len(), meta.modified().ok());
        let plan = plan_file(&mut file, len).map_err(|e| super::unclean(&e))?;
        Ok(plan.map(|plan| Self {
            file,
            len,
            modified,
            plan: Arc::new(plan),
        }))
    }

    /// The cleaned file from its start.
    pub(in crate::real) fn reader(&self) -> io::Result<impl Read + use<>> {
        let mut file = self.file.try_clone()?;
        file.rewind()?;
        Ok(Checked {
            read: CleanRead::new(file, self.plan.clone(), self.len),
            file: self.file.try_clone()?,
            len: self.len,
            modified: self.modified,
        })
    }

    /// The MD5 of the cleaned file, in hex. Blocking.
    pub(in crate::real) fn md5(&self) -> io::Result<String> {
        let mut read = self.reader()?;
        let mut md5 = Md5::new();
        let mut piece = vec![0; 1 << 16];
        loop {
            match read.read(&mut piece)? {
                0 => break,
                n => md5.update(&piece[..n]),
            }
        }
        Ok(md5.finalize().iter().fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        }))
    }

    /// The cleaned file for the upload, which reads it in chunks.
    pub(in crate::real) fn upload_data(self) -> io::Result<UploadData> {
        let watched = self.file.try_clone()?;
        let Self {
            file,
            len,
            modified,
            plan,
        } = self;
        Ok(UploadData::patched(
            file,
            len,
            Arc::new(move |offset, piece| {
                unchanged(&watched, len, modified)?;
                plan.apply_at(offset, piece);
                Ok(())
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_changes_after_its_headers_were_read_is_not_sent() {
        let clip =
            zalor_video::testing::TempClip::new(&zalor_video::testing::sample_clip(5, 5, 5, false));
        let stream = Stream::open(clip.path()).unwrap().unwrap();
        let mut grown = std::fs::OpenOptions::new()
            .append(true)
            .open(clip.path())
            .unwrap();
        std::io::Write::write_all(&mut grown, b"more").unwrap();
        assert!(stream.md5().is_err());
        let len = usize::try_from(stream.len).unwrap();
        assert!(stream.upload_data().unwrap().read(0, len).is_err());
    }
}
