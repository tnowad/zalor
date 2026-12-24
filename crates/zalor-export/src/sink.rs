//! Where the files of an export go: a folder, or a zip file that may be encrypted.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

use crate::Target;

/// One export being written: [`Sink::start`] begins a file, [`Write`] fills it.
pub(crate) enum Sink {
    Folder {
        root: PathBuf,
        /// The folder was made by this export, so it goes when the export fails.
        made: bool,
        file: Option<BufWriter<File>>,
    },
    Zip {
        path: PathBuf,
        part: PathBuf,
        password: Option<String>,
        /// `None` once the file is finished.
        writer: Option<Box<ZipWriter<BufWriter<File>>>>,
    },
}

fn private(options: &mut fs::OpenOptions) -> &mut fs::OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

fn create(path: &Path) -> io::Result<BufWriter<File>> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    private(&mut options).open(path).map(BufWriter::new)
}

fn make_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

fn closed() -> io::Error {
    io::Error::other("the zip file is closed")
}

fn open(
    writer: &mut Option<Box<ZipWriter<BufWriter<File>>>>,
) -> io::Result<&mut ZipWriter<BufWriter<File>>> {
    writer.as_deref_mut().ok_or_else(closed)
}

impl Sink {
    pub(crate) fn new(target: &Target) -> io::Result<Self> {
        match target {
            Target::Folder(root) => {
                let made = match fs::read_dir(root) {
                    Ok(mut entries) => {
                        if entries.next().is_some() {
                            return Err(io::Error::new(
                                io::ErrorKind::AlreadyExists,
                                "the folder is not empty",
                            ));
                        }
                        false
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        make_dir(root)?;
                        true
                    }
                    Err(e) => return Err(e),
                };
                Ok(Self::Folder {
                    root: root.clone(),
                    made,
                    file: None,
                })
            }
            Target::Zip { path, password } => {
                let mut part = path.as_os_str().to_owned();
                part.push(".part");
                let part = PathBuf::from(part);
                match fs::remove_file(&part) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
                let writer = Some(Box::new(ZipWriter::new(create(&part)?)));
                Ok(Self::Zip {
                    path: path.clone(),
                    part,
                    password: password.clone().filter(|p| !p.is_empty()),
                    writer,
                })
            }
        }
    }

    /// Begins the file `name` (`/` between folders). `packed` is data that does not compress.
    pub(crate) fn start(&mut self, name: &str, packed: bool) -> io::Result<()> {
        match self {
            Self::Folder { root, file, .. } => {
                if let Some(mut old) = file.take() {
                    old.flush()?;
                }
                let path = root.join(name);
                if let Some(parent) = path.parent() {
                    make_dir(parent)?;
                }
                *file = Some(create(&path)?);
                Ok(())
            }
            Self::Zip {
                password, writer, ..
            } => {
                let method = if packed {
                    CompressionMethod::Stored
                } else {
                    CompressionMethod::Deflated
                };
                let options = SimpleFileOptions::default()
                    .compression_method(method)
                    .unix_permissions(0o600)
                    .large_file(true);
                let options = match password {
                    Some(p) => options.with_aes_encryption(AesMode::Aes256, p),
                    None => options,
                };
                open(writer)?
                    .start_file(name, options)
                    .map_err(io::Error::other)
            }
        }
    }

    pub(crate) fn finish(&mut self) -> io::Result<()> {
        match self {
            Self::Folder { file, .. } => {
                if let Some(mut file) = file.take() {
                    file.flush()?;
                }
                Ok(())
            }
            Self::Zip {
                path, part, writer, ..
            } => {
                let done = writer.take().ok_or_else(closed)?;
                let mut file = done.finish().map_err(io::Error::other)?;
                file.flush()?;
                fs::rename(part, path)
            }
        }
    }

    /// Removes what a failed or cancelled export wrote.
    pub(crate) fn discard(self) {
        match self {
            Self::Folder { root, made, file } => {
                drop(file);
                if made {
                    drop(fs::remove_dir_all(root));
                } else if let Ok(entries) = fs::read_dir(&root) {
                    // It was empty before.
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.is_dir() {
                            drop(fs::remove_dir_all(path));
                        } else {
                            drop(fs::remove_file(path));
                        }
                    }
                }
            }
            Self::Zip { part, writer, .. } => {
                drop(writer);
                drop(fs::remove_file(part));
            }
        }
    }
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Folder { file: Some(f), .. } => f.write(buf),
            Self::Folder { file: None, .. } => Err(io::Error::other("no file is open")),
            Self::Zip { writer, .. } => open(writer)?.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Folder { file: Some(f), .. } => f.flush(),
            Self::Folder { file: None, .. } => Ok(()),
            Self::Zip { writer, .. } => open(writer)?.flush(),
        }
    }
}
