//! The person's own stickers, GIF favourites and recents, hidden sticker sets, favourite
//! stickers and the "pause" choice: kept on this device, one pair of files per account, and in
//! the backup. They are not a cache, so "clear cache" leaves them. The pictures are in a file of
//! their own, as they are large and change seldom.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zalo_client::session::SIGNED_OUT_DIR;
use zalor_model::gif::GifItem;
use zalor_model::my_stickers::{
    MAX_GIF_FAVORITES, MAX_GIF_RECENT, MAX_OWN, MAX_OWN_BYTES, MyStickers, MyStickersCommand,
    MyStickersEdit, OwnSticker,
};

use super::sticker_store::StoredSticker;
use super::{ClientEvent, Live, Transport};

/// The folder of the small file, in the data directory.
const PREFS: &str = "my-stickers";
/// The folder of the pictures.
const OWN: &str = "own-stickers";
/// A larger file is not one this app wrote.
const MAX_FILE: u64 = (MAX_OWN * MAX_OWN_BYTES * 2) as u64;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    pub gif_favorites: Vec<GifItem>,
    pub gif_recent: Vec<GifItem>,
    pub hidden_packs: std::collections::BTreeSet<u64>,
    pub pause_motion: Option<bool>,
    /// Favourite stickers; `None` until first saved here (earlier versions kept them in the
    /// sticker cache).
    pub favorites: Option<Vec<StoredSticker>>,
}

#[derive(Serialize, Deserialize)]
struct Picture {
    id: u64,
    width: u32,
    height: u32,
    png: String,
}

fn file(root: &Path, dir: &str, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join(dir).join(format!("{uid}.json")))
}

/// Stickers made that could not be written, by the file they belong in: the picture is not
/// lost with a full disk. Written with the next read that can.
static UNSAVED: Mutex<BTreeMap<PathBuf, Vec<OwnSticker>>> = Mutex::new(BTreeMap::new());

fn unsaved() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Vec<OwnSticker>>> {
    UNSAVED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Signing out: what was not written yet goes too.
pub(in crate::real) fn forget(root: &Path, uid: &str) {
    // Not while a retry is writing: what it wrote goes with the account's other files.
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(path) = file(root, OWN, uid) {
        unsaved().remove(&path);
    }
}

/// Writes what an earlier attempt could not. Under [`LOCK`].
fn retry(root: &Path, uid: &str) {
    let Some(path) = file(root, OWN, uid) else {
        return;
    };
    let Some(waiting) = unsaved().get(&path).cloned() else {
        return;
    };
    // Signed out since: the file is not to come back.
    if root.join(SIGNED_OUT_DIR).join(uid).exists() {
        unsaved().remove(&path);
        return;
    }
    // Never over a file that is there and cannot be read.
    if read::<Vec<Picture>>(root, OWN, uid).is_none() {
        return;
    }
    let mut my = MyStickers {
        own: own(root, uid),
        ..MyStickers::default()
    };
    for sticker in waiting.into_iter().rev() {
        my.apply(MyStickersEdit::AddOwn(sticker));
    }
    if write(root, OWN, uid, &encoded(&my.own)) {
        unsaved().remove(&path);
    }
}

/// Held over each read and rewrite: the client thread edits while a restore merges.
static LOCK: Mutex<()> = Mutex::new(());

/// Where a file that cannot be understood is set aside.
fn aside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".damaged");
    name.into()
}

/// What `path` holds, the default when there is no such file. A damaged one is set aside, so
/// that the next change does not write over it. `None` when the file cannot be read or moved:
/// nothing may be written then.
fn read_at<V: DeserializeOwned + Default>(path: &Path) -> Option<V> {
    let too_large = std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_FILE);
    let bytes = match (!too_large).then(|| std::fs::read(path)) {
        Some(Ok(bytes)) => Some(bytes),
        Some(Err(e)) if e.kind() == ErrorKind::NotFound => return Some(V::default()),
        Some(Err(e)) => {
            log::warn!("cannot read what is kept of stickers: {}", e.kind());
            return None;
        }
        None => None,
    };
    if let Some(value) = bytes.and_then(|b| serde_json::from_slice(&b).ok()) {
        return Some(value);
    }
    log::warn!("a damaged file of stickers is set aside");
    std::fs::rename(path, aside(path)).ok()?;
    Some(V::default())
}

fn write_at<V: Serialize>(path: &Path, value: &V) -> bool {
    let result = serde_json::to_vec(value)
        .map_err(|e| e.to_string())
        .and_then(|b| {
            zalo_client::session::write_private_with(path, &b, true).map_err(|e| e.to_string())
        });
    if let Err(e) = &result {
        log::warn!("cannot keep own stickers: {e}");
        // Half a file would only take up room on a full disk.
        let _ = std::fs::remove_file(temporary(path));
    }
    result.is_ok()
}

