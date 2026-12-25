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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use zalo_client::at_rest::kept::{self, Sealed};
use zalo_client::at_rest::{self, Blob};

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

/// Stored drafts that a late key has made readable.
type Found = Vec<(ConvId, StoredDraft)>;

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

fn png_of(image: &DraftImage) -> Result<Vec<u8>, String> {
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
    Ok(png.into_inner())
}

fn write_image(
    root: &Path,
    uid: &str,
    path: &Path,
    image: &DraftImage,
    sealing: bool,
) -> Result<(), String> {
    let png = png_of(image)?;
    let bytes = if sealing {
        at_rest::seal_blob(root, uid, &picture_context(image), &png).map_err(|e| e.to_string())?
    } else {
        png
    };
    zalo_client::session::write_private_with(path, &bytes, false).map_err(|e| e.to_string())
}

/// Writes the pictures not on disk yet and removes those no draft holds any more.
/// Writes the pictures not on disk yet and removes those no draft holds any more. `beside`:
/// sealed drafts that cannot be read are there, so pictures go to the plain folder and no
/// sealed one is touched.
fn save_images(root: &Path, uid: &str, drafts: &Map, beside: bool) {
    let (Some(plain), Some(sealed)) = (files_dir(root, uid), sealed_files_dir(root, uid)) else {
        return;
    };
    let sealing = !beside && at_rest::key(root, uid).is_some();
    let dir = if sealing { &sealed } else { &plain };
    let mut kept = Vec::new();
    for image in drafts.values().flat_map(StoredDraft::all_images) {
        let Some(path) = image_path(dir, image) else {
            continue;
        };
        let size = u64::from(image.width) * u64::from(image.height);
        if !path.exists()
            && size <= MAX_PIXELS
            && !image.rgba.is_empty()
            && let Err(e) = write_image(root, uid, &path, image, sealing)
        {
            log::warn!("cannot keep a picture of a draft: {e}");
        }
        kept.push(path);
    }
    let remove = |path: &Path| {
        if let Err(e) = fs::remove_file(path) {
            log::warn!("cannot remove a picture of a draft: {e}");
        }
    };
    // A plain picture goes once its sealed copy is there, or no draft holds it: never for a
    // copy that could not be written.
    if sealing {
        for entry in fs::read_dir(&plain).into_iter().flatten().flatten() {
            let copy = sealed.join(entry.file_name());
            if copy.exists() || !kept.contains(&copy) {
                remove(&entry.path());
            }
        }
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !kept.contains(&entry.path()) {
            remove(&entry.path());
        }
    }
}

