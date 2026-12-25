//! The queue's own copies of the pictures and files of a queued message.

use std::io::Write as _;
use std::path::Path;

use crate::real::stores::outbox_store::{self as store, QueuedFile};

/// Copied between two looks at whether to stop.
const PIECE: usize = 1 << 20;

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

/// Writes what `source` gives into a new private file and syncs it, so that a kill cannot
/// leave a queue that names a copy which is not all there. In pieces, so that a sign-out does
/// not wait for a large file: `stop` ends it and nothing of the file stays.
fn write_pieces(
    source: &mut dyn std::io::Read,
    to: &Path,
    stop: &dyn Fn() -> bool,
) -> std::io::Result<()> {
    let mut folder = std::fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    if let Some(parent) = to.parent() {
        folder.create(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let done = options.open(to).and_then(|mut copy| {
        each_piece(source, stop, |piece| copy.write_all(piece))?;
        copy.sync_all()
    });
    if done.is_err() {
        let _ = std::fs::remove_file(to);
    }
    done
}

fn each_piece(
    source: &mut dyn std::io::Read,
    stop: &dyn Fn() -> bool,
    mut take: impl FnMut(&[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut piece = vec![0; PIECE];
    loop {
        if stop() {
            return Err(std::io::Error::other("signed out"));
        }
        let read = source.read(&mut piece)?;
        if read == 0 {
            return Ok(());
        }
        take(&piece[..read])?;
    }
}

/// Copies the bytes of `from` into a new private file. Unlike `std::fs::copy` the source's
/// permissions do not come along (a read-only one could not be synced on Windows, nor
/// removed), and the sync has the handle that wrote: Windows refuses to flush one opened for
/// reading.
fn copy_private(from: &Path, to: &Path, stop: &dyn Fn() -> bool) -> std::io::Result<()> {
    write_pieces(&mut std::fs::File::open(from)?, to, stop)
}

/// Whether the account of the queue folder `dir` has a key, so that its copies are sealed.
fn sealing(dir: &Path) -> bool {
    let uid = dir.file_name().and_then(|n| n.to_str());
    let root = dir.parent().and_then(Path::parent);
    uid.zip(root)
        .is_some_and(|(uid, root)| zalo_client::at_rest::key(root, uid).is_some())
}

/// Copies `file` (or writes its `data`) into the queue's folder. A folder, a file too large to
/// copy, or one that cannot be, keeps its path. `stop` ends a copy, leaving nothing of it.
pub(super) fn keep(
    dir: &Path,
    file: &mut QueuedFile,
    data: Option<&[u8]>,
    clean: bool,
    stop: &dyn Fn() -> bool,
) {
    // The name is the sender's own, and becomes one path component. Kept relative to the
    // queue's folder, which moves with the data directory.
    let relative =
        Path::new(&file.local_id.to_string()).join(zalor_model::storage::disk_name(&file.name));
    let to = dir.join(&relative);
    let local_id = file.local_id;
    // The words as kept, for the picture's size: a sealed copy cannot be asked for it.
    let mut words = None;
    let kept = (|| -> std::io::Result<bool> {
        // A copy of the bytes, sealed when there is a key; a cleaned one has another size than
        // what was picked.
        let mut write = |mut bytes: &[u8]| {
            words = Some(bytes.to_vec());
            store::seal_copy(dir, local_id, &relative, bytes)
                .unwrap_or_else(|| write_pieces(&mut bytes, &to, stop))
        };
        if let Some(data) = data {
            if !clean {
                write(data)?;
            } else if let Some(data) = cleaned(data.to_vec()) {
                write(&data)?;
                file.size = data.len() as u64;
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
            let mut picked = Vec::new();
            each_piece(&mut std::fs::File::open(&file.path)?, stop, |piece| {
                picked.extend_from_slice(piece);
                Ok(())
            })?;
            // One that cannot be cleaned is not copied: its send cleans it, or refuses it.
            let Some(data) = cleaned(picked) else {
                return Ok(false);
            };
            write(&data)?;
            file.size = data.len() as u64;
            return Ok(true);
        }
        if sealing(dir) {
            let mut picked = Vec::new();
            each_piece(&mut std::fs::File::open(&file.path)?, stop, |piece| {
                picked.extend_from_slice(piece);
                Ok(())
            })?;
            write(&picked)?;
            return Ok(true);
        }
        copy_private(&file.path, &to, stop)?;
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
        keep(&queue, &mut file, None, false, &|| false);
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
        keep(&queue, &mut file, None, false, &|| false);
        assert_eq!(file.path, original);
    }

    /// A sign-out during the copy ends it at the next piece and leaves no part of it.
    #[test]
    fn a_stopped_copy_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("a.txt");
        std::fs::write(&original, vec![7; 3 * PIECE]).unwrap();
        let queue = dir.path().join("queue");
        let mut file = queued(original.clone());
        let looks = std::cell::Cell::new(0);
        keep(&queue, &mut file, None, false, &|| {
            looks.set(looks.get() + 1);
            looks.get() > 1
        });
        assert_eq!(looks.get(), 2);
        assert_eq!(file.path, original);
        assert!(!queue.join("1/a.txt").exists());
    }

    /// The cleaned copy of a picture, picked or pasted, stops part way too.
    #[test]
    fn a_stopped_cleaned_copy_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // Noise, so that the file is larger than a piece.
        let mut at = 1_u32;
        let noise = image::RgbImage::from_fn(1200, 1200, |_, _| {
            at = at.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [a, b, c, _] = at.to_le_bytes();
            image::Rgb([a ^ c, b, c])
        });
        let mut picture = std::io::Cursor::new(Vec::new());
        noise
            .write_to(&mut picture, image::ImageFormat::Png)
            .unwrap();
        let picture = picture.into_inner();
        assert!(picture.len() > 2 * PIECE && cleaned(picture.clone()).is_some());
        let original = dir.path().join("a.png");
        std::fs::write(&original, &picture).unwrap();
        // The second look is in the reading of a picked file, or the writing of a pasted one.
        for data in [None, Some(picture.as_slice())] {
            let queue = dir.path().join(format!("queue-{}", data.is_some()));
            let mut file = queued(original.clone());
            let looks = std::cell::Cell::new(0);
            keep(&queue, &mut file, data, true, &|| {
                looks.set(looks.get() + 1);
                looks.get() > 1
            });
            assert_eq!(looks.get(), 2);
            assert_eq!((&file.path, file.size), (&original, 3));
            assert!(!queue.join("1/a.txt").exists());
        }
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
        keep(&queue, &mut picked, None, false, &|| false);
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
