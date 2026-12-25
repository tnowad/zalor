//! Where the files of an export go: a folder, or a zip file that may be encrypted.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use zalor_model::origin::mark_received;
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{AesMode, CompressionMethod, ZipWriter};

use crate::Target;

/// Written as a stream: the zip crate then keeps encrypted files in the AE-2 form, which stores
/// no checksum of what they hold.
type Zip = ZipWriter<StreamWriter<BufWriter<File>>>;

/// One export being written: [`Sink::start`] begins a file, [`Write`] fills it.
pub(crate) enum Sink {
    Folder {
        root: PathBuf,
        /// The folder was made by this export, so it goes when the export fails.
        made: bool,
        file: Option<BufWriter<File>>,
        /// The files written, under [`partial`] names until the export is finished.
        files: Vec<PathBuf>,
        /// Those of `files` that hold what somebody sent.
        received: Vec<PathBuf>,
        /// The folders made below `root`, outermost first.
        dirs: Vec<PathBuf>,
    },
    Zip {
        path: PathBuf,
        part: PathBuf,
        password: Option<String>,
        /// `None` once the file is finished.
        writer: Option<Box<Zip>>,
        /// It holds what somebody sent. The system passes a zip's mark on to what is taken
        /// out of it.
        received: bool,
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

/// The name a file has until all of the export is written, so that what a crash leaves does not
/// pass for an export.
fn partial(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn closed() -> io::Error {
    io::Error::other("the zip file is closed")
}

fn open(writer: &mut Option<Box<Zip>>) -> io::Result<&mut Zip> {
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
                    files: Vec::new(),
                    received: Vec::new(),
                    dirs: Vec::new(),
                })
            }
            Target::Zip { path, password } => {
                // Not plain ".part": a browser's partial download may be there.
                let part = partial(path, ".zalor-part");
                match fs::remove_file(&part) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
                let writer = Some(Box::new(ZipWriter::new_stream(create(&part)?)));
                Ok(Self::Zip {
                    path: path.clone(),
                    part,
                    password: password.clone().filter(|p| !p.is_empty()),
                    writer,
                    received: false,
                })
            }
        }
    }

    /// [`Sink::start`] for a picture, video or file of the chat, which is marked as from the
    /// internet ([`mark_received`]).
    pub(crate) fn start_received(&mut self, name: &str) -> io::Result<()> {
        self.start(name, true)?;
        match self {
            Self::Folder {
                root,
                received: list,
                ..
            } => list.push(root.join(name)),
            Self::Zip { received, .. } => *received = true,
        }
        Ok(())
    }

    /// Begins the file `name` (`/` between folders). `packed` is data that does not compress.
    pub(crate) fn start(&mut self, name: &str, packed: bool) -> io::Result<()> {
        match self {
            Self::Folder {
                root,
                file,
                files,
                dirs,
                ..
            } => {
                if let Some(mut old) = file.take() {
                    old.flush()?;
                }
                let path = root.join(name);
                let mut missing: Vec<PathBuf> = path
                    .ancestors()
                    .skip(1)
                    .take_while(|d| *d != root.as_path() && !d.exists())
                    .map(Path::to_path_buf)
                    .collect();
                missing.reverse();
                if let Some(parent) = path.parent() {
                    make_dir(parent)?;
                }
                dirs.append(&mut missing);
                *file = Some(create(&partial(&path, ".part"))?);
                files.push(path);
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

    /// Completes what was written; [`Sink::publish`] then names it.
    pub(crate) fn finish(&mut self) -> io::Result<()> {
        match self {
            Self::Folder { file, .. } => {
                if let Some(mut file) = file.take() {
                    file.flush()?;
                }
                Ok(())
            }
            Self::Zip { writer, .. } => {
                let done = writer.take().ok_or_else(closed)?;
                let mut file = done.finish().map_err(io::Error::other)?.into_inner();
                file.flush()?;
                file.get_ref().sync_all()
            }
        }
    }

    /// Gives what [`Sink::finish`] completed its names.
    pub(crate) fn publish(&self) -> io::Result<()> {
        match self {
            Self::Folder {
                files, received, ..
            } => {
                // The first page, written first, gets its name last.
                for path in files.iter().rev() {
                    fs::rename(partial(path, ".part"), path)?;
                }
                for path in received {
                    mark_received(path);
                }
                Ok(())
            }
            Self::Zip {
                path,
                part,
                received,
                ..
            } => {
                fs::rename(part, path)?;
                if *received {
                    mark_received(path);
                }
                Ok(())
            }
        }
    }

    /// Removes what a failed or cancelled export wrote.
    pub(crate) fn discard(self) {
        match self {
            Self::Folder {
                root,
                made,
                file,
                files,
                dirs,
                ..
            } => {
                drop(file);
                // Only what this export wrote: something else may have been put there since.
                for path in &files {
                    drop(fs::remove_file(partial(path, ".part")));
                    drop(fs::remove_file(path));
                }
                for dir in dirs.iter().rev() {
                    drop(fs::remove_dir(dir));
                }
                if made {
                    drop(fs::remove_dir(root));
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
