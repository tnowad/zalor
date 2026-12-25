//! The composer drafts on disk: one 0600 JSON file per account under the data directory,
//! `drafts/<uid>.json` (a map from conversation id to [`StoredDraft`]).
//!
//! The official client keeps drafts in memory only and loses them at quit
//! (`PreviewDataManager.onChangeDraft`, compact-app-pc.js @7137884); nothing goes to the server.
//! Here they survive restarts. Unlike the derived caches they cannot be rebuilt, so the backup
//! includes them ([`crate::backup`]); like the other per-account files, sign-out removes the
//! file.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use zalor_model::{ConvId, DraftImage, StoredDraft};

use super::list_store::Writer;

/// The directory of the files, in the data directory.
pub(crate) const DIR: &str = "drafts";

/// `<root>/drafts/<uid>.json`; `None` for a uid that is not a plain id (never a path).
pub(in crate::real) fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join(DIR).join(format!("{uid}.json")))
}

type Map = BTreeMap<String, StoredDraft>;

/// `<root>/drafts/<uid>/`: the pasted pictures of the account's drafts, `<hash>.png`.
pub(in crate::real) fn files_dir(root: &Path, uid: &str) -> Option<PathBuf> {
    path(root, uid).map(|p| p.with_extension(""))
}

/// The most pixels of a picture that is kept (a very large screenshot).
const MAX_PIXELS: u64 = 40_000_000;

fn image_path(dir: &Path, image: &DraftImage) -> Option<PathBuf> {
    (!image.hash.is_empty() && image.hash.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| dir.join(format!("{}.png", image.hash)))
}

fn write_image(path: &Path, image: &DraftImage) -> Result<(), String> {
    let mut png = io::Cursor::new(Vec::new());
    image::write_buffer_with_format(
        &mut png,
        &image.rgba,
        image.width,
        image.height,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|e| e.to_string())?;
    zalo_client::session::write_private_with(path, &png.into_inner(), false)
        .map_err(|e| e.to_string())
}

/// Writes the pictures not on disk yet and removes those no draft holds any more.
fn save_images(dir: &Path, drafts: &Map) {
    let mut kept = Vec::new();
    for image in drafts.values().flat_map(|d| &d.images) {
        let Some(path) = image_path(dir, image) else {
            continue;
        };
        let size = u64::from(image.width) * u64::from(image.height);
        if !path.exists()
            && size <= MAX_PIXELS
            && !image.rgba.is_empty()
            && let Err(e) = write_image(&path, image)
        {
            log::warn!("cannot keep a picture of a draft: {e}");
        }
        kept.push(path);
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !kept.contains(&entry.path())
            && let Err(e) = fs::remove_file(entry.path())
        {
            log::warn!("cannot remove a picture of a draft: {e}");
        }
    }
}

/// Reads the pixels of a stored draft's pictures; one whose file is gone is dropped.
fn load_images(dir: &Path, draft: &mut StoredDraft) {
    draft.images.retain_mut(|image| {
        let Some(pixels) = image_path(dir, image)
            .and_then(|p| fs::read(p).ok())
            .and_then(|bytes| zalor_ui::picture::decode_own(&bytes).ok())
            .map(image::DynamicImage::into_rgba8)
            .filter(|p| p.dimensions() == (image.width, image.height))
        else {
            return false;
        };
        image.rgba = pixels.into_raw().into();
        true
    });
}

/// The stored drafts; empty when the file is missing or unreadable.
pub(in crate::real) fn load(root: &Path, uid: &str) -> Map {
    let Some(path) = path(root, uid) else {
        return Map::new();
    };
    match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<Map>(&bytes) {
            Ok(mut map) => {
                if let Some(dir) = files_dir(root, uid) {
                    for draft in map.values_mut() {
                        load_images(&dir, draft);
                    }
                }
                map
            }
            Err(e) => {
                log::warn!(
                    "the drafts {} are not valid: {}",
                    zalo_redact::file_label(&path),
                    zalo_redact::scrub(&e.to_string())
                );
                Map::new()
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Map::new(),
        Err(e) => {
            log::warn!(
                "cannot read the drafts {}: {e}",
                zalo_redact::file_label(&path)
            );
            Map::new()
        }
    }
}

/// The stored drafts as JSON, `None` when there are none; an error when there is a file and it
/// gives nothing.
pub(in crate::real) fn as_json(root: &Path, uid: &str) -> io::Result<Option<Vec<u8>>> {
    let map = load(root, uid);
    if !map.is_empty() {
        return serde_json::to_vec(&map).map(Some).map_err(io::Error::other);
    }
    match path(root, uid) {
        Some(file) if file.exists() => Err(io::ErrorKind::InvalidData.into()),
        _ => Ok(None),
    }
}

fn save(root: &Path, uid: &str, drafts: &Map) {
    let Some(path) = path(root, uid) else {
        return;
    };
    if let Some(dir) = files_dir(root, uid) {
        save_images(&dir, drafts);
    }
    if drafts.is_empty() {
        if let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!(
                "cannot remove the drafts {}: {e}",
                zalo_redact::file_label(&path)
            );
        }
        return;
    }
    let result = serde_json::to_vec(drafts)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!(
            "cannot write the drafts {}: {e}",
            zalo_redact::file_label(&path)
        );
    }
}

