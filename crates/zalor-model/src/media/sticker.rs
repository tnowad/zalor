//! Sticker logic that needs no UI: which typed texts get sticker suggestions, the recently used
//! list, and the sprite sheet frame math.
//!
//! The suggestion rule is PC's `getSuggestionFromSentencesV2` (compact-app-pc.js @20733177): the
//! whole typed text, trimmed and lower-cased, must be one of the keywords of
//! `sticker/suggest/keywords`, either as typed or with its diacritics stripped. Texts that start
//! with `#`, contain a line break or have more words than the list allows get none.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel and frame counts are small"
)]

use std::collections::HashSet;

use crate::compose::StickerInfo;
use crate::text::fold_vietnamese;

/// Recently used stickers kept (PC keeps `R.n` of them, local to the user).
pub const MAX_RECENT: usize = 24;
/// Stickers shown in the typing suggestions (PC's `DEFAULT_SUGGEST_SSG_LEN`, 4).
pub const MAX_SUGGESTED: usize = 4;
/// The frame interval PC falls back to when a sticker has no `duration` (`t.duration||250`).
pub const DEFAULT_INTERVAL_MS: u32 = 250;
/// No animation is drawn faster than this, whatever its `duration` says: each frame of it is
/// a repaint of the window.
pub const MIN_INTERVAL_MS: u32 = 40;
/// Times an animation plays before it rests on its still frame (`interation: 5`).
pub const LOOPS: u32 = 5;

/// Where a sent sticker was picked, which PC reports as the send's `zsource` (the sticker-source
/// enum `Anfm`, 100 + n; the sticker/emoji/GIF popup is its "EMOJI" panel).
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum StickerSource {
    /// From a pack in the panel (`STICKER_EMOJI_PANEL`).
    #[default]
    Panel,
    /// From the recent list (`RECENT_STICKER_EMOJI_PANEL`).
    Recent,
    /// From the panel's search (`SEARCH_STICKER_EMOJI_PANEL`).
    Search,
    /// From the suggestions while typing `keyword` (`SUGGESTION_DEFAULT`).
    Suggestion { keyword: String },
}

zalo_redact::redacted_debug!(
    enum StickerSource {
        Panel,
        Recent,
        Search,
        Suggestion,
    }
);

impl StickerSource {
    pub fn zsource(&self) -> i64 {
        match self {
            Self::Suggestion { .. } => 101,
            Self::Recent => 102,
            Self::Panel => 105,
            Self::Search => 108,
        }
    }

    /// The `suggestKeyword` of the send.
    pub fn keyword(&self) -> Option<&str> {
        match self {
            Self::Suggestion { keyword } => Some(keyword),
            _ => None,
        }
    }
}

/// The keywords sticker suggestions are offered for.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SuggestKeywords {
    words: HashSet<String>,
    max_words: usize,
}

zalo_redact::redacted_debug!(struct SuggestKeywords { max_words });

impl SuggestKeywords {
    pub fn new(keywords: impl IntoIterator<Item = String>, max_words: u32) -> Self {
        Self {
            words: keywords.into_iter().map(|k| k.to_lowercase()).collect(),
            max_words: max_words as usize,
        }
    }

    /// The keyword `text` asks suggestions for, if any.
    pub fn matching(&self, text: &str) -> Option<String> {
        if self.words.is_empty() || text.starts_with('#') || text.contains('\n') {
            return None;
        }
        let typed = crate::text::nfc(text.trim()).to_lowercase();
        if typed.is_empty() || typed.split(' ').count() > self.max_words.max(1) {
            return None;
        }
        if self.words.contains(&typed) {
            return Some(typed);
        }
        let stripped = fold_vietnamese(&typed);
        self.words.contains(&stripped).then_some(stripped)
    }
}

/// Moves `s` to the front of `recent` (once), keeping [`MAX_RECENT`]. Stickers with an effect
/// are not kept in PC (`e.effectId||e.extInfo`); zalor has no such stickers.
pub fn push_recent(recent: &mut Vec<StickerInfo>, s: &StickerInfo) {
    recent.retain(|r| r.id != s.id);
    recent.insert(0, s.clone());
    recent.truncate(MAX_RECENT);
}

/// Favourite stickers kept (on this computer).
pub const MAX_FAVORITES: usize = 200;

