//! Loads Zalo's emoji sheet (docs/re/emoji.md) in the background at startup: from the cache, or
//! else from the web client's CDN with a cookie-less transport (no session data is sent), then
//! decodes it and hands it to the model as [`ClientEvent::EmojiSheetLoaded`]. Any failure is only
//! logged; the UI keeps drawing emoji with its fonts.

use std::collections::HashMap;
use std::sync::Arc;

use zalo_client::CookieJar;
use zalo_client::emoji_sheet::{self, SHEET_COLUMNS, Sheet, SheetIndex};
use zalor_model::{ClientEvent, EmojiSheet};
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
    tokio::spawn(async move {
        let fallback = builtin_index();
        let sheet = match emoji_sheet::load_with_fallback(&transport, Some(&cache), Some(&fallback))
            .await
        {
            Ok(sheet) => sheet,
            Err(e) => {
                log::info!("Zalo's emoji sheet is not available, emoji use fonts: {e}");
                return;
            }
        };
        match tokio::task::spawn_blocking(move || decode(&sheet)).await {
            Ok(Ok(sheet)) => super::emit_to(&events, ClientEvent::EmojiSheetLoaded(sheet)),
            Ok(Err(e)) => log::warn!("cannot decode the emoji sheet: {e}"),
            Err(e) => log::warn!("emoji sheet task failed: {e}"),
        }
    });
}

/// Decodes the PNG into the model's [`EmojiSheet`].
pub(in crate::real) fn decode(sheet: &Sheet) -> Result<EmojiSheet, String> {
    // `into_rgba8` consumes the decoded image: for the sheet (already RGBA8) it hands back the
    // buffer instead of cloning it as `to_rgba8` would. `into_raw` then moves that Vec on.
    let image = image::load_from_memory_with_format(&sheet.png, image::ImageFormat::Png)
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
}
