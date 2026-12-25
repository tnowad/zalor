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
use zalo_client::at_rest::{self, Blob, kept};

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

/// What the sealed drafts are bound to.
const CONTEXT: &str = "drafts";

/// `<root>/drafts/<uid>.pictures/`: the sealed pictures, away from the folder an older zalor
/// removes what it does not know from.
fn sealed_files_dir(root: &Path, uid: &str) -> Option<PathBuf> {
    files_dir(root, uid).map(|dir| dir.with_extension("pictures"))
}

fn picture_context(image: &DraftImage) -> String {
    format!("draft-picture/{}", image.hash)
}

fn write_image(root: &Path, uid: &str, path: &Path, image: &DraftImage) -> Result<(), String> {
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
    let png = png.into_inner();
    let bytes = match at_rest::key(root, uid) {
        Some(_) => at_rest::seal_blob(root, uid, &picture_context(image), &png)
            .map_err(|e| e.to_string())?,
        None => png,
    };
    zalo_client::session::write_private_with(path, &bytes, false).map_err(|e| e.to_string())
}

/// Writes the pictures not on disk yet and removes those no draft holds any more.
fn save_images(root: &Path, uid: &str, drafts: &Map) {
    let (Some(plain), Some(sealed)) = (files_dir(root, uid), sealed_files_dir(root, uid)) else {
        return;
    };
    let dir = if at_rest::key(root, uid).is_some() {
        &sealed
    } else {
        &plain
    };
    let mut kept = Vec::new();
    for image in drafts.values().flat_map(|d| &d.images) {
        let Some(path) = image_path(dir, image) else {
            continue;
        };
        let size = u64::from(image.width) * u64::from(image.height);
        if !path.exists()
            && size <= MAX_PIXELS
            && !image.rgba.is_empty()
            && let Err(e) = write_image(root, uid, &path, image)
        {
            log::warn!("cannot keep a picture of a draft: {e}");
        }
        kept.push(path);
    }
    // With a key, the plain folder holds nothing that is not sealed by now. Without one, the
    // sealed pictures belong to drafts that cannot be read: they stay.
    let emptied = (dir == &sealed).then(|| fs::read_dir(&plain));
    let stale = emptied.into_iter().flatten().flatten();
    for entry in stale.flatten() {
        if let Err(e) = fs::remove_file(entry.path()) {
            log::warn!("cannot remove a picture of a draft: {e}");
        }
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
fn load_images(root: &Path, uid: &str, draft: &mut StoredDraft) {
    let dirs = [sealed_files_dir(root, uid), files_dir(root, uid)];
    draft.images.retain_mut(|image| {
        let Some(pixels) = dirs
            .iter()
            .flatten()
            .filter_map(|dir| image_path(dir, image))
            .find_map(|p| fs::read(p).ok())
            .and_then(
                |bytes| match at_rest::open_blob(root, uid, &picture_context(image), bytes) {
                    Blob::Bytes { bytes, .. } => Some(bytes),
                    Blob::Locked | Blob::Damaged => None,
                },
            )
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
    let stored = match kept::load(root, uid, CONTEXT, &path) {
        Ok(stored) => stored,
        Err(e) => {
            log::warn!(
                "cannot read the drafts {}: {e}",
                zalo_redact::file_label(&path)
            );
            return Map::new();
        }
    };
    let parse = |bytes: Vec<u8>| {
        serde_json::from_slice::<Map>(&bytes).unwrap_or_else(|e| {
            log::warn!(
                "the drafts {} are not valid: {}",
                zalo_redact::file_label(&path),
                zalo_redact::scrub(&e.to_string())
            );
            Map::new()
        })
    };
    // A plain file beside the sealed one is the newer: its drafts replace those of their chats.
    let mut map = stored.sealed.map(parse).unwrap_or_default();
    map.extend(stored.plain.map(parse).unwrap_or_default());
    for draft in map.values_mut() {
        load_images(root, uid, draft);
    }
    map
}

pub(in crate::real) fn save(root: &Path, uid: &str, drafts: &Map) {
    let Some(path) = path(root, uid) else {
        return;
    };
    save_images(root, uid, drafts);
    if drafts.is_empty() {
        if let Err(e) = kept::remove(root, uid, &path) {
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
            kept::save(root, uid, CONTEXT, &path, &bytes, false).map_err(|e| e.to_string())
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