/// Reads the pixels of a stored draft's pictures; one whose file is gone is dropped.
fn load_images(root: &Path, uid: &str, draft: &mut StoredDraft) {
    if let Some(older) = &mut draft.older {
        load_images(root, uid, older);
    }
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

/// What is stored of an account's drafts.
#[must_use]
#[derive(Default)]
pub(in crate::real) struct Loaded {
    pub map: Map,
    /// Sealed drafts are there that cannot be opened now: `map` is not all of them.
    pub unreadable: bool,
}

/// The stored drafts.
pub(in crate::real) fn load(root: &Path, uid: &str) -> Loaded {
    let Some(path) = path(root, uid) else {
        return Loaded::default();
    };
    let stored = match kept::load(root, uid, CONTEXT, &path) {
        Ok(stored) => stored,
        Err(e) => {
            log::warn!(
                "cannot read the drafts {}: {e}",
                zalo_redact::file_label(&path)
            );
            return Loaded::default();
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
    let (mut map, unreadable) = match stored.sealed {
        Sealed::Content(bytes) => (parse(bytes), false),
        Sealed::Nothing => (Map::new(), false),
        Sealed::Unreadable => (Map::new(), true),
    };
    // A plain file beside the sealed one is the newer: its drafts are those of their chats, and
    // what the sealed one says otherwise is kept beside them.
    for (conv, mut draft) in stored.plain.map(parse).unwrap_or_default() {
        if let Some(old) = map.remove(&conv) {
            draft.put_under(old);
        }
        map.insert(conv, draft);
    }
    for draft in map.values_mut() {
        load_images(root, uid, draft);
    }
    Loaded { map, unreadable }
}

/// [`load`] at sign-in: drafts still plain do not wait for their next change to be sealed.
pub(in crate::real) fn load_and_seal(root: &Path, uid: &str) -> Loaded {
    let stored = load(root, uid);
    if !stored.unreadable
        && at_rest::key(root, uid).is_some()
        && path(root, uid).is_some_and(|p| p.exists())
    {
        save(root, uid, &stored.map, false);
    }
    stored
}

/// The drafts as one document with their pictures.
type Exported = (Vec<u8>, Vec<(String, Vec<u8>)>);

/// The drafts and their pictures as plain bytes, when some of them are sealed or have
/// pictures: for a backup or a move to another device. `None` when the plain file alone says
/// it all; `PermissionDenied` when some cannot be opened now.
pub(crate) fn export(root: &Path, uid: &str) -> io::Result<Option<Exported>> {
    let Some(path) = path(root, uid) else {
        return Ok(None);
    };
    let sealed = kept::sealed_path(&path).exists();
    if !sealed && files_dir(root, uid).is_none_or(|dir| !dir.exists()) {
        return Ok(None);
    }
    let stored = load(root, uid);
    if stored.unreadable {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the drafts are encrypted and cannot be read now",
        ));
    }
    if stored.map.is_empty() {
        return Ok(None);
    }
    let mut pictures = Vec::new();
    for image in stored.map.values().flat_map(StoredDraft::all_images) {
        if !image.rgba.is_empty() {
            let png = png_of(image).map_err(io::Error::other)?;
            pictures.push((format!("{}.png", image.hash), png));
        }
    }
    Ok(Some((serde_json::to_vec(&stored.map)?, pictures)))
}

/// The stored drafts as JSON, `None` when there are none; an error when there is a file and it
/// gives nothing.
pub(in crate::real) fn as_json(root: &Path, uid: &str) -> io::Result<Option<Vec<u8>>> {
    let Loaded { map, unreadable } = load(root, uid);
    if unreadable {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if !map.is_empty() {
        return serde_json::to_vec(&map).map(Some).map_err(io::Error::other);
    }
    match path(root, uid) {
        Some(file) if file.exists() => Err(io::ErrorKind::InvalidData.into()),
        _ => Ok(None),
    }
}

pub(in crate::real) fn save(root: &Path, uid: &str, drafts: &Map, beside: bool) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let beside = beside
        || matches!(
            kept::load(root, uid, CONTEXT, &path).map(|k| k.sealed),
            Ok(Sealed::Unreadable) | Err(_)
        );
    save_images(root, uid, drafts, beside);
    let written = if beside {
        // Plain, beside what cannot be read: joined with it once it can.
        if drafts.is_empty() {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            }
        } else {
            serde_json::to_vec(drafts)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    zalo_client::session::write_private_with(&path, &bytes, false)
                        .map_err(|e| e.to_string())
                })
        }
    } else if drafts.is_empty() {
        kept::remove(root, uid, CONTEXT, &path).map_err(|e| e.to_string())
    } else {
        serde_json::to_vec(drafts)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                kept::save(root, uid, CONTEXT, &path, &bytes, false).map_err(|e| e.to_string())
            })
    };
    if let Err(e) = written {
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
    /// The sealed drafts could not be opened at sign-in: they are joined in, and nothing is
    /// written over them, until they can.
    unjoined: AtomicBool,
}

impl Store {
    pub(in crate::real) fn with(loaded: Loaded) -> Self {
        Self {
            map: Mutex::new(loaded.map),
            writer: Writer::default(),
            unjoined: AtomicBool::new(loaded.unreadable),
        }
    }