/// The name a file has while it is written.
fn temporary(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    name.into()
}

fn read<V: DeserializeOwned + Default>(root: &Path, dir: &str, uid: &str) -> Option<V> {
    file(root, dir, uid).and_then(|path| read_at(&path))
}

fn write<V: Serialize>(root: &Path, dir: &str, uid: &str, value: &V) -> bool {
    file(root, dir, uid).is_some_and(|path| write_at(&path, value))
}

pub(super) fn kept(root: &Path, uid: &str) -> Kept {
    read(root, PREFS, uid).unwrap_or_default()
}

fn decoded(pictures: Vec<Picture>) -> Vec<OwnSticker> {
    pictures
        .into_iter()
        .filter_map(|p| {
            Some(OwnSticker {
                id: p.id,
                width: p.width,
                height: p.height,
                png: Arc::from(STANDARD.decode(p.png).ok()?),
            })
        })
        .filter(|s| s.png.len() <= MAX_OWN_BYTES)
        .take(MAX_OWN)
        .collect()
}

fn encoded(own: &[OwnSticker]) -> Vec<Picture> {
    own.iter()
        .map(|s| Picture {
            id: s.id,
            width: s.width,
            height: s.height,
            png: STANDARD.encode(&s.png),
        })
        .collect()
}

fn own(root: &Path, uid: &str) -> Vec<OwnSticker> {
    decoded(read(root, OWN, uid).unwrap_or_default())
}

fn load(root: &Path, uid: &str) -> MyStickers {
    retry(root, uid);
    let k = kept(root, uid);
    MyStickers {
        own: own(root, uid),
        gif_favorites: k.gif_favorites,
        gif_recent: k.gif_recent,
        hidden_packs: k.hidden_packs,
        pause_motion: k.pause_motion,
    }
}

/// Applies `change` to what is on disk; what is kept after it, and whether that could be
/// written.
fn edit(root: &Path, uid: &str, change: MyStickersEdit) -> (MyStickers, bool) {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let touches_own = change.touches_own();
    // A file that is there and cannot be read is not written over.
    let readable = if touches_own {
        read::<Vec<Picture>>(root, OWN, uid).is_some()
    } else {
        read::<Kept>(root, PREFS, uid).is_some()
    };
    let mut my = load(root, uid);
    if !readable {
        return (my, false);
    }
    let made = match &change {
        MyStickersEdit::AddOwn(sticker) => Some(sticker.clone()),
        _ => None,
    };
    if !my.apply(change) {
        return (my, true);
    }
    let saved = if touches_own {
        write(root, OWN, uid, &encoded(&my.own))
    } else {
        let mut k = kept(root, uid);
        k.gif_favorites.clone_from(&my.gif_favorites);
        k.gif_recent.clone_from(&my.gif_recent);
        k.hidden_packs.clone_from(&my.hidden_packs);
        k.pause_motion = my.pause_motion;
        write(root, PREFS, uid, &k)
    };
    // What could not be written is not shown as kept.
    if saved {
        (my, true)
    } else {
        let after = load(root, uid);
        if let Some(sticker) = made
            && let Some(path) = file(root, OWN, uid)
        {
            unsaved().entry(path).or_default().insert(0, sticker);
        }
        (after, false)
    }
}

/// Saves the favourite stickers with the rest.
pub(super) fn save_favorites(root: &Path, uid: &str, favorites: Vec<StoredSticker>) {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(mut k) = read::<Kept>(root, PREFS, uid) else {
        return;
    };
    k.favorites = Some(favorites);
    write(root, PREFS, uid, &k);
}

/// A backup's address is fetched when its picture is shown, and a backup can come from anyone.
fn safe_address(url: &str) -> bool {
    url.is_empty() || url.starts_with("https://")
}

fn safe_gif(g: &GifItem) -> bool {
    [&g.preview_url, &g.normal_url, &g.original_url]
        .into_iter()
        .all(|u| safe_address(u))
}

/// `here` first, then what only the backup has, up to `max`.
fn add_missing<V, K: PartialEq>(here: &mut Vec<V>, backup: Vec<V>, max: usize, key: fn(&V) -> K) {
    for item in backup {
        if here.len() >= max {
            break;
        }
        if !here.iter().any(|h| key(h) == key(&item)) {
            here.push(item);
        }
    }
}

