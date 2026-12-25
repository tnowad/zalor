//! What a person keeps of their own around stickers and GIFs, on this device and per account:
//! stickers they made, GIF favourites and recents, hidden sticker sets and whether pictures
//! move. Nothing here is sent to Zalo: it has no documented form for any of it.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::gif::GifItem;

/// Own stickers kept.
pub const MAX_OWN: usize = 60;
/// The largest own sticker, as PNG bytes.
pub const MAX_OWN_BYTES: usize = 512 * 1024;
/// GIFs kept as recently used.
pub const MAX_GIF_RECENT: usize = 24;
/// Favourite GIFs kept.
pub const MAX_GIF_FAVORITES: usize = 200;

/// A sticker the person made from a picture.
#[derive(Clone, PartialEq, Eq)]
pub struct OwnSticker {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub png: Arc<[u8]>,
}

zalo_redact::redacted_debug!(struct OwnSticker { width, height });

/// Everything of this kind of the signed-in account.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MyStickers {
    /// Newest first.
    pub own: Vec<OwnSticker>,
    /// Newest first.
    pub gif_favorites: Vec<GifItem>,
    /// Most recently sent first.
    pub gif_recent: Vec<GifItem>,
    /// Sticker sets left out of the panel; they stay on the account.
    pub hidden_packs: BTreeSet<u64>,
    /// Whether GIFs and stickers stay still; `None` follows "reduce motion".
    pub pause_motion: Option<bool>,
}

zalo_redact::redacted_debug!(struct MyStickers { pause_motion });

/// One change.
#[derive(Clone, PartialEq, Eq)]
pub enum MyStickersEdit {
    AddOwn(OwnSticker),
    RemoveOwn(u64),
    HidePack { pack: u64, hidden: bool },
    GifFavorite { gif: GifItem, on: bool },
    GifUsed(GifItem),
    PauseMotion(bool),
}

zalo_redact::redacted_debug!(
    enum MyStickersEdit {
        AddOwn,
        RemoveOwn,
        HidePack,
        GifFavorite,
        GifUsed,
        PauseMotion,
    }
);

impl MyStickersEdit {
    /// Whether the change is to the stickers the person made (stored apart, being large).
    pub fn touches_own(&self) -> bool {
        matches!(self, Self::AddOwn(_) | Self::RemoveOwn(_))
    }
}

/// What the client is asked to do with them.
#[derive(Clone, PartialEq, Eq)]
pub enum MyStickersCommand {
    Load,
    Edit(Box<MyStickersEdit>),
}

zalo_redact::redacted_debug!(
    enum MyStickersCommand {
        Load,
        Edit,
    }
);

fn put_first(list: &mut Vec<GifItem>, gif: GifItem, max: usize) {
    list.retain(|g| g.id != gif.id);
    list.insert(0, gif);
    list.truncate(max);
}

impl MyStickers {
    pub fn is_favorite_gif(&self, id: &str) -> bool {
        self.gif_favorites.iter().any(|g| g.id == id)
    }

    /// Applies `edit`. `false` when it was refused (a full or too large own sticker).
    pub fn apply(&mut self, edit: MyStickersEdit) -> bool {
        match edit {
            MyStickersEdit::AddOwn(mut s) => {
                if self.own.len() >= MAX_OWN || s.png.len() > MAX_OWN_BYTES {
                    return false;
                }
                while self.own.iter().any(|o| o.id == s.id) {
                    s.id = s.id.wrapping_add(1);
                }
                self.own.insert(0, s);
            }
            MyStickersEdit::RemoveOwn(id) => self.own.retain(|s| s.id != id),
            MyStickersEdit::HidePack { pack, hidden: true } => {
                self.hidden_packs.insert(pack);
            }
            MyStickersEdit::HidePack { pack, .. } => {
                self.hidden_packs.remove(&pack);
            }
            MyStickersEdit::GifFavorite { gif, on: true } => {
                put_first(&mut self.gif_favorites, gif, MAX_GIF_FAVORITES);
            }
            MyStickersEdit::GifFavorite { gif, .. } => {
                self.gif_favorites.retain(|g| g.id != gif.id);
            }
            MyStickersEdit::GifUsed(gif) => put_first(&mut self.gif_recent, gif, MAX_GIF_RECENT),
            MyStickersEdit::PauseMotion(on) => self.pause_motion = Some(on),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(id: &str) -> GifItem {
        GifItem {
            id: id.into(),
            ..GifItem::default()
        }
    }

    fn own(id: u64, len: usize) -> OwnSticker {
        OwnSticker {
            id,
            width: 1,
            height: 1,
            png: vec![0; len].into(),
        }
    }

    #[test]
    fn own_stickers_are_bounded_and_keep_distinct_ids() {
        let mut my = MyStickers::default();
        assert!(!my.apply(MyStickersEdit::AddOwn(own(1, MAX_OWN_BYTES + 1))));
        for _ in 0..MAX_OWN {
            assert!(my.apply(MyStickersEdit::AddOwn(own(7, 1))));
        }
        assert!(!my.apply(MyStickersEdit::AddOwn(own(1, 1))), "full");
        let ids: BTreeSet<u64> = my.own.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), MAX_OWN);
        my.apply(MyStickersEdit::RemoveOwn(7));
        assert_eq!(my.own.len(), MAX_OWN - 1);
    }

    #[test]
    fn gifs_are_most_recent_first_once_and_capped() {
        let mut my = MyStickers::default();
        for i in 0..30 {
            my.apply(MyStickersEdit::GifUsed(gif(&i.to_string())));
        }
        my.apply(MyStickersEdit::GifUsed(gif("10")));
        assert_eq!(my.gif_recent.len(), MAX_GIF_RECENT);
        assert_eq!(my.gif_recent[0].id, "10");
        assert_eq!(my.gif_recent.iter().filter(|g| g.id == "10").count(), 1);
        let on = |on| MyStickersEdit::GifFavorite { gif: gif("a"), on };
        my.apply(on(true));
        my.apply(on(true));
        assert_eq!(my.gif_favorites.len(), 1);
        assert!(my.is_favorite_gif("a"));
        my.apply(on(false));
        assert!(!my.is_favorite_gif("a"));
    }
}
