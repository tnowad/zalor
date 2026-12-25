//! The folder for passing copies: videos of the in-app player and files being opened. They can
//! be decrypted messages, so the folder is this user's (in zalor's cache directory, 0700 on
//! Unix) and this process's: a second running copy, with the same data folder or another, never
//! empties a folder in use.
//!
//! `<cache>/tmp/<pid>-<time>/` with `<pid>-<time>.lock` beside it, locked while the process
//! lives. [`sweep`] removes the folders whose lock is free. Earlier versions used the shared
//! `<tmp>/zalor`: what is old in there is swept too, if that folder is this user's.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::sign_out::{remove, usable};

/// What nobody can be asked about (no file locks here, or a folder of the earlier layout) is
/// taken for abandoned after this long.
const STALE: Duration = Duration::from_hours(24);

/// This process's folder and the lock that says it is in use.
struct Own {
    dir: PathBuf,
    /// Where the folders of all processes are, with the lock of this one; `None` when the
    /// cache directory cannot be used.
    base: Option<(PathBuf, File)>,
}

fn own() -> &'static Own {
    static OWN: OnceLock<Own> = OnceLock::new();
    OWN.get_or_init(|| {
        let base = directories::ProjectDirs::from("", "", "zalor")
            .map(|d| d.cache_dir().join("tmp"))
            .filter(|base| usable(base));
        let claimed = base.and_then(|base| match claim(&base) {
            Ok((dir, lock)) => Some(Own {
                dir,
                base: Some((base, lock)),
            }),
            Err(e) => {
                log::warn!("no folder for temporary files in the cache: {}", e.kind());
                None
            }
        });
        claimed.unwrap_or_else(|| {
            // A name nobody prepared: it is created only if it does not exist.
            let dir = std::env::temp_dir().join(format!("zalor-{}", unique_name()));
            if let Err(e) = private_dir_builder().create(&dir) {
                log::warn!("cannot create a temporary folder: {}", e.kind());
            }
            Own { dir, base: None }
        })
    })
}

/// This process's folder for passing copies, created on first use.
pub(in crate::real) fn private_dir() -> PathBuf {
    own().dir.clone()
}

/// Removes what processes that are gone left. Blocks.
pub(in crate::real) fn sweep() {
    let own = own();
    if let Some((base, _)) = &own.base {
        sweep_folders(base, &own.dir);
    }
    sweep_shared(
        &std::env::temp_dir().join("zalor"),
        &own.dir,
        SystemTime::now(),
    );
}

fn private_dir_builder() -> fs::DirBuilder {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

#[cfg(unix)]
fn make_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "matches the Unix signature")]
fn make_private(_: &Path) -> io::Result<()> {
    Ok(())
}

/// `<pid>-<nanoseconds, hex>`.
fn unique_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos:x}", std::process::id())
}

