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

/// The bytes of `from`, sealed into the queue's folder. `None` when there is no key.
fn copy_sealed(
    dir: &Path,
    local_id: u64,
    relative: &Path,
    from: &Path,
) -> Option<std::io::Result<Vec<u8>>> {
    let bytes = match std::fs::read(from) {
        Ok(bytes) => bytes,
        Err(e) => return Some(Err(e)),
    };
    store::seal_copy(dir, local_id, relative, &bytes).map(|done| done.map(|()| bytes))
}

/// Copies the bytes of `from` into a new private file and syncs it, so that a kill cannot leave
/// a queue that names a copy which is not all there. Unlike `std::fs::copy` the source's
/// permissions do not come along (a read-only one could not be synced on Windows, nor removed),
/// and the sync has the handle that wrote: Windows refuses to flush one opened for reading.
fn copy_private(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let done = options.open(to).and_then(|mut copy| {
        std::io::copy(&mut source, &mut copy)?;
        copy.sync_all()
    });
    if done.is_err() {
        let _ = std::fs::remove_file(to);
    }
    done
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
    // The words as kept, for the picture's size: a sealed copy cannot be asked for it.
    let mut words = None;
    let local_id = file.local_id;
    let kept = (|| -> std::io::Result<bool> {
        let mut write = |bytes: &[u8]| {
            words = Some(bytes.to_vec());
            store::seal_copy(dir, local_id, &relative, bytes).unwrap_or_else(|| {
                zalo_client::session::write_private_with(&to, bytes, true)
                    .map_err(|e| std::io::Error::other(e.to_string()))
            })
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
            || dir_size(dir)
                .saturating_add(dir_size(&dir.with_extension("files")))
                .saturating_add(meta.len())
                > store::MAX_COPIES_BYTES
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
        if let Some(done) = copy_sealed(dir, local_id, &relative, &file.path) {
            words = Some(done?);
            return Ok(true);
        }
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&folder)?;
        copy_private(&file.path, &to)?;
        Ok(true)
    })();
    match kept {
        Ok(true) => file.path = relative,
        // The send reads the original then, and says so if it is gone by that time.
        Ok(false) => {
            log::info!("a queued file is not copied: a folder, too large or not cleanable");
        }
        Err(e) => log::warn!("cannot keep a queued file: {}", e.kind()),
    }
    let dimensions = match words {
        Some(bytes) => image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()
            .and_then(|r| r.into_dimensions().ok()),
        None => image::image_dimensions(dir.join(&file.path)).ok(),
    };
    if let Some((w, h)) = dimensions {
        (file.width, file.height) = (w, h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued(path: std::path::PathBuf) -> QueuedFile {
        QueuedFile {
            local_id: 1,
            name: "a.txt".into(),
            size: 3,
            path,
            pasted: false,
            modified: None,
            width: 0,
            height: 0,
        }
    }

    /// A read-only original is copied too, and the copy can be removed with its message.
    #[test]
    fn a_read_only_original_is_copied_and_the_copy_can_go() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("a.txt");
        std::fs::write(&original, b"abc").unwrap();
        let mut only_read = std::fs::metadata(&original).unwrap().permissions();
        only_read.set_readonly(true);
        std::fs::set_permissions(&original, only_read).unwrap();
        let queue = dir.path().join("queue");
        let mut file = queued(original);
        keep(&queue, &mut file, None, false);
        assert!(file.path.is_relative(), "copied: {:?}", file.path);
        let copy = queue.join(&file.path);
        assert_eq!(std::fs::read(&copy).unwrap(), b"abc");
        assert!(!std::fs::metadata(&copy).unwrap().permissions().readonly());
    }

    /// What cannot be copied keeps its path, so the send finds it or says it is gone.
    #[test]
    fn a_copy_that_fails_leaves_the_original_named() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("a.txt");
        std::fs::write(&original, b"abc").unwrap();
        // The queue's folder cannot be made: a file lies where it would be.
        let queue = dir.path().join("queue");
        std::fs::write(&queue, b"").unwrap();
        let mut file = queued(original.clone());
        keep(&queue, &mut file, None, false);
        assert_eq!(file.path, original);
    }

    #[test]
    fn with_a_key_the_copies_are_sealed_and_open_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let key = |k: Option<u8>| {
            let k = k.map(|k| zalo_client::at_rest::DataKey::new([k; 32]));
            zalo_client::at_rest::set_key(root, "7", k);
        };
        key(Some(1));
        let original = root.join("a.txt");
        std::fs::write(&original, b"secret words").unwrap();
        let queue = store::files_dir(root, "7").unwrap();
        let mut picked = queued(original);
        keep(&queue, &mut picked, None, false);
        assert!(picked.path.is_relative());
        assert!(!queue.join(&picked.path).exists());
        let sealed = store::sealed_files_dir(root, "7")
            .unwrap()
            .join(&picked.path);
        let on_disk = std::fs::read(&sealed).unwrap();
        assert!(!on_disk.windows(6).any(|w| w == b"secret"));
        let opened = store::open_copy(&queue, picked.local_id, &picked.path);
        assert_eq!(opened.unwrap().unwrap(), b"secret words");
        key(None);
        assert!(store::open_copy(&queue, picked.local_id, &picked.path).is_err());
        assert!(sealed.exists());
    }
}
