//! The persisted sticker store and the sticker file checks, after the Zalo PC app's sticker
//! loader (docs/re/cache-system.md, 3.6).
//!
//! | Here | Zalo PC |
//! |---|---|
//! | [`StickerStore`]: the packs (categories) and each pack's stickers, one JSON file per account (`sticker-store/<uid>.json`) | `Index.db` tables `sticker` (`checksum`, `version`, `fetchTs`, ...) and the category list |
//! | the pack list is read again when [`DAY_MS`] passed ([`StickerStore::packs_fresh`]) | `sticker_cate_cache_expired_time: 864e5` |
//! | ... or when the list version changed | login `extra_ver.ver_sticker_cate_list` against `<uid>_ver_sticker_cate_list` |
//! | a pack's stickers are read again after [`DAY_MS`] or when the list version changed | `fetchTs` / `updateState` of a `sticker` row |
//! | [`Checks::verify`]: a sticker file with a known MD5 checksum that does not match is downloaded again | `_loadSticker(url, path, checksum, forceReDownload)`; `isValidChecksumMd5` |
//! | a download whose checksum still does not match is not stored and its URL is rejected for [`REJECT_MS`] | `__saveImageData` retries once, then `pushToRejectList(url)`; `shouldReject`: `Date.now() - t < 36e5` |
//!
//! Deviations: the list version is the `version` of `sticker/personalized/list` (the answer to
//! the call that is always made, one small request) because zalor does not read the login's
//! `extra_ver`; the checksum is registered only for sprite sheets, as the original passes it only
//! to `_loadSprite`; the reject list is in memory only, like the original's `rejectList`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};

/// `sticker_cate_cache_expired_time` (`864e5`).
pub const DAY_MS: u64 = 86_400_000;
/// How long a URL whose file keeps failing its checksum is refused (`shouldReject`, `36e5`).
pub const REJECT_MS: u64 = 3_600_000;
const VERSION: u32 = 2;
/// Stickers kept that no pack of the user holds.
const MAX_SINGLES: usize = 500;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredPack {
    pub id: u64,
    pub name: String,
    pub icon_url: Option<String>,
    pub total: usize,
}

zalo_redact::redacted_debug!(struct StoredPack { id, total });

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredSticker {
    pub id: u64,
    pub cate_id: u64,
    pub kind: i64,
    pub url: Option<String>,
    pub sprite_url: Option<String>,
    pub text: String,
    pub total_frames: u32,
    pub interval_ms: u32,
    pub fkey: u32,
    /// The MD5 the server gives the sprite sheet; empty when none.
    pub checksum: String,
}

zalo_redact::redacted_debug!(struct StoredSticker { id, cate_id, kind, total_frames, interval_ms });

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct PackStickers {
    fetched_ms: u64,
    items: Vec<StoredSticker>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StickerStore {
    version: u32,
    /// The `version` of the pack list the store was made from.
    list_version: String,
    /// When the pack list was read (ms since the epoch); 0 = never.
    packs_ms: u64,
    packs: Vec<StoredPack>,
    stickers: BTreeMap<u64, PackStickers>,
    /// Stickers asked for one by one (received ones, search and suggestion results).
    singles: BTreeMap<u64, StoredSticker>,
    /// The recently used stickers, most recent first (PC keeps them per user in local storage).
    recent: Vec<StoredSticker>,
    /// The favourite stickers, newest first (kept on this computer only).
    favorites: Vec<StoredSticker>,
}

fn within(now_ms: u64, then_ms: u64) -> bool {
    // `Math.abs`, as in the PC client: a clock set back does not make an entry immortal.
    then_ms != 0 && now_ms.abs_diff(then_ms) < DAY_MS
}

impl StickerStore {
    /// The stored packs while the list is under a day old and still at `list_version`.
    pub fn packs_fresh(&self, list_version: &str, now_ms: u64) -> Option<&[StoredPack]> {
        (self.version == VERSION
            && !self.packs.is_empty()
            && self.list_version == list_version
            && within(now_ms, self.packs_ms))
        .then_some(self.packs.as_slice())
    }

    /// Records a fresh pack list. A changed list version drops every pack's stickers.
    pub fn set_packs(&mut self, list_version: &str, packs: Vec<StoredPack>, now_ms: u64) {
        if self.list_version != list_version {
            self.stickers.clear();
        }
        self.version = VERSION;
        list_version.clone_into(&mut self.list_version);
        self.packs_ms = now_ms;
        self.packs = packs;
        let known: Vec<u64> = self.packs.iter().map(|p| p.id).collect();
        self.stickers.retain(|id, _| known.contains(id));
    }

    /// Makes the next [`Self::packs_fresh`] read the list again.
    pub fn forget_pack_list(&mut self) {
        self.packs_ms = 0;
    }

    /// The stored stickers of `pack` while under a day old.
    pub fn pack_fresh(&self, pack: u64, now_ms: u64) -> Option<&[StoredSticker]> {
        let p = self.stickers.get(&pack)?;
        (self.version == VERSION && within(now_ms, p.fetched_ms) && !p.items.is_empty())
            .then_some(p.items.as_slice())
    }

    /// A sticker already known, from its pack or from a single lookup.
    pub fn find(&self, id: u64) -> Option<&StoredSticker> {
        self.stickers
            .values()
            .flat_map(|p| p.items.iter())
            .find(|s| s.id == id)
            .or_else(|| self.singles.get(&id))
    }

    /// Remembers a sticker looked up on its own (at most [`MAX_SINGLES`], the oldest ids go).
    pub fn set_single(&mut self, s: StoredSticker) {
        self.version = VERSION;
        self.singles.insert(s.id, s);
        while self.singles.len() > MAX_SINGLES {
            self.singles.pop_first();
        }
    }

    pub fn recent(&self) -> &[StoredSticker] {
        &self.recent
    }

    pub fn favorites(&self) -> &[StoredSticker] {
        &self.favorites
    }

    pub fn set_favorites(&mut self, favorites: Vec<StoredSticker>) {
        self.version = VERSION;
        self.favorites = favorites;
    }

    pub fn set_recent(&mut self, recent: Vec<StoredSticker>) {
        self.version = VERSION;
        self.recent = recent;
    }

    pub fn set_pack(&mut self, pack: u64, items: Vec<StoredSticker>, now_ms: u64) {
        self.version = VERSION;
        self.stickers.insert(
            pack,
            PackStickers {
                fetched_ms: now_ms,
                items,
            },
        );
    }
}

/// `<root>/sticker-store/<uid>.json`; `None` for a uid that is not a plain id.
fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join("sticker-store").join(format!("{uid}.json")))
}