/// Restores one of the two files from a backup: `own` for the pictures. What is here is newer
/// than any backup, so it stays; the backup only adds. A part of the backup that cannot be
/// read is left out.
pub(crate) fn restore(path: &Path, own: bool, data: &[u8]) -> std::io::Result<()> {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let unreadable = || std::io::Error::other("the stickers kept here cannot be read");
    let written = if own {
        let Ok(backup) = serde_json::from_slice::<Vec<Picture>>(data) else {
            log::warn!("the backup's own stickers cannot be read: left out");
            return Ok(());
        };
        let mut here = decoded(read_at(path).ok_or_else(unreadable)?);
        add_missing(&mut here, decoded(backup), MAX_OWN, |s| s.id);
        write_at(path, &encoded(&here))
    } else {
        let Ok(mut backup) = serde_json::from_slice::<Kept>(data) else {
            log::warn!("the backup's GIF and sticker choices cannot be read: left out");
            return Ok(());
        };
        backup.gif_favorites.retain(safe_gif);
        backup.gif_recent.retain(safe_gif);
        if let Some(favorites) = &mut backup.favorites {
            favorites.retain(|s| {
                [&s.url, &s.sprite_url]
                    .into_iter()
                    .flatten()
                    .all(|u| safe_address(u))
            });
        }
        let first = !path.exists();
        let mut here: Kept = read_at(path).ok_or_else(unreadable)?;
        add_missing(
            &mut here.gif_favorites,
            backup.gif_favorites,
            MAX_GIF_FAVORITES,
            |g| g.id.clone(),
        );
        add_missing(
            &mut here.gif_recent,
            backup.gif_recent,
            MAX_GIF_RECENT,
            |g| g.id.clone(),
        );
        // A set shown again since the backup was made stays shown.
        if first {
            here.hidden_packs = backup.hidden_packs;
        }
        here.pause_motion = here.pause_motion.or(backup.pause_motion);
        match (&mut here.favorites, backup.favorites) {
            (Some(mine), Some(theirs)) => add_missing(mine, theirs, usize::MAX, |s| s.id),
            (mine @ None, theirs) => *mine = theirs,
            (Some(_), None) => {}
        }
        write_at(path, &here)
    };
    if written {
        Ok(())
    } else {
        Err(std::io::Error::other("the stickers could not be restored"))
    }
}