/// A change to the account's list of sticker packs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackEdit {
    Add(u64),
    Remove(u64),
    /// Move the pack `by` places (negative: towards the front).
    Move {
        id: u64,
        by: i32,
    },
}

impl PackEdit {
    /// Applies the change to the pack ids; `false` when nothing changes.
    pub fn apply(self, ids: &mut Vec<u64>) -> bool {
        let at = |ids: &[u64], id| ids.iter().position(|i| *i == id);
        match self {
            Self::Add(id) if at(ids, id).is_none() => ids.insert(0, id),
            Self::Add(_) => return false,
            Self::Remove(id) => match at(ids, id) {
                Some(i) => {
                    ids.remove(i);
                }
                None => return false,
            },
            Self::Move { id, by } => {
                let Some(i) = at(ids, id) else {
                    return false;
                };
                let to = i
                    .saturating_add_signed(by as isize)
                    .min(ids.len().saturating_sub(1));
                if to == i {
                    return false;
                }
                let id = ids.remove(i);
                ids.insert(to, id);
            }
        }
        true
    }
}

/// How a sprite sheet animates: `total_frames` pictures side by side, one every `interval_ms`
/// (PC's `duration`, `StickerAnimation.start` @731429).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub frames: u32,
    pub interval_ms: u32,
    /// The frame shown at rest (`fkey`, clamped to the last frame).
    pub rest: u32,
}

impl Sprite {
    /// The sprite of `s`, when it has one worth animating (a sprite sheet and two or more
    /// frames, as `_playSticker` requires).
    pub fn of(s: &StickerInfo) -> Option<Self> {
        let frames = s.total_frames;
        (s.sprite_url.is_some() && frames >= 2).then(|| Self {
            frames,
            interval_ms: match s.interval_ms {
                0 => DEFAULT_INTERVAL_MS,
                given => given.max(MIN_INTERVAL_MS),
            },
            rest: s.fkey.min(frames - 1),
        })
    }

    /// The frame to draw `elapsed_ms` after the animation started, and whether it still runs
    /// (`false` once `loops` rounds are through: the sprite rests on [`Self::rest`]).
    pub fn frame_at(&self, elapsed_ms: u64, loops: u32) -> (u32, bool) {
        let step = elapsed_ms / u64::from(self.interval_ms);
        let frames = u64::from(self.frames);
        if step / frames >= u64::from(loops) {
            return (self.rest, false);
        }
        // `step % frames` is below a `u32`.
        (u32::try_from(step % frames).unwrap_or(0), true)
    }

    /// Milliseconds until the picture changes, for the repaint timer.
    pub fn next_change_ms(&self, elapsed_ms: u64) -> u64 {
        let i = u64::from(self.interval_ms);
        i - elapsed_ms % i
    }