/// The stored store; empty when missing, unreadable or of another version.
pub fn load(root: &Path, uid: &str) -> StickerStore {
    path(root, uid)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<StickerStore>(&b).ok())
        .filter(|s| s.version == VERSION)
        .unwrap_or_default()
}

pub fn save(root: &Path, uid: &str, store: &StickerStore) {
    let Some(path) = path(root, uid) else { return };
    let result = serde_json::to_vec(store)
        .map_err(|e| e.to_string())
        .and_then(|b| {
            zalo_client::session::write_private_with(&path, &b, false).map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the sticker store {}: {e}", path.display());
    }
}

/// Removes the account's store (sign-out).
pub fn remove(root: &Path, uid: &str) {
    if let Some(p) = path(root, uid) {
        let _ = std::fs::remove_file(p);
    }
}

/// Checksums of sticker files by URL and the URLs refused for a while.
#[derive(Debug, Default)]
pub struct Checks {
    sums: HashMap<String, String>,
    rejected: HashMap<String, u64>,
}

impl Checks {
    pub fn register(&mut self, url: &str, checksum: &str) {
        if is_md5(checksum) {
            self.sums
                .insert(url.to_owned(), checksum.to_ascii_lowercase());
        }
    }

    /// `shouldReject(url)`: refused less than [`REJECT_MS`] ago.
    pub fn rejected(&self, url: &str, now_ms: u64) -> bool {
        self.rejected
            .get(url)
            .is_some_and(|&at| now_ms.abs_diff(at) < REJECT_MS)
    }

    /// `pushToRejectList(url)`.
    pub fn reject(&mut self, url: &str, now_ms: u64) {
        self.rejected
            .retain(|_, &mut at| now_ms.abs_diff(at) < REJECT_MS);
        self.rejected.insert(url.to_owned(), now_ms);
    }

    /// Whether `body` is acceptable for `url`: true when no checksum is known.
    pub fn verify(&self, url: &str, body: &[u8]) -> bool {
        self.sums.get(url).is_none_or(|want| md5_hex(body) == *want)
    }
}

fn is_md5(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn md5_hex(body: &[u8]) -> String {
    use md5::{Digest, Md5};
    use std::fmt::Write as _;
    Md5::digest(body).iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The process-wide checks.
pub fn checks() -> std::sync::MutexGuard<'static, Checks> {
    static CHECKS: OnceLock<Mutex<Checks>> = OnceLock::new();
    CHECKS
        .get_or_init(|| Mutex::new(Checks::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Downloads with `fetch` and applies the checksum rules of [`Checks`]: a mismatch is retried
/// once; a second one rejects the URL and fails without returning the body.
pub async fn download_verified<F, Fut>(
    url: &str,
    now_ms: u64,
    mut fetch: F,
) -> Result<Vec<u8>, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, String>>,
{
    if checks().rejected(url, now_ms) {
        return Err("rejected: its checksum did not match a moment ago".to_owned());
    }
    for _ in 0..2 {
        let body = fetch().await?;
        if checks().verify(url, &body) {
            return Ok(body);
        }
    }
    checks().reject(url, now_ms);
    Err("checksum mismatch".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ABC: &str = "900150983cd24fb0d6963f7d28e17f72";

    fn stk(id: u64, sum: &str) -> StoredSticker {
        StoredSticker {
            id,
            cate_id: 7,
            sprite_url: Some(format!("https://s/{id}.png")),
            checksum: sum.to_owned(),
            ..StoredSticker::default()
        }
    }

    #[test]
    fn singles_and_recent_are_found_and_the_singles_are_bounded() {
        let mut s = StickerStore::default();
        s.set_pack(7, vec![stk(1, "")], 10);
        s.set_single(stk(2, ""));
        assert_eq!(s.find(1).map(|x| x.id), Some(1));
        assert_eq!(s.find(2).map(|x| x.id), Some(2));
        assert!(s.find(3).is_none());
        for id in 100..100 + MAX_SINGLES as u64 + 5 {
            s.set_single(stk(id, ""));
        }
        assert!(s.find(2).is_none(), "the lowest ids go first");
        s.set_recent(vec![stk(9, "")]);
        assert_eq!(s.recent().len(), 1);
    }

    #[test]
    fn packs_are_fresh_for_a_day_at_the_same_list_version() {
        let mut s = StickerStore::default();
        assert!(s.packs_fresh("1", 5).is_none());
        let pack = StoredPack {
            id: 7,
            name: "P".into(),
            icon_url: None,
            total: 3,
        };
        s.set_packs("1", vec![pack.clone()], 1000);
        assert_eq!(s.packs_fresh("1", 1000 + DAY_MS - 1), Some(&[pack][..]));
        assert!(s.packs_fresh("1", 1000 + DAY_MS).is_none(), "a day old");
        assert!(s.packs_fresh("2", 1001).is_none(), "version changed");
    }

    #[test]
    fn a_new_list_version_drops_the_stickers_and_unknown_packs_go() {
        let mut s = StickerStore::default();
        let p = |id| StoredPack {
            id,
            ..StoredPack::default()
        };
        s.set_packs("1", vec![p(7), p(8)], 10);
        s.set_pack(7, vec![stk(1, "")], 10);
        s.set_pack(8, vec![stk(2, "")], 10);
        assert!(s.pack_fresh(7, 11).is_some());
        s.set_packs("1", vec![p(7)], 20);
        assert!(s.pack_fresh(7, 21).is_some());
        assert!(s.pack_fresh(8, 21).is_none(), "pack left the list");
        s.set_packs("2", vec![p(7)], 30);
        assert!(s.pack_fresh(7, 31).is_none(), "version changed");
        assert!(s.pack_fresh(7, 10 + DAY_MS + 1).is_none());
    }

    #[test]
    fn the_store_round_trips_per_account() {
        let dir = zalo_client::testing::TempDir::new("zalor-sticker-store");
        let mut s = StickerStore::default();
        s.set_packs("9", vec![StoredPack::default()], 5);
        save(dir.path(), "1", &s);
        assert_eq!(load(dir.path(), "1"), s);
        assert_eq!(load(dir.path(), "2"), StickerStore::default());
        assert_eq!(load(dir.path(), "../x"), StickerStore::default());
        remove(dir.path(), "1");
        assert_eq!(load(dir.path(), "1"), StickerStore::default());
    }

    #[test]
    fn checksums_verify_and_the_reject_list_lasts_an_hour() {
        let mut c = Checks::default();
        c.register("https://s/a.png", &ABC.to_ascii_uppercase());
        c.register("https://s/b.png", "not-a-checksum");
        assert!(!c.verify("https://s/a.png", b""));
        assert!(
            c.verify("https://s/b.png", b"junk"),
            "an invalid checksum is ignored"
        );
        assert!(c.verify("https://s/a.png", b"abc"));
        assert!(!c.verify("https://s/a.png", b"abd"));
        assert!(c.verify("https://s/other.png", b"anything"));
        assert!(!c.rejected("https://s/a.png", 100));
        c.reject("https://s/a.png", 100);
        assert!(c.rejected("https://s/a.png", 100 + REJECT_MS - 1));
        assert!(!c.rejected("https://s/a.png", 100 + REJECT_MS));
    }

    #[tokio::test]
    async fn a_bad_download_is_retried_once_then_rejected() {
        let url = "https://sticker-test/bad.png";
        checks().register(url, ABC);
        let calls = AtomicUsize::new(0);
        let r = download_verified(url, 1000, || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Ok(b"zzz".to_vec()) }
        })
        .await;
        assert!(r.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // Now refused without a request.
        let r = download_verified(url, 2000, || async { panic!("asked again") }).await;
        assert!(r.is_err());
        // The first answer wrong, the retry right: accepted.
        let url2 = "https://sticker-test/flaky.png";
        checks().register(url2, ABC);
        let n = AtomicUsize::new(0);
        let r = download_verified(url2, 1000, || {
            let first = n.fetch_add(1, Ordering::SeqCst) == 0;
            async move {
                Ok(if first {
                    b"x".to_vec()
                } else {
                    b"abc".to_vec()
                })
            }
        })
        .await;
        assert_eq!(r.unwrap(), b"abc");
    }
}