    /// Takes in the sealed drafts once the key is there, each beside what was written
    /// meanwhile. Whether they are still out of reach, and what was taken in.
    fn join(&self, root: &Path, uid: &str, map: &mut Map) -> (bool, Found) {
        if !self.unjoined.load(Ordering::SeqCst) {
            return (false, Vec::new());
        }
        let stored = load(root, uid);
        if stored.unreadable {
            return (true, Vec::new());
        }
        let mut found = Vec::new();
        for (conv, old) in stored.map {
            found.push((ConvId::new(conv.as_str()), old.clone()));
            map.entry(conv)
                .or_insert_with(|| {
                    let mut empty = StoredDraft::holding(Box::new(old.clone()));
                    empty.older = None;
                    empty
                })
                .put_under(old);
        }
        self.unjoined.store(false, Ordering::SeqCst);
        (false, found)
    }

    /// [`Self::join`] on its own, when a late key has arrived.
    pub(in crate::real) fn recover(&self, root: &Path, uid: &str) -> Found {
        self.join(root, uid, &mut self.lock()).1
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
    /// An older draft held for the chat stays. Returns what a late key made readable.
    pub(in crate::real) fn set(
        &self,
        root: Option<PathBuf>,
        uid: &str,
        conv: &ConvId,
        draft: Option<StoredDraft>,
    ) -> Found {
        self.change(root, uid, |map| {
            let older = map.remove(conv.as_str()).and_then(|d| d.older);
            let new = match draft {
                Some(mut d) => {
                    d.older = older;
                    Some(d)
                }
                None => older.map(StoredDraft::holding),
            };
            if let Some(d) = new {
                map.insert(conv.as_str().to_owned(), d);
            }
        })
    }

    /// Forgets `conv`'s older draft.
    pub(in crate::real) fn drop_older(
        &self,
        root: Option<PathBuf>,
        uid: &str,
        conv: &ConvId,
    ) -> Found {
        self.change(root, uid, |map| {
            if let Some(d) = map.get_mut(conv.as_str()) {
                d.older = None;
                if d.is_blank() {
                    map.remove(conv.as_str());
                }
            }
        })
    }

    fn change(&self, root: Option<PathBuf>, uid: &str, change: impl FnOnce(&mut Map)) -> Found {
        let mut beside = false;
        let mut found = Vec::new();
        let (ticket, snapshot) = {
            let mut map = self.lock();
            // Before the change, so that what is forgotten now stays forgotten.
            if let Some(root) = &root {
                (beside, found) = self.join(root, uid, &mut map);
            }
            change(&mut map);
            (self.writer.ticket(), map.clone())
        };
        if let Some(root) = root {
            let (uid, writer) = (uid.to_owned(), self.writer.clone());
            drop(tokio::task::spawn_blocking(move || {
                writer.run(ticket, || save(&root, &uid, &snapshot, beside));
            }));
        }
        found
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
            older: None,
        }
    }

    #[test]
    fn round_trip_per_account_and_removal() {
        let dir = std::env::temp_dir().join(format!("zalor-drafts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(load(&dir, "1").map.is_empty());
        let mut map = Map::new();
        map.insert("u:7".into(), draft("xin chào"));
        save(&dir, "1", &map, false);
        assert_eq!(load(&dir, "1").map, map);
        assert!(load(&dir, "2").map.is_empty(), "per account");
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
        assert!(load(&dir, "1").map.is_empty());
        save(&dir, "1", &map, false);
        // An empty map removes the file.
        save(&dir, "1", &Map::new(), false);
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
        save(&dir, "1", &map, false);
        let read = load(&dir, "1").map;
        assert_eq!(read, map);
        assert_eq!(&read["u:7"].images[0].rgba[..], &pixels[..]);
        let folder = files_dir(&dir, "1").unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        save(&dir, "1", &Map::new(), false);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_store_lists_what_it_holds() {
        let mut map = Map::new();
        map.insert("g:3".into(), draft("a"));
        let store = Store::with(Loaded {
            map,
            unreadable: false,
        });
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, ConvId::new("g:3"));
    }
}
