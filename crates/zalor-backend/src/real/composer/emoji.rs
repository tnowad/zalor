//! Loads Zalo's emoji sheet (docs/re/emoji.md) in the background at startup: from the cache, or
//! else from the web client's CDN with a cookie-less transport (no session data is sent), then
//! hands the model its source ([`ClientEvent::EmojiSheetLoaded`]): the compressed picture, which
//! each window decodes for its own texture. A failure is logged and tried again later; until
//! then the UI draws emoji with its fonts.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use zalo_client::CookieJar;
use zalo_client::emoji_sheet::{self, Cache, Fetch, SHEET_COLUMNS, Sheet, SheetIndex};
use zalor_model::{ClientEvent, EmojiSheet, EmojiSheetSource};
use zalor_ui::EventSink;

use super::platform::Platform;

/// What the request presents itself as: not Zalo's client, not tied to the account.
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64)";

/// The built-in table: the sheet's URL and the cells of Zalo's own emoticons, for when the web
/// client's table cannot be read.
fn builtin_index() -> SheetIndex {
    SheetIndex {
        sheet_url: zalor_model::emoji_set::SHEET_URL.to_owned(),
        cells: zalor_model::emoji_set::ZALO_SET
            .iter()
            .map(|(key, col, row)| ((*key).to_owned(), (*col, *row)))
            .collect(),
    }
}

/// Starts loading the sheet if the platform has a cache for it.
pub(in crate::real) fn spawn_load<P: Platform>(platform: &P, events: &EventSink) {
    let Some(cache) = platform.emoji_cache() else {
        return;
    };
    // The sheet is a public asset: a generic user agent and no cookies, nothing of the account.
    let transport = match platform.transport(USER_AGENT, CookieJar::new()) {
        Ok(t) => t,
        Err(e) => {
            log::warn!("no transport for the emoji sheet: {e}");
            return;
        }
    };
    let events = events.clone();
    tokio::spawn(async move { keep_loading(&transport, &cache, &events).await });
}

/// The waits between attempts: a phone often starts before it has a network.
const FIRST_RETRY: Duration = Duration::from_secs(30);
const LAST_RETRY: Duration = Duration::from_mins(30);