pub(super) fn command<T: Transport + 'static>(live: &Live<T>, command: MyStickersCommand) {
    let Some(root) = live.sync_root.as_deref() else {
        return live.emit(ClientEvent::MyStickersLoaded(Box::default()));
    };
    let mut my = None;
    match command {
        MyStickersCommand::Load => {
            let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            my = Some(load(root, &live.uid));
        }
        MyStickersCommand::Edit(change) => {
            let mut saved = true;
            let said = if matches!(*change, MyStickersEdit::AddOwn(_)) {
                "sticker.made_not_saved"
            } else {
                "sticker.not_saved"
            };
            live.fence.write(|| {
                let (after, ok) = edit(root, &live.uid, *change);
                (my, saved) = (Some(after), ok);
            });
            if !saved {
                live.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t(said).into(),
                });
            }
        }
    }
    // `None`: the account signed out meanwhile.
    if let Some(my) = my {
        live.emit(ClientEvent::MyStickersLoaded(Box::new(my)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sticker(id: u64) -> OwnSticker {
        OwnSticker {
            id,
            width: 2,
            height: 3,
            png: Arc::from(vec![1, 2, 3]),
        }
    }

    #[test]
    fn what_is_kept_is_read_back_per_account() {
        let dir = zalo_client::testing::TempDir::new("zalor-my-stickers");
        let root = dir.path();
        edit(root, "1", MyStickersEdit::AddOwn(sticker(5)));
        edit(
            root,
            "1",
            MyStickersEdit::HidePack {
                pack: 7,
                hidden: true,
            },
        );
        edit(root, "1", MyStickersEdit::PauseMotion(true));
        save_favorites(root, "1", vec![StoredSticker::default()]);
        let my = load(root, "1");
        assert_eq!(my.own, [sticker(5)]);
        assert!(my.hidden_packs.contains(&7));
        assert_eq!(my.pause_motion, Some(true));
        assert_eq!(kept(root, "1").favorites.map(|f| f.len()), Some(1));
        assert_eq!(load(root, "2"), MyStickers::default());
        assert_eq!(load(root, "../1"), MyStickers::default());
        assert!(
            [PREFS, OWN]
                .iter()
                .all(|d| file(root, d, "1").unwrap().exists())
        );
    }

    #[test]
    fn a_later_change_of_the_small_file_keeps_the_favourites() {
        let dir = zalo_client::testing::TempDir::new("zalor-my-stickers-fav");
        save_favorites(dir.path(), "1", vec![StoredSticker::default()]);
        edit(dir.path(), "1", MyStickersEdit::PauseMotion(false));
        assert_eq!(kept(dir.path(), "1").favorites.map(|f| f.len()), Some(1));
    }

    fn gif(id: &str, url: &str) -> GifItem {
        GifItem {
            id: id.into(),
            preview_url: url.into(),
            ..GifItem::default()
        }
    }

    fn used(root: &Path, id: &str) {
        let used = MyStickersEdit::GifUsed(gif(id, "https://x.test/a"));
        assert!(edit(root, "1", used).1);
    }

    #[cfg(unix)]
    #[test]
    fn a_sticker_that_could_not_be_written_is_written_later() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = zalo_client::testing::TempDir::new("zalor-my-stickers-full");
        let root = dir.path();
        edit(root, "1", MyStickersEdit::AddOwn(sticker(5)));
        let folder = root.join(OWN);
        let mode =
            |m| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o500);
        // Root writes all the same: nothing to see then.
        if std::fs::write(folder.join("probe"), b"").is_ok() {
            return;
        }
        let (my, saved) = edit(root, "1", MyStickersEdit::AddOwn(sticker(6)));
        assert!(!saved);
        assert_eq!(my.own, [sticker(5)]);
        mode(0o700);
        assert_eq!(load(root, "1").own, [sticker(6), sticker(5)]);
        assert!(unsaved().get(&file(root, OWN, "1").unwrap()).is_none());
    }

    #[test]
    fn a_retry_writes_nothing_for_an_account_that_signed_out() {
        let dir = zalo_client::testing::TempDir::new("zalor-my-stickers-gone");
        let root = dir.path();
        let path = file(root, OWN, "1").unwrap();
        unsaved().insert(path.clone(), vec![sticker(5)]);
        zalo_client::session::note_signed_out(root, "1").unwrap();
        assert!(load(root, "1").own.is_empty());
        assert!(!path.exists() && !unsaved().contains_key(&path));
    }

    #[test]
    fn a_damaged_file_is_set_aside_not_written_over() {
        let dir = zalo_client::testing::TempDir::new("zalor-my-stickers-bad");
        let root = dir.path();
        edit(root, "1", MyStickersEdit::AddOwn(sticker(5)));
        let path = file(root, OWN, "1").unwrap();
        std::fs::write(&path, b"[{\"id\":").unwrap();
        let (my, saved) = edit(root, "1", MyStickersEdit::AddOwn(sticker(6)));
        assert!(saved);
        assert_eq!(my.own, [sticker(6)]);
        assert_eq!(std::fs::read(aside(&path)).unwrap(), b"[{\"id\":");
        let listed = zalo_client::accounts::account_entries(&root.join(OWN), "1");
        assert!(listed.contains(&aside(&path)), "sign-out");
    }

    #[test]
    fn a_write_that_fails_is_said_and_loses_nothing() {
        let dir = zalo_client::testing::TempDir::new("zalor-my-stickers-full");
        let root = dir.path();
        edit(root, "1", MyStickersEdit::AddOwn(sticker(5)));
        // As on a full disk, the new file cannot be written beside the old one.
        let tmp = temporary(&file(root, OWN, "1").unwrap());
        std::fs::create_dir_all(&tmp).unwrap();
        let (my, saved) = edit(root, "1", MyStickersEdit::AddOwn(sticker(6)));
        assert!(!saved);
        assert_eq!(my.own, [sticker(5)]);
        assert_eq!(load(root, "1").own, [sticker(5)]);
    }

    #[test]
    fn a_restore_adds_and_overwrites_nothing() {
        let (old, new) = (
            zalo_client::testing::TempDir::new("zalor-my-stickers-backup"),
            zalo_client::testing::TempDir::new("zalor-my-stickers-here"),
        );
        let (old, new) = (old.path(), new.path());
        edit(old, "1", MyStickersEdit::AddOwn(sticker(1)));
        edit(old, "1", MyStickersEdit::PauseMotion(true));
        used(old, "then");
        let hidden = |pack| MyStickersEdit::HidePack { pack, hidden: true };
        edit(old, "1", hidden(7));
        let hostile = gif("plain", "http://192.168.0.1/reboot");
        edit(old, "1", MyStickersEdit::GifUsed(hostile));
        edit(new, "1", MyStickersEdit::AddOwn(sticker(2)));
        edit(new, "1", MyStickersEdit::PauseMotion(false));
        used(new, "now");
        for (dir, own) in [(OWN, true), (PREFS, false)] {
            let data = std::fs::read(file(old, dir, "1").unwrap()).unwrap();
            restore(&file(new, dir, "1").unwrap(), own, &data).unwrap();
            restore(&file(new, dir, "1").unwrap(), own, b"not json").unwrap();
        }
        let my = load(new, "1");
        assert_eq!(my.own, [sticker(2), sticker(1)]);
        let recent: Vec<_> = my.gif_recent.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(recent, ["now", "then"]);
        assert_eq!(my.pause_motion, Some(false));
        assert!(my.hidden_packs.is_empty(), "shown again since");
    }
}
