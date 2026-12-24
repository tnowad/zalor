//! The GIF tab of the emoji panel: trending and searched GIFs, and sending one.
//!
//! After the PC client's `Le`/`De` component and the `ye.a` GIF store (compact-app-pc.js
//! @13147688 .. @13157200, @20818762), `ZaloApi.getGifTrending` / `searchGif` (@15513636,
//! @15513909) and `sendGif` (@15512466). See docs/re/gif.md.
//!
//! - The tab opens on "Trending": 50 GIFs (`gif.get_trending_limit`), then 10 more (the API's
//!   default `limit`) at each scroll to the bottom, from `offset` = what is there.
//! - Typing in the search box (2 characters or more, 200 ms throttle) replaces the grid with the
//!   results of `giphy/search`: 10 per page (`searchGif` default limit; the 50 of
//!   `gif.search_by_kw_limit` only cuts the page), more at the bottom. An empty answer says "No
//!   result found".
//! - A click sends the GIF at once ([`crate::State::send_gif`]).
//!
//! PC's "Recent" row of the tab is dead code (`getRecentGifs()` returns `[]`), so there is none.

use std::collections::HashMap;

use crate::LocalId;

/// `gif.get_trending_limit`: the first page of trending GIFs.
pub const TRENDING_FIRST: u32 = 50;
/// `getGifTrending` / `searchGif` default `limit`: every later page.
pub const PAGE: u32 = 10;
/// A search needs more than one character (`_searchChange`: `e.length <= 1` clears it).
pub const MIN_SEARCH_CHARS: usize = 2;
/// `SGG_SRC_CHATBAR`: where the GIF was picked (the floating panel; the docked one is 3).
pub const SOURCE_CHATBAR: i64 = 1;

/// One GIF of the server's list (`data_list` item): `{id, preview:{url}, normal:{url},
/// original:{url, width, height}, hd:{url}}`.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GifItem {
    pub id: String,
    /// A still frame: the tile until `normal_url` has loaded.
    pub preview_url: String,
    /// The animated picture of the tile; sent as the message's `thumb`.
    pub normal_url: String,
    /// The GIF itself; sent as the message's `href`.
    pub original_url: String,
    pub width: u32,
    pub height: u32,
}

zalo_redact::redacted_debug!(struct GifItem { width, height });

impl GifItem {
    /// Whether the item can be shown and sent (PC draws only items with `normal.url`).
    pub fn usable(&self) -> bool {
        !self.normal_url.is_empty()
    }
}

/// What the GIF tab asks of the client.
#[derive(Clone, PartialEq, Eq)]
pub enum GifCommand {
    /// Load a page of the list: trending (`keyword` `None`) or a search.
    Feed {
        keyword: Option<String>,
        offset: u32,
        limit: u32,
    },
    /// Send `gif` to `conv` (`message/gif`, `group/gif`).
    Send {
        conv: crate::ConvId,
        local_id: LocalId,
        gif: GifItem,
    },
}

zalo_redact::redacted_debug!(
    enum GifCommand {
        Feed,
        Send,
    }
);

/// What the client tells back.
#[derive(Clone, PartialEq, Eq)]
pub enum GifEvent {
    /// The answer to a [`GifCommand::Feed`]; `items` is `None` when the request failed.
    Feed {
        keyword: Option<String>,
        offset: u32,
        items: Option<Vec<GifItem>>,
    },
}

zalo_redact::redacted_debug!(
    enum GifEvent {
        Feed,
    }
);

/// One list (trending, or the results of one keyword) and what it is doing.
#[derive(Clone, Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent list states")]
pub struct Feed {
    items: Vec<GifItem>,
    loading: bool,
    /// The server has no more.
    ended: bool,
    failed: bool,
    /// The first page was asked for.
    started: bool,
}