/// Loads the sheet and hands it on, trying until the full one is there: after a failure, and
/// while only the built-in table's few cells are known.
async fn keep_loading<F: Fetch>(fetch: &F, cache: &Cache, events: &EventSink) {
    let fallback = builtin_index();
    let mut wait = FIRST_RETRY;
    let mut handed_partial = false;
    loop {
        match emoji_sheet::load_with_fallback(fetch, Some(cache), Some(&fallback)).await {
            // A write or a download cut short would fail to decode in every window.
            Ok(sheet) if !is_whole(&sheet.png) => {
                cache.clear();
                log::warn!("the emoji sheet is cut short");
            }
            Ok(sheet) => {
                let partial = emoji_sheet::is_partial(&sheet.index);
                if !(partial && handed_partial) {
                    let source = EmojiSheetSource::new(move || decode(&sheet));
                    super::emit_to(events, ClientEvent::EmojiSheetLoaded(source));
                }
                if !partial {
                    return;
                }
                handed_partial = true;
            }
            Err(e) => log::info!("Zalo's emoji sheet is not available yet: {e}"),
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(LAST_RETRY);
    }
}

/// Whether the PNG has its last chunk.
fn is_whole(png: &[u8]) -> bool {
    png.ends_with(b"IEND\xae\x42\x60\x82")
}

/// Decodes the PNG into the model's [`EmojiSheet`].
pub(in crate::real) fn decode(sheet: &Sheet) -> Result<EmojiSheet, String> {
    // `into_rgba8` consumes the decoded image: for the sheet (already RGBA8) it hands back the
    // buffer instead of cloning it as `to_rgba8` would. `into_raw` then moves that Vec on.
    let image = zalor_ui::picture::decode(&sheet.png)
        .map_err(|e| e.to_string())?
        .into_rgba8();
    let (width, height) = image.dimensions();
    let cell = width / SHEET_COLUMNS;
    if cell == 0 || height < cell {
        return Err(format!("unexpected sheet size {width}x{height}"));
    }
    let rows = height / cell;
    let cells: HashMap<String, (u16, u16)> = sheet
        .index
        .cells
        .iter()
        .filter(|(_, (c, r))| u32::from(*c) <= SHEET_COLUMNS && u32::from(*r) <= rows)
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    Ok(EmojiSheet {
        width,
        height,
        rgba: image.into_raw().into(),
        columns: SHEET_COLUMNS,
        cells: Arc::new(cells),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn the_built_in_table_names_the_sheet_and_zalos_emoticons() {
        let index = builtin_index();
        assert!(
            index
                .sheet_url
                .starts_with("https://chat.zalo.me/assets/emoji.")
        );
        assert_eq!(index.cells[":d"], (42, 1));
        assert_eq!(index.cells.len(), zalor_model::emoji_set::ZALO_SET.len());
        assert!(!USER_AGENT.contains("Zalo"));
    }

    #[test]
    fn decodes_a_sheet_and_drops_cells_outside_it() {
        // A 51 x 2 grid of 2 px cells.
        let img = image::RgbaImage::from_pixel(102, 4, image::Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut cells = BTreeMap::new();
        cells.insert(":)".to_owned(), (42, 2));
        cells.insert("far".to_owned(), (1, 9));
        let sheet = Sheet {
            index: SheetIndex {
                sheet_url: "https://chat.zalo.me/assets/emoji.x.png".into(),
                cells,
            },
            png,
        };
        let decoded = decode(&sheet).unwrap();
        assert_eq!(
            (decoded.width, decoded.height, decoded.cell_px()),
            (102, 4, 2)
        );
        assert_eq!(decoded.rgba.len(), 102 * 4 * 4);
        assert_eq!(decoded.cell(":)"), Some((42, 2)));
        assert_eq!(decoded.cell("far"), None);
        assert!(
            decode(&Sheet {
                png: b"nope".to_vec(),
                ..sheet
            })
            .is_err()
        );
    }

    /// A web with a page, a bundle and the sheet, each of which can be missing.
    #[derive(Default)]
    struct Web {
        pages: std::sync::Mutex<HashMap<String, Vec<u8>>>,
    }

    impl Web {
        fn serve(&self, url: &str, body: impl Into<Vec<u8>>) {
            self.pages
                .lock()
                .unwrap()
                .insert(url.to_owned(), body.into());
        }
    }

    impl Fetch for Web {
        async fn get(&self, url: &str) -> Result<Vec<u8>, String> {
            let pages = self.pages.lock().unwrap();
            pages.get(url).cloned().ok_or_else(|| "offline".to_owned())
        }
    }

    fn png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(102, 4, image::Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    fn cache(name: &str) -> (std::path::PathBuf, Cache) {
        let dir = std::env::temp_dir().join(format!("zalor-emoji-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), Cache::new(dir))
    }

    fn handed(events: &std::sync::mpsc::Receiver<ClientEvent>) -> Vec<EmojiSheetSource> {
        events
            .try_iter()
            .filter_map(|e| match e {
                ClientEvent::EmojiSheetLoaded(source) => Some(source),
                _ => None,
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_sheet_that_could_not_be_had_is_tried_again() {
        let web = Arc::new(Web::default());
        let (dir, cache) = cache("retry");
        let (events, received) = zalor_ui::event_channel();
        let (fetch, held) = (web.clone(), cache.clone());
        let task = tokio::spawn(async move { keep_loading(&*fetch, &held, &events).await });
        tokio::time::sleep(Duration::from_secs(100)).await;
        assert!(
            handed(&received).is_empty(),
            "nothing to give while offline"
        );
        // The CDN answers, the web client's page still does not: the built-in cells, once.
        let url = builtin_index().sheet_url;
        web.serve(&url, png());
        tokio::time::sleep(Duration::from_secs(4000)).await;
        let partial = handed(&received);
        assert_eq!(partial.len(), 1);
        assert_eq!(partial[0].load().unwrap().width, 102);
        assert!(!task.is_finished(), "still looking for the full table");
        task.abort();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(start_paused = true)]
    async fn a_sheet_cut_short_is_fetched_again() {
        let web = Arc::new(Web::default());
        let (dir, cache) = cache("cut");
        let url = builtin_index().sheet_url;
        let whole = png();
        web.serve(&url, &whole[..whole.len() - 4]);
        let (events, received) = zalor_ui::event_channel();
        let (fetch, held) = (web.clone(), cache.clone());
        let task = tokio::spawn(async move { keep_loading(&*fetch, &held, &events).await });
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert!(handed(&received).is_empty());
        assert!(cache.read().is_none(), "not left in the cache");
        web.serve(&url, whole);
        tokio::time::sleep(Duration::from_secs(40)).await;
        assert!(handed(&received).first().unwrap().load().is_ok());
        task.abort();
        let _ = std::fs::remove_dir_all(dir);
    }
}
