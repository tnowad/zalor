//! The queue's own copies of the pictures and files of a queued message.

use std::path::Path;

use crate::real::stores::outbox_store::{self as store, QueuedFile};

/// `data` without its location and device details, or `None` where they cannot be removed.
fn cleaned(mut data: Vec<u8>) -> Option<Vec<u8>> {
    zalor_video::scrub::scrub(&mut data).ok().map(|()| data)
}

pub(super) fn modified(meta: &std::fs::Metadata) -> Option<u64> {
    let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
    since.ok().and_then(|d| u64::try_from(d.as_millis()).ok())
}

/// The bytes of the files below `dir`.
fn dir_size(dir: &Path) -> u64 {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Copies `file` (or writes its `data`) into the queue's folder. A folder, a file too large to
/// copy, or one that cannot be, keeps its path.
pub(super) fn keep(dir: &Path, file: &mut QueuedFile, data: Option<&[u8]>, clean: bool) {
    // The name is the sender's own, and becomes one path component. Kept relative to the
    // queue's folder, which moves with the data directory.
    let relative =
        Path::new(&file.local_id.to_string()).join(zalor_model::storage::disk_name(&file.name));
    let to = dir.join(&relative);
    let folder = dir.join(file.local_id.to_string());
    let kept = (|| -> std::io::Result<bool> {
        let write = |bytes: &[u8]| {
            zalo_client::session::write_private_with(&to, bytes, true)
                .map_err(|e| std::io::Error::other(e.to_string()))
        };
        if let Some(data) = data {
            if !clean {
                write(data)?;
            } else if let Some(data) = cleaned(data.to_vec()) {
                file.size = data.len() as u64;
                write(&data)?;
            } else {
                return Ok(false);
            }
            return Ok(true);
        }
        let meta = std::fs::metadata(&file.path)?;
        file.modified = modified(&meta);
        if meta.is_dir()
            || meta.len() > store::MAX_COPY_BYTES
            || dir_size(dir).saturating_add(meta.len()) > store::MAX_COPIES_BYTES
        {
            return Ok(false);
        }
        if clean {
            // One that cannot be cleaned is not copied: its send cleans it, or refuses it.
            let Some(data) = cleaned(std::fs::read(&file.path)?) else {
                return Ok(false);
            };
            file.size = data.len() as u64;
            write(&data)?;
            return Ok(true);
        }
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&folder)?;
        std::fs::copy(&file.path, &to)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600))?;
        }
        // A kill now must not leave a queue that names a copy which is not all there.
        std::fs::File::open(&to)?.sync_all()?;
        Ok(true)
    })();
    match kept {
        Ok(true) => file.path = relative,
        Ok(false) => {}
        Err(e) => log::warn!("cannot keep a queued file: {}", e.kind()),
    }
    if let Ok((w, h)) = image::image_dimensions(dir.join(&file.path)) {
        (file.width, file.height) = (w, h);
    }
}