impl Feed {
    pub fn items(&self) -> &[GifItem] {
        &self.items
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    /// The request failed and nothing is shown.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// The first page came and was empty (PC's "No result found").
    pub fn empty(&self) -> bool {
        self.started && !self.loading && self.items.is_empty()
    }

    /// The next page to ask for, marking it as loading.
    fn next(&mut self, first: u32) -> Option<(u32, u32)> {
        if self.loading || self.ended || self.failed {
            return None;
        }
        self.loading = true;
        let offset = u32::try_from(self.items.len()).unwrap_or(u32::MAX);
        let first_page = !self.started;
        self.started = true;
        Some((offset, if first_page { first } else { PAGE }))
    }

    fn loaded(&mut self, offset: usize, items: Option<Vec<GifItem>>) {
        self.loading = false;
        let Some(items) = items else {
            self.failed = true;
            return;
        };
        if items.is_empty() {
            self.ended = true;
            return;
        }
        // A page that does not follow what is there (a late answer) is dropped.
        if offset != self.items.len() {
            return;
        }
        for item in items.into_iter().filter(GifItem::usable) {
            if !self.items.iter().any(|i| i.id == item.id) {
                self.items.push(item);
            }
        }
    }
}

/// The GIF tab's data and what a retry of a GIF message needs.
#[derive(Clone, Default)]
pub struct Gifs {
    trending: Feed,
    searches: HashMap<String, Feed>,
    /// The search shown, if any (a trimmed keyword of [`MIN_SEARCH_CHARS`] or more).
    current: Option<String>,
    sent: HashMap<LocalId, GifItem>,
}

zalo_redact::redacted_debug!(
    struct Gifs {}
);

impl Gifs {
    pub fn trending(&self) -> &Feed {
        &self.trending
    }

    /// The keyword being shown and its results.
    pub fn search(&self) -> Option<(&str, &Feed)> {
        let k = self.current.as_deref()?;
        Some((k, self.searches.get(k)?))
    }

    /// The first page of trending, once.
    pub(crate) fn request_trending(&mut self) -> Option<GifCommand> {
        if self.trending.started {
            return None;
        }
        self.more_trending()
    }

    pub(crate) fn more_trending(&mut self) -> Option<GifCommand> {
        let (offset, limit) = self.trending.next(TRENDING_FIRST)?;
        Some(GifCommand::Feed {
            keyword: None,
            offset,
            limit,
        })
    }

    /// Shows the results for `text` (`None` for a text too short: the trending list shows).
    pub(crate) fn search_for(&mut self, text: &str) -> Option<GifCommand> {
        let keyword = text.trim();
        if keyword.chars().count() < MIN_SEARCH_CHARS {
            self.current = None;
            return None;
        }
        self.current = Some(keyword.to_owned());
        let feed = self.searches.entry(keyword.to_owned()).or_default();
        if feed.started {
            return None;
        }
        let (offset, limit) = feed.next(PAGE)?;
        Some(GifCommand::Feed {
            keyword: Some(keyword.to_owned()),
            offset,
            limit,
        })
    }

    pub(crate) fn more_search(&mut self) -> Option<GifCommand> {
        let keyword = self.current.clone()?;
        let (offset, limit) = self.searches.get_mut(&keyword)?.next(PAGE)?;
        Some(GifCommand::Feed {
            keyword: Some(keyword),
            offset,
            limit,
        })
    }

    /// The tab was opened again: a failed list may be asked for again.
    pub(crate) fn reopened(&mut self) {
        let failed = |f: &mut Feed| {
            if f.failed {
                f.failed = false;
                f.started = f.started && !f.items.is_empty();
            }
        };
        failed(&mut self.trending);
        for f in self.searches.values_mut() {
            failed(f);
        }
    }

    pub(crate) fn apply(&mut self, event: GifEvent) {
        let GifEvent::Feed {
            keyword,
            offset,
            items,
        } = event;
        let feed = match &keyword {
            None => &mut self.trending,
            Some(k) => match self.searches.get_mut(k) {
                Some(f) => f,
                None => return,
            },
        };
        feed.loaded(offset as usize, items);
    }

