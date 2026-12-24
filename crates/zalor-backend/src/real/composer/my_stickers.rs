//! The person's own stickers, GIF favourites and recents, hidden sticker sets, favourite
//! stickers and the "pause" choice: kept on this device, one pair of files per account, and in
//! the backup. They are not a cache, so "clear cache" leaves them. The pictures are in a file of
//! their own, as they are large and change seldom.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use zalor_model::gif::GifItem;
use zalor_model::my_stickers::{
    MAX_OWN, MAX_OWN_BYTES, MyStickers, MyStickersCommand, MyStickersEdit, OwnSticker,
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

/// Both files of account `uid`, for sign-out.
pub(in crate::real) fn paths(root: &Path, uid: &str) -> [Option<PathBuf>; 2] {
    [file(root, PREFS, uid), file(root, OWN, uid)]
}

fn read<V: serde::de::DeserializeOwned + Default>(root: &Path, dir: &str, uid: &str) -> V {
    let Some(path) = file(root, dir, uid) else {
        return V::default();
    };
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_FILE) {
        log::warn!("a file of own stickers is too large to read");
        return V::default();
    }
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write<V: Serialize>(root: &Path, dir: &str, uid: &str, value: &V) -> bool {
    let Some(path) = file(root, dir, uid) else {
        return false;
    };
    let result = serde_json::to_vec(value)
        .map_err(|e| e.to_string())
        .and_then(|b| {
            zalo_client::session::write_private_with(&path, &b, false).map_err(|e| e.to_string())
        });
    if let Err(e) = &result {
        log::warn!("cannot keep own stickers: {e}");
    }
    result.is_ok()
}

pub(super) fn kept(root: &Path, uid: &str) -> Kept {
    read(root, PREFS, uid)
}

fn own(root: &Path, uid: &str) -> Vec<OwnSticker> {
    read::<Vec<Picture>>(root, OWN, uid)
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

fn load(root: &Path, uid: &str) -> MyStickers {
    let k = kept(root, uid);
    MyStickers {
        own: own(root, uid),
        gif_favorites: k.gif_favorites,
        gif_recent: k.gif_recent,
        hidden_packs: k.hidden_packs,
        pause_motion: k.pause_motion,
    }
}

/// Applies `edit` to what is on disk; what is kept after it.
fn edit(root: &Path, uid: &str, change: MyStickersEdit) -> MyStickers {
    let mut my = load(root, uid);
    let touches_own = change.touches_own();
    if !my.apply(change) {
        return my;
    }
    let saved = if touches_own {
        let pictures: Vec<Picture> = my
            .own
            .iter()
            .map(|s| Picture {
                id: s.id,
                width: s.width,
                height: s.height,
                png: STANDARD.encode(&s.png),
            })
            .collect();
        write(root, OWN, uid, &pictures)
    } else {
        let mut k = kept(root, uid);
        k.gif_favorites.clone_from(&my.gif_favorites);
        k.gif_recent.clone_from(&my.gif_recent);
        k.hidden_packs.clone_from(&my.hidden_packs);
        k.pause_motion = my.pause_motion;
        write(root, PREFS, uid, &k)
    };
    // What could not be written is not shown as kept.
    if saved { my } else { load(root, uid) }
}

/// Saves the favourite stickers with the rest.
pub(super) fn save_favorites(root: &Path, uid: &str, favorites: Vec<StoredSticker>) {
    let mut k = kept(root, uid);
    k.favorites = Some(favorites);
    write(root, PREFS, uid, &k);
}

pub(super) fn command<T: Transport + 'static>(live: &Live<T>, command: MyStickersCommand) {
    let Some(root) = live.sync_root.as_deref() else {
        return live.emit(ClientEvent::MyStickersLoaded(Box::default()));
    };
    let mut my = None;
    match command {
        MyStickersCommand::Load => my = Some(load(root, &live.uid)),
        MyStickersCommand::Edit(change) => {
            live.fence
                .write(|| my = Some(edit(root, &live.uid, *change)));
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
        assert!(paths(root, "1").iter().flatten().all(|p| p.exists()));
    }

    #[test]
    fn a_later_change_of_the_small_file_keeps_the_favourites() {
        let dir = zalo_client::testing::TempDir::new("zalor-my-stickers-fav");
        save_favorites(dir.path(), "1", vec![StoredSticker::default()]);
        edit(dir.path(), "1", MyStickersEdit::PauseMotion(false));
        assert_eq!(kept(dir.path(), "1").favorites.map(|f| f.len()), Some(1));
    }
}
