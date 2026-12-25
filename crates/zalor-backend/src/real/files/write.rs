//! Naming and writing downloaded files, and sweeping what a killed process left.

use super::*;
use zalor_model::origin::mark_received;

/// `name` made safe as a file name: no path separators or control characters, not empty.
pub(in crate::real) fn safe_name(name: &str) -> String {
    zalor_model::storage::disk_name(name)
}

/// Whether the copy downloaded before may be opened or saved for a file now called `name`. The
/// same link can come again under another name, and only the name was checked before opening
/// ([`zalor_model::storage::FilePrefs::open_check`]): an `x.exe` must not open as `x.pdf`.
pub(super) fn same_type(path: &Path, name: &str) -> bool {
    let kept = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    zalor_model::storage::extension_of(&kept) == zalor_model::storage::extension_of(name)
        || zalor_model::storage::FilePrefs::default().open_check(&kept)
            == zalor_model::storage::OpenCheck::Open
}

/// `name`, then `stem (n).ext` for `n` from 1.
pub(super) fn candidates(name: &str) -> impl Iterator<Item = String> {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    let numbered = (1..10_000).map(move |n| format!("{stem} ({n}){ext}"));
    std::iter::once(name.to_owned()).chain(numbered)
}

/// Creates the first of [`candidates`] that is free in `dir`. Creating the file is what takes
/// the name, so two downloads finishing together never share one.
pub(super) fn create_unique(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    for candidate in candidates(name) {
        let path = dir.join(candidate);
        match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            // Taken. Windows answers "access denied" for a folder in the way.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists || path.is_dir() => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// A hidden file in `dir` to write a download into, removed when dropped.
pub(super) fn temp_in(dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder
        .prefix(TEMP_PREFIX)
        .suffix(TEMP_SUFFIX)
        .rand_bytes(TEMP_RANDOM);
    // Like any new file (less the umask), not the owner-only default of a temporary one.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    builder.tempfile_in(dir)
}

pub(super) const TEMP_PREFIX: &str = ".zalor-";

pub(super) const TEMP_SUFFIX: &str = ".part";

/// The random middle of a [`temp_in`] name, as `tempfile` makes it.
pub(super) const TEMP_RANDOM: usize = 6;

/// A temporary file older than this was left by a process that died: a write takes seconds.
pub(super) const TEMP_STALE: Duration = Duration::from_hours(1);

/// Removes the temporary files a killed process left in the folders of kept downloads under
/// `root`. The user's own folders are not swept. Blocks.
pub(in crate::real) fn sweep_partial(root: &Path) {
    let Ok(accounts) = std::fs::read_dir(root.join("media")) else {
        return;
    };
    // Links are not followed: what they point at is not zalor's to clean.
    let is_folder = |path: &Path| path.symlink_metadata().is_ok_and(|m| m.is_dir());
    for account in accounts.flatten() {
        if !account.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let uid = account.file_name();
        let Some(dir) = uid
            .to_str()
            .and_then(|uid| download_index::downloads_dir(root, uid))
            .filter(|dir| is_folder(dir))
        else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(dir) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let ours = name.to_str().is_some_and(|name| {
                name.strip_prefix(TEMP_PREFIX)
                    .and_then(|rest| rest.strip_suffix(TEMP_SUFFIX))
                    .is_some_and(|random| {
                        random.len() == TEMP_RANDOM
                            && random.bytes().all(|b| b.is_ascii_alphanumeric())
                    })
            });
            // Of the entry itself: a link is not one of ours.
            let stale = file.metadata().is_ok_and(|meta| {
                meta.is_file()
                    && meta
                        .modified()
                        .ok()
                        .and_then(|at| at.elapsed().ok())
                        .is_some_and(|age| age >= TEMP_STALE)
            });
            if ours && stale {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

/// Writes `bytes` to a new file of `dir` called `name` or close to it ([`candidates`]) and
/// returns its path. Nothing is overwritten, and a failed write leaves no file. The bytes go to
/// a temporary file that takes the name once complete, so a killed process leaves no cut-off
/// file under it. What is written is somebody else's: it is marked ([`mark_received`]).
pub(in crate::real) fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let failed = |e: io::Error| format!("cannot write {}: {e}", dir.join(name).display());
    let mut temp = temp_in(dir).map_err(failed)?;
    temp.write_all(bytes).map_err(failed)?;
    for candidate in candidates(name) {
        let path = dir.join(candidate);
        temp = match temp.persist_noclobber(&path) {
            Ok(_) => {
                mark_received(&path);
                return Ok(path);
            }
            Err(e)
                if e.error.kind() == io::ErrorKind::AlreadyExists
                    || path.symlink_metadata().is_ok() =>
            {
                e.file
            }
            // The file system cannot rename without overwriting.
            Err(e) => {
                drop(e);
                return write_in_place(dir, name, bytes);
            }
        };
    }
    Err(failed(io::ErrorKind::AlreadyExists.into()))
}

/// [`write_new`] straight into the file that takes the name.
pub(super) fn write_in_place(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let (path, mut file) = create_unique(dir, name)
        .map_err(|e| format!("cannot write {}: {e}", dir.join(name).display()))?;
    let written = file.write_all(bytes);
    // Closed before it may be removed (Windows).
    drop(file);
    match written {
        Ok(()) => {
            mark_received(&path);
            Ok(path)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(format!("cannot write {}: {e}", path.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_not_opened_under_a_name_of_another_type() {
        let kept = Path::new("/d/invoice.exe");
        assert!(!same_type(kept, "invoice.pdf"));
        assert!(same_type(kept, "other.exe"));
        // A harmless copy may be reused whatever it is now called.
        assert!(same_type(Path::new("/d/a.jpg"), "photo"));
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("báo cáo.pdf"), "báo cáo.pdf");
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(" .. "), "download");
        assert_eq!(safe_name("a\nb:c.txt"), "a_b_c.txt");
    }

    /// The longest name kept still fits the file system, numbered too.
    #[test]
    fn a_long_vietnamese_or_emoji_name_can_be_saved() {
        let dir = zalo_client::testing::TempDir::new("zalor-long-name");
        for name in ["ệ".repeat(300), "🙂".repeat(100)] {
            let name = safe_name(&format!("{name}.pdf"));
            for _ in 0..2 {
                let path = write_new(dir.path(), &name, b"x").unwrap();
                assert_eq!(path.extension().unwrap(), "pdf");
            }
        }
    }

    /// A name is taken as soon as it is chosen, before anything is written to it.
    #[test]
    fn a_name_is_reserved_when_chosen() {
        let dir = zalo_client::testing::TempDir::new("zalor-reserve");
        let (a, _a) = create_unique(dir.path(), "voice.m4a").unwrap();
        let (b, _b) = create_unique(dir.path(), "voice.m4a").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn downloads_of_one_name_finishing_together_keep_their_own_content() {
        let dir = zalo_client::testing::TempDir::new("zalor-same-name");
        let start = std::sync::Barrier::new(8);
        let paths: Vec<(u8, PathBuf)> = std::thread::scope(|s| {
            let writers: Vec<_> = (0..8u8)
                .map(|i| {
                    let (start, dir) = (&start, dir.path());
                    s.spawn(move || {
                        start.wait();
                        (i, write_new(dir, "voice.m4a", &[i; 64]).unwrap())
                    })
                })
                .collect();
            writers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        for (i, path) in paths {
            assert_eq!(std::fs::read(path).unwrap(), [i; 64]);
        }
    }

    #[test]
    fn paths_are_made_unique() {
        let dir = zalo_client::testing::TempDir::new("zalor-files");
        let write = |name: &str| write_new(dir.path(), name, b"x").unwrap();
        assert_eq!(write("a.jpg"), dir.path().join("a.jpg"));
        assert_eq!(write("a.jpg"), dir.path().join("a (1).jpg"));
        assert_eq!(write("a.jpg"), dir.path().join("a (2).jpg"));
        // A folder of that name is in the way too.
        std::fs::create_dir(dir.path().join("noext")).unwrap();
        assert_eq!(write("noext"), dir.path().join("noext (1)"));
    }

    /// However it is written, a download is marked as from the internet.
    #[test]
    fn a_written_download_is_marked() {
        let dir = zalo_client::testing::TempDir::new("zalor-marked");
        let renamed = write_new(dir.path(), "a.exe", b"x").unwrap();
        let in_place = write_in_place(dir.path(), "a.exe", b"x").unwrap();
        for path in [renamed, in_place] {
            assert!(zalor_model::origin::probe::marked(&path), "{path:?}");
        }
    }

    /// The temporary file is gone, and the download is as readable as any other new file.
    #[test]
    fn a_written_file_is_the_only_one_and_has_the_usual_permissions() {
        let dir = zalo_client::testing::TempDir::new("zalor-written");
        let path = write_new(dir.path(), "a.pdf", b"x").unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        let usual = dir.path().join("usual");
        std::fs::write(&usual, b"x").unwrap();
        let permissions = |p: &Path| std::fs::metadata(p).unwrap().permissions();
        assert_eq!(permissions(&path), permissions(&usual));
    }

    /// The way for file systems that cannot rename without overwriting.
    #[test]
    fn writing_in_place_overwrites_nothing() {
        let dir = zalo_client::testing::TempDir::new("zalor-in-place");
        let first = write_in_place(dir.path(), "a.pdf", b"1").unwrap();
        let second = write_in_place(dir.path(), "a.pdf", b"2").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(first).unwrap(), b"1");
    }

    #[test]
    fn nothing_is_left_where_a_file_cannot_be_written() {
        let dir = zalo_client::testing::TempDir::new("zalor-unwritable");
        let missing = dir.path().join("no-such-folder");
        assert!(write_new(&missing, "a.jpg", b"x").is_err());
        assert!(!missing.exists());
    }
}