/// The signed-in account's drafts: the map in memory and the ordered writes of it.
#[derive(Default)]
pub(in crate::real) struct Store {
    map: Mutex<Map>,
    writer: Writer,
}

impl Store {
    pub(in crate::real) fn with(map: Map) -> Self {
        Self {
            map: Mutex::new(map),
            writer: Writer::default(),
        }
    }

    /// What was stored, as the model's event wants it.
    pub(in crate::real) fn list(&self) -> Vec<(ConvId, StoredDraft)> {
        self.lock()
            .iter()
            .map(|(c, d)| (ConvId::new(c.as_str()), d.clone()))
            .collect()
    }

    fn lock(&self) -> crate::lock_order::Ranked<std::sync::MutexGuard<'_, Map>> {
        crate::lock_order::ranked(crate::lock_order::Rank::Drafts, || {
            self.map.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    pub(in crate::real) fn writer(&self) -> Writer {
        self.writer.clone()
    }

    /// Records `draft` for `conv` (`None` removes it) and writes the file in the background.
    pub(in crate::real) fn set(
        &self,
        root: Option<PathBuf>,
        uid: &str,
        conv: &ConvId,
        draft: Option<StoredDraft>,
    ) {
        let (ticket, snapshot) = {
            let mut map = self.lock();
            match draft {
                Some(d) => {
                    map.insert(conv.as_str().to_owned(), d);
                }
                None => {
                    map.remove(conv.as_str());
                }
            }
            (self.writer.ticket(), map.clone())
        };
        let Some(root) = root else {
            return;
        };
        let (uid, writer) = (uid.to_owned(), self.writer.clone());
        drop(tokio::task::spawn_blocking(move || {
            writer.run(ticket, || save(&root, &uid, &snapshot));
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{RichText, Timestamp};

    fn draft(text: &str) -> StoredDraft {
        StoredDraft {
            text: RichText::plain(text),
            quote: None,
            time: Timestamp(5),
            images: Vec::new(),
        }
    }

    #[test]
    fn round_trip_per_account_and_removal() {
        let dir = std::env::temp_dir().join(format!("zalor-drafts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(load(&dir, "1").is_empty());
        let mut map = Map::new();
        map.insert("u:7".into(), draft("xin chào"));
        save(&dir, "1", &map);
        assert_eq!(load(&dir, "1"), map);
        assert!(load(&dir, "2").is_empty(), "per account");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path(&dir, "1").unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "private");
        }
        fs::write(path(&dir, "1").unwrap(), b"{broken").unwrap();
        assert!(load(&dir, "1").is_empty());
        save(&dir, "1", &map);
        // An empty map removes the file.
        save(&dir, "1", &Map::new());
        assert!(!path(&dir, "1").unwrap().exists());
        assert!(path(&dir, "../x").is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pasted_pictures_survive_and_leave_with_their_draft() {
        let dir = std::env::temp_dir().join(format!("zalor-draft-images-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pixels: Vec<u8> = vec![10, 20, 30, 255, 40, 50, 60, 255];
        let mut d = draft("");
        d.images.push(DraftImage::new(2, 1, pixels.clone().into()));
        let mut map = Map::new();
        map.insert("u:7".into(), d);
        save(&dir, "1", &map);
        let read = load(&dir, "1");
        assert_eq!(read, map);
        assert_eq!(&read["u:7"].images[0].rgba[..], &pixels[..]);
        let folder = files_dir(&dir, "1").unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        save(&dir, "1", &Map::new());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_store_lists_what_it_holds() {
        let mut map = Map::new();
        map.insert("g:3".into(), draft("a"));
        let store = Store::with(map);
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, ConvId::new("g:3"));
    }
}