    /// The part of the sheet frame `frame` occupies, as `(u0, u1)` across the width (the frames
    /// sit side by side and fill the sheet's height, `background-position: -frame*size`).
    pub fn uv_x(&self, frame: u32) -> (f32, f32) {
        let f = self.frames as f32;
        (frame as f32 / f, (frame + 1) as f32 / f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kw(words: &[&str], max: u32) -> SuggestKeywords {
        SuggestKeywords::new(words.iter().map(ToString::to_string), max)
    }

    fn info(id: u64) -> StickerInfo {
        StickerInfo {
            id,
            cate_id: 1,
            ..StickerInfo::default()
        }
    }

    #[test]
    fn sources_map_to_pcs_zsource() {
        assert_eq!(StickerSource::Panel.zsource(), 105);
        assert_eq!(StickerSource::Recent.zsource(), 102);
        assert_eq!(StickerSource::Search.zsource(), 108);
        let s = StickerSource::Suggestion {
            keyword: "hi".into(),
        };
        assert_eq!((s.zsource(), s.keyword()), (101, Some("hi")));
        assert_eq!(StickerSource::Panel.keyword(), None);
    }

    #[test]
    fn the_whole_text_must_be_a_keyword() {
        let k = kw(&["xin chào", "hello", "yêu"], 2);
        assert_eq!(k.matching("Hello"), Some("hello".into()));
        assert_eq!(k.matching("  hello "), Some("hello".into()));
        assert_eq!(k.matching("xin chào"), Some("xin chào".into()));
        assert_eq!(k.matching("hello there"), None);
        assert_eq!(k.matching(""), None);
    }

    #[test]
    fn stripped_text_matches_a_stripped_keyword() {
        let k = kw(&["yeu", "xin chao"], 2);
        assert_eq!(k.matching("Yêu"), Some("yeu".into()));
        assert_eq!(k.matching("xin chào"), Some("xin chao".into()));
    }

    #[test]
    fn tags_lines_and_long_texts_get_no_suggestion() {
        let k = kw(&["hello", "a b c"], 2);
        assert_eq!(k.matching("#hello"), None);
        assert_eq!(k.matching("hello\n"), None);
        assert_eq!(k.matching("a b c"), None, "three words, two allowed");
        assert_eq!(SuggestKeywords::default().matching("hello"), None);
    }

    #[test]
    fn recent_is_most_recent_first_unique_and_capped() {
        let mut r = Vec::new();
        for i in 0..40 {
            push_recent(&mut r, &info(i));
        }
        push_recent(&mut r, &info(10));
        assert_eq!(r.len(), MAX_RECENT);
        assert_eq!(r[0].id, 10);
        assert_eq!(r.iter().filter(|s| s.id == 10).count(), 1);
    }

    fn animated(frames: u32, interval: u32, fkey: u32) -> StickerInfo {
        StickerInfo {
            sprite_url: Some("https://s/sprite".into()),
            total_frames: frames,
            interval_ms: interval,
            fkey,
            ..info(1)
        }
    }

    #[test]
    fn only_sprites_with_two_frames_animate() {
        assert!(Sprite::of(&info(1)).is_none());
        assert!(Sprite::of(&animated(1, 100, 0)).is_none());
        let mut no_sheet = animated(8, 100, 0);
        no_sheet.sprite_url = None;
        assert!(Sprite::of(&no_sheet).is_none());
        let s = Sprite::of(&animated(8, 0, 99)).unwrap();
        assert_eq!(s.interval_ms, DEFAULT_INTERVAL_MS);
        assert_eq!(s.rest, 7, "fkey is clamped to the last frame");
    }

    #[test]
    fn frames_advance_per_interval_and_loop() {
        let s = Sprite::of(&animated(4, 100, 2)).unwrap();
        assert_eq!(s.frame_at(0, 5), (0, true));
        assert_eq!(s.frame_at(99, 5), (0, true));
        assert_eq!(s.frame_at(100, 5), (1, true));
        assert_eq!(s.frame_at(399, 5), (3, true));
        assert_eq!(s.frame_at(400, 5), (0, true), "wraps to the first frame");
        // Five rounds of four frames are 2000 ms; then it rests on `fkey`.
        assert_eq!(s.frame_at(1999, 5), (3, true));
        assert_eq!(s.frame_at(2000, 5), (2, false));
        assert_eq!(s.frame_at(60_000, 5), (2, false));
    }

    #[test]
    fn the_sheet_is_cut_into_equal_columns() {
        let s = Sprite::of(&animated(4, 100, 0)).unwrap();
        assert_eq!(s.uv_x(0), (0.0, 0.25));
        assert_eq!(s.uv_x(3), (0.75, 1.0));
        assert_eq!(s.next_change_ms(130), 70);
    }

    #[test]
    fn a_sticker_is_not_drawn_faster_than_the_floor() {
        let s = Sprite::of(&animated(4, 1, 0)).unwrap();
        assert_eq!(s.interval_ms, MIN_INTERVAL_MS);
    }
}

#[cfg(test)]
mod pack_edit_tests {
    use super::PackEdit;

    #[test]
    fn packs_are_added_removed_and_moved() {
        let mut ids = vec![1, 2, 3];
        assert!(PackEdit::Add(9).apply(&mut ids));
        assert!(!PackEdit::Add(9).apply(&mut ids));
        assert_eq!(ids, [9, 1, 2, 3]);
        assert!(PackEdit::Move { id: 9, by: 2 }.apply(&mut ids));
        assert_eq!(ids, [1, 2, 9, 3]);
        assert!(PackEdit::Move { id: 9, by: 100 }.apply(&mut ids));
        assert_eq!(ids, [1, 2, 3, 9]);
        assert!(!PackEdit::Move { id: 1, by: -1 }.apply(&mut ids));
        assert!(PackEdit::Remove(2).apply(&mut ids));
        assert!(!PackEdit::Remove(2).apply(&mut ids));
        assert_eq!(ids, [1, 3, 9]);
    }
}
