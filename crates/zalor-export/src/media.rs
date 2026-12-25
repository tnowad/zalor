//! The media files of an export: which are taken, what they are called and which are missing.

use std::collections::HashMap;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use zalor_model::storage::{FilePrefs, OpenCheck};
use zalor_model::{AttachmentKind, MessageBody, sharing};

use crate::{Include, Source};

/// Longest file name (bytes) taken from a message.
const MAX_NAME: usize = 80;
/// Extensions a browser runs or renders as a page, which the list of files that "open without
/// asking" can hold.
const WEB: [&str; 10] = [
    "htm", "html", "xhtml", "xht", "svg", "svgz", "mht", "mhtml", "xml", "js",
];

/// What a message's file is for the options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Picture,
    Video,
    Voice,
    File,
}

impl Class {
    pub(crate) fn of(kind: AttachmentKind) -> Self {
        match kind {
            AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } => Self::Picture,
            AttachmentKind::Video { .. } => Self::Video,
            AttachmentKind::Voice => Self::Voice,
            AttachmentKind::File => Self::File,
        }
    }

    fn wanted(self, include: Include) -> bool {
        match self {
            Self::Picture => include.pictures,
            Self::Video => include.videos,
            Self::Voice => include.voice,
            Self::File => include.files,
        }
    }
}

/// `name` as a file name that is safe on every system: no folders, no controls, not too long,
/// and nothing a browser would run when the link to it is followed.
pub fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{2028}' | '\u{2029}' => '_',
            c if c.is_control() || crate::entry::is_bidi(c) => '_',
            c => c,
        })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((stem, ext)) if !ext.is_empty() && ext.len() <= 12 => (stem, ext),
        _ => (clean, ""),
    };
    let mut cut = stem.len().min(MAX_NAME);
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    let stem = match &stem[..cut] {
        "" => "file",
        stem => stem,
    };
    let lower = ext.to_ascii_lowercase();
    if ext.is_empty() {
        stem.to_owned()
    } else if WEB.contains(&lower.as_str()) {
        format!("{stem}.{ext}.txt")
    } else if FilePrefs::default().open_check(clean) == OpenCheck::Open {
        format!("{stem}.{ext}")
    } else {
        format!("{stem}.{ext}.bin")
    }
}

/// The extension of the picture in the file at `path`, from its first bytes.
fn picture_extension(path: &Path) -> Option<&'static str> {
    let mut head = [0u8; 12];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .ok()?;
    match head {
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => Some("webp"),
        _ => None,
    }
}

/// The files of one chat's export. A URL gets one name, the same in every format.
#[derive(Default)]
pub(crate) struct Plan {
    /// Files are numbered only: the name a sender gave one is not on the disk.
    neutral: bool,
    /// URL to the name below `media/`, `None` when the file is not on this device.
    seen: HashMap<String, Option<String>>,
    /// `(name below media/, file on this device)`, in the order first seen.
    pub(crate) copy: Vec<(String, PathBuf)>,
    pub(crate) missing: u64,
    pub(crate) encrypted: u64,
}

impl Plan {
    pub(crate) fn new(neutral: bool) -> Self {
        Self {
            neutral,
            ..Self::default()
        }
    }

    /// The path of the file in the export for a message that holds `url`; `None` when it is
    /// left out by the options or is not on this device.
    pub(crate) fn take(
        &mut self,
        source: &dyn Source,
        include: Include,
        class: Class,
        url: &str,
        name: &str,
    ) -> Option<String> {
        if !class.wanted(include) || url.is_empty() {
            return None;
        }
        if let Some(known) = self.seen.get(url) {
            return known.as_ref().map(|n| format!("media/{n}"));
        }
        let found = source.local_file(url).filter(|p| p.is_file());
        let named = found.map(|path| {
            let n = self.copy.len() + 1;
            let name = match class {
                Class::Picture => match picture_extension(&path) {
                    Some(ext) => format!("{n:05}.{ext}"),
                    None => format!("{n:05}.bin"),
                },
                Class::Voice => format!("{n:05}-voice.m4a"),
                Class::Video => format!("{n:05}-video.mp4"),
                Class::File if self.neutral => match safe_name(name).rsplit_once('.') {
                    Some((_, ext)) => format!("{n:05}.{ext}"),
                    None => format!("{n:05}"),
                },
                Class::File => format!("{n:05}-{}", safe_name(name)),
            };
            self.copy.push((name.clone(), path));
            name
        });
        if named.is_none() {
            self.missing += 1;
            self.encrypted += u64::from(source.only_encrypted(url));
        }
        self.seen.insert(url.to_owned(), named.clone());
        named.map(|n| format!("media/{n}"))
    }

    pub(crate) fn copy_file(path: &Path, to: &mut dyn io::Write) -> io::Result<()> {
        io::copy(&mut std::fs::File::open(path)?, to).map(|_| ())
    }
}

/// The URL and file name of `body` when its file may be downloaded for an export: the options
/// ask for it, it is within the auto-download size limit and sharing does not keep it off the
/// disk. Only `https`.
pub fn wanted_download(
    body: &MessageBody,
    include: Include,
    prefs: &FilePrefs,
    protected: bool,
) -> Option<(String, String)> {
    let MessageBody::Attachment(a) = body else {
        return None;
    };
    let url = a.url.as_deref()?;
    let held_back = protected && sharing::protected(a.kind);
    let ok = Class::of(a.kind).wanted(include)
        && !held_back
        && url.starts_with("https://")
        && a.size <= prefs.auto_download_max_bytes();
    ok.then(|| (url.to_owned(), safe_name(&a.name)))
}