fn is_folder_name(name: &str) -> bool {
    name.split_once('-').is_some_and(|(pid, time)| {
        !pid.is_empty()
            && pid.bytes().all(|b| b.is_ascii_digit())
            && !time.is_empty()
            && time.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// A new folder in `base`, locked for as long as the returned file is open.
fn claim(base: &Path) -> io::Result<(PathBuf, File)> {
    private_dir_builder().recursive(true).create(base)?;
    if !fs::symlink_metadata(base)?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    make_private(base)?;
    for _ in 0..8 {
        let name = unique_name();
        let lock_path = base.join(format!("{name}.lock"));
        if lock_path.exists() {
            continue;
        }
        // Locked under a name no sweep looks at, and only then put in place: a sweep that
        // found it unlocked would take it for abandoned and remove it under the new owner.
        let new_path = base.join(format!("{name}.lock.new"));
        let lock = match File::options().write(true).create_new(true).open(&new_path) {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        // Without locks (`Unsupported`) the folder goes by its age.
        if let Err(e) = lock.lock()
            && e.kind() != io::ErrorKind::Unsupported
        {
            return Err(e);
        }
        fs::rename(&new_path, &lock_path)?;
        let dir = base.join(name);
        private_dir_builder().create(&dir)?;
        return Ok((dir, lock));
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn older_than_stale(path: &Path, now: SystemTime) -> bool {
    fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| now.duration_since(at).ok())
        .is_some_and(|age| age >= STALE)
}

/// Removes the folders in `base` that no process holds, except `own`.
fn sweep_folders(base: &Path, own: &Path) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Some(folder) = name.strip_suffix(".lock").filter(|n| is_folder_name(n)) {
            let folder = base.join(folder);
            if folder == own {
                continue;
            }
            let Ok(lock) = File::options().write(true).open(&path) else {
                continue;
            };
            let abandoned = match lock.try_lock() {
                Ok(()) => true,
                Err(TryLockError::WouldBlock) => false,
                Err(TryLockError::Error(_)) => older_than_stale(&folder, SystemTime::now()),
            };
            if abandoned && remove(&folder) {
                // Closed first: Windows does not remove an open file.
                drop(lock);
                remove(&path);
            }
        } else if name.ends_with(".lock.new") && older_than_stale(&path, SystemTime::now()) {
            // Left by a process that ended before it put its lock in place.
            remove(&path);
        } else if is_folder_name(&name)
            && path != own
            && !base.join(format!("{name}.lock")).exists()
            && older_than_stale(&path, SystemTime::now())
        {
            remove(&path);
        }
    }
}

/// Removes the old files of `dir`, the `<tmp>/zalor` of earlier versions, unless it is a link
/// or another user's: on a shared computer anyone can create it. `own` is a folder this user
/// owns.
fn sweep_shared(dir: &Path, own: &Path, now: SystemTime) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if !usable(dir) || !meta.is_dir() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if !fs::metadata(own).is_ok_and(|own| own.uid() == meta.uid()) {
            return;
        }
        // Nobody else can put a link in the way from here on.
        if make_private(dir).is_err() {
            return;
        }
    }
    #[cfg(not(unix))]
    let _ = own;
    sweep_old(dir, now);
}

fn sweep_old(dir: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            sweep_old(&path, now);
            if older_than_stale(&path, now) {
                // Only if it is empty.
                let _ = fs::remove_dir(path);
            }
        } else if older_than_stale(&path, now) {
            remove(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use zalo_client::testing::TempDir;

    use super::*;

    fn put(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    #[test]
    fn a_second_running_copy_keeps_its_files() {
        let dir = TempDir::new("zalor-temp");
        let base = dir.path().join("tmp");
        let (first, first_lock) = claim(&base).unwrap();
        let (second, _second_lock) = claim(&base).unwrap();
        assert_ne!(first, second);
        put(&first.join("video/playing.mp4"));
        sweep_folders(&base, &second);
        assert!(first.join("video/playing.mp4").exists(), "in use");
        // A program being started elsewhere in this process (another test's) holds the same
        // open file until it execs, so closing ours does not free the lock yet.
        let starting = first_lock.try_clone().unwrap();
        first_lock.unlock().unwrap();
        drop(first_lock);
        sweep_folders(&base, &second);
        drop(starting);
        assert!(!first.exists(), "its process is gone");
        assert!(!first.with_extension("lock").exists());
        assert!(second.exists());
    }

    /// The lock is opened close-on-exec: a browser or a viewer zalor starts, which may run on
    /// for hours, does not keep the folder of a zalor that is gone.
    #[cfg(unix)]
    #[test]
    fn a_started_program_does_not_keep_the_lock() {
        let dir = TempDir::new("zalor-temp");
        let (folder, lock) = claim(&dir.path().join("tmp")).unwrap();
        let mut program = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        drop(lock);
        let again = File::options()
            .write(true)
            .open(folder.with_extension("lock"))
            .unwrap();
        // Waits for whatever still holds it: had the program, this would end after it did.
        again.lock().unwrap();
        let running = program.try_wait().unwrap().is_none();
        program.kill().unwrap();
        program.wait().unwrap();
        assert!(running, "the program kept the lock");
    }

    #[test]
    fn a_sweep_at_any_moment_leaves_a_new_folder_its_lock() {
        let dir = TempDir::new("zalor-temp");
        let base = dir.path().join("tmp");
        let done = std::sync::atomic::AtomicBool::new(false);
        let lost = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    sweep_folders(&base, &base.join("0-0"));
                }
            });
            let lost = (0..2000).filter(|_| {
                let (folder, lock) = claim(&base).unwrap();
                // Given the sweep time to do what it had begun.
                std::thread::yield_now();
                let lost = !folder.with_extension("lock").exists() || !folder.exists();
                lock.unlock().unwrap();
                lost
            });
            let lost = lost.count();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            lost
        });
        assert_eq!(lost, 0);
    }

    #[test]
    fn only_its_own_folders_are_swept() {
        let dir = TempDir::new("zalor-temp");
        let base = dir.path().join("tmp");
        let (own, _lock) = claim(&base).unwrap();
        put(&base.join("notes.txt"));
        put(&base.join("other/keep.txt"));
        put(&base.join("12-ab/fresh.txt"));
        sweep_folders(&base, &own);
        for kept in ["notes.txt", "other/keep.txt", "12-ab/fresh.txt"] {
            assert!(base.join(kept).exists(), "{kept}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_folders_are_private_and_a_linked_base_is_refused() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let dir = TempDir::new("zalor-temp");
        let base = dir.path().join("cache/tmp");
        let (own, _lock) = claim(&base).unwrap();
        for folder in [&base, &own] {
            let mode = fs::metadata(folder).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(&elsewhere, dir.path().join("linked")).unwrap();
        assert!(claim(&dir.path().join("linked")).is_err());
    }

    #[test]
    fn old_files_of_the_shared_folder_go_and_fresh_ones_stay() {
        let dir = TempDir::new("zalor-temp");
        let shared = dir.path().join("zalor");
        put(&shared.join("video/a.mp4"));
        put(&shared.join("b.pdf"));
        sweep_shared(&shared, dir.path(), SystemTime::now());
        assert!(shared.join("video/a.mp4").exists() && shared.join("b.pdf").exists());
        sweep_shared(&shared, dir.path(), SystemTime::now() + STALE * 2);
        assert!(!shared.join("video").exists() && !shared.join("b.pdf").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_shared_folder_that_is_a_link_is_left() {
        let dir = TempDir::new("zalor-temp");
        put(&dir.path().join("theirs/keep.txt"));
        let shared = dir.path().join("zalor");
        std::os::unix::fs::symlink(dir.path().join("theirs"), &shared).unwrap();
        sweep_shared(&shared, dir.path(), SystemTime::now() + STALE * 2);
        assert!(dir.path().join("theirs/keep.txt").exists());
    }
}