    pub(crate) fn remember_sent(&mut self, id: LocalId, gif: GifItem) {
        self.sent.insert(id, gif);
    }

    pub(crate) fn sent(&self, id: LocalId) -> Option<&GifItem> {
        self.sent.get(&id)
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str) -> GifItem {
        GifItem {
            id: id.into(),
            preview_url: format!("https://g.test/{id}_s.gif"),
            normal_url: format!("https://g.test/{id}.gif"),
            original_url: format!("https://g.test/{id}_o.gif"),
            width: 480,
            height: 270,
        }
    }

    fn page(keyword: Option<&str>, offset: u32, ids: &[&str]) -> GifEvent {
        GifEvent::Feed {
            keyword: keyword.map(str::to_owned),
            offset,
            items: Some(ids.iter().map(|i| item(i)).collect()),
        }
    }

    #[test]
    fn trending_asks_50_then_10_more_from_the_end() {
        let mut g = Gifs::default();
        assert_eq!(
            g.request_trending(),
            Some(GifCommand::Feed {
                keyword: None,
                offset: 0,
                limit: 50
            })
        );
        // Once, and not while loading.
        assert_eq!(g.request_trending(), None);
        assert_eq!(g.more_trending(), None);
        g.apply(page(None, 0, &["a", "b", "c"]));
        assert_eq!(g.trending().items().len(), 3);
        assert_eq!(
            g.more_trending(),
            Some(GifCommand::Feed {
                keyword: None,
                offset: 3,
                limit: 10
            })
        );
        // An empty page ends the list.
        g.apply(page(None, 3, &[]));
        assert_eq!(g.more_trending(), None);
    }

    #[test]
    fn search_needs_two_characters_and_pages_by_ten() {
        let mut g = Gifs::default();
        assert_eq!(g.search_for("c"), None);
        assert!(g.search().is_none());
        assert_eq!(g.search_for("  "), None);
        assert_eq!(
            g.search_for(" cat "),
            Some(GifCommand::Feed {
                keyword: Some("cat".into()),
                offset: 0,
                limit: 10
            })
        );
        assert_eq!(g.search().map(|(k, _)| k), Some("cat"));
        g.apply(page(Some("cat"), 0, &["a", "b"]));
        assert_eq!(g.search().unwrap().1.items().len(), 2);
        // The same text again asks for nothing; the page after asks from the end.
        assert_eq!(g.search_for("cat"), None);
        assert_eq!(
            g.more_search(),
            Some(GifCommand::Feed {
                keyword: Some("cat".into()),
                offset: 2,
                limit: 10
            })
        );
        // Clearing the box shows trending again.
        assert_eq!(g.search_for(""), None);
        assert!(g.search().is_none());
    }

    #[test]
    fn empty_and_failed_searches() {
        let mut g = Gifs::default();
        g.search_for("zzzz");
        g.apply(page(Some("zzzz"), 0, &[]));
        assert!(g.search().unwrap().1.empty());
        g.search_for("boom");
        g.apply(GifEvent::Feed {
            keyword: Some("boom".into()),
            offset: 0,
            items: None,
        });
        assert!(g.search().unwrap().1.failed());
        assert_eq!(g.more_search(), None, "no retry loop");
        g.reopened();
        assert!(!g.search().unwrap().1.failed());
    }

    #[test]
    fn duplicates_unusable_items_and_late_pages_are_dropped() {
        let mut g = Gifs::default();
        g.request_trending();
        let mut bad = item("x");
        bad.normal_url.clear();
        g.apply(GifEvent::Feed {
            keyword: None,
            offset: 0,
            items: Some(vec![item("a"), item("a"), bad]),
        });
        assert_eq!(g.trending().items().len(), 1);
        g.more_trending();
        g.apply(page(None, 7, &["q"]));
        assert_eq!(g.trending().items().len(), 1);
    }
}
