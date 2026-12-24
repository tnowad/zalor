//! Writing a file only its owner can read, whole or not at all.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// Writes atomically with mode 0600 (directory 0700) on Unix.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    {
        let mut f = opts.open(&tmp)?;
        #[cfg(unix)]
        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Moves a file that cannot be read out of the way of the one about to be written, to the
/// first free name of `.bad`, `.bad2` and so on: an earlier one is not lost either.
pub(crate) fn keep_aside(path: &Path) -> io::Result<()> {
    let named = |n: u32| {
        let mut bad = path.as_os_str().to_owned();
        bad.push(if n == 1 {
            ".bad".to_owned()
        } else {
            format!(".bad{n}")
        });
        PathBuf::from(bad)
    };
    let bad = (1..100)
        .map(named)
        .find(|bad| !bad.exists())
        .unwrap_or_else(|| named(1));
    match fs::rename(path, bad) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
