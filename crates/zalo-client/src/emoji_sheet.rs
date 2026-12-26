//! Zalo's emoji sprite sheet, located at runtime on the web client's CDN and cached locally.
//!
//! The official clients draw emoji (Unicode emoji and the classic emoticons `:)`, `/-heart`) as
//! cells of one PNG sheet (docs/re/emoji.md). zalor never ships that sheet: like the web client
//! (`chat.zalo.me`), it downloads it at runtime and keeps it in the user's cache directory.
//!
//! Discovery ([`discover`]) does what a browser opening the web client does:
//! 1. `GET https://chat.zalo.me/`: the page names its script bundles
//!    (`https://zalo-chat-static.zadn.vn/v1/...js`).
//! 2. `GET` those bundles until one has the emoji config: `emojiImg:"assets/emoji.<hash>.png"`
//!    (the sheet, relative to the page) and `emojiRC:<loader>("<module id>")`, the module whose
//!    body is `JSON.parse('{"<key>":"<col> <row>", ...}')`, the 1-based cell of every key.
//! 3. `GET https://chat.zalo.me/assets/emoji.<hash>.png`.
//!
//! [`load`] tries the cache first and only goes to the network when it is empty or unreadable.
//! The sheet is a grid of square cells, [`SHEET_COLUMNS`] across (the web client draws a cell with
//! `background-size: 5100%`); the cell size is the image width divided by that.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::http::Transport;

/// The web client's page; its bundles and assets are found from here.
pub const WEB_ORIGIN: &str = "https://chat.zalo.me/";
/// Columns of the sheet (`background-size: 5100%` in the web client's emoji style).
pub const SHEET_COLUMNS: u32 = 51;
/// Bundles fetched at most while looking for the emoji config.
const MAX_BUNDLES: usize = 8;
/// Largest download accepted (the 64 px sheet is about 1.7 MB, bundles about 1.5 MB).
const MAX_BYTES: usize = 16 << 20;
const TIMEOUT: Duration = Duration::from_secs(30);
const INDEX_FILE: &str = "index.json";

/// Where the sheet is and which cell each key has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetIndex {
    /// Absolute URL of the sheet PNG.
    pub sheet_url: String,
    /// `key -> (column, row)`, both 1-based as in the bundle. Keys are Unicode emoji (as
    /// sequences, e.g. `"😀"`), the classic emoticons (`":)"`, `"/-heart"`) and `:shortcodes:`.
    pub cells: BTreeMap<String, (u16, u16)>,
}

/// A downloaded (or cached) sheet: the index and the PNG bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Sheet {
    pub index: SheetIndex,
    pub png: Vec<u8>,
}

zalo_redact::redacted_debug!(
    struct Sheet {}
);

/// Plain `GET`s for the discovery. Every [`Transport`] is one (through `get_bytes`); tests use a
/// map of canned responses.
pub trait Fetch: Send + Sync {
    fn get(&self, url: &str) -> impl Future<Output = Result<Vec<u8>, String>> + Send;
}

impl<T: Transport> Fetch for T {
    async fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let parsed = url::Url::parse(url).map_err(|e| format!("bad URL: {e}"))?;
        let (status, body) = self
            .get_bytes(parsed, TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        match status {
            200..=299 if body.len() <= MAX_BYTES => Ok(body),
            200..=299 => Err(format!("too large ({} bytes)", body.len())),
            s => Err(format!("HTTP {s}")),
        }
    }
}

/// Whether `path` ends with `ext` (ASCII case-insensitive).
fn has_ext(path: &str, ext: &str) -> bool {
    path.len() >= ext.len()
        && path.as_bytes()[path.len() - ext.len()..].eq_ignore_ascii_case(ext.as_bytes())
}

/// `url` resolved against `base` (both absolute or `url` already absolute).
fn resolve(base: &str, url: &str) -> Option<String> {
    let base = url::Url::parse(base).ok()?;
    base.join(url).ok().map(String::from)
}

/// The `src` of every `<script>` in `html`, resolved against `base`, in page order. The page's
/// own bundles come last in the HTML, so callers try them from the end.
pub fn script_urls(html: &str, base: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("<script") {
        rest = &rest[at + 7..];
        let tag_end = rest.find('>').unwrap_or(rest.len());
        let tag = &rest[..tag_end];
        if let Some(src) = attribute(tag, "src")
            && let Some(url) = resolve(base, src)
            && url.split('?').next().is_some_and(|p| has_ext(p, ".js"))
        {
            out.push(url);
        }
        rest = &rest[tag_end..];
    }
    out
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut search = tag;
    while let Some(at) = search.find(name) {
        let after = &search[at + name.len()..];
        let before_ok = search[..at]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        if before_ok && let Some(value) = after.strip_prefix('=') {
            let quote = value.chars().next()?;
            if quote == '"' || quote == '\'' {
                let value = &value[1..];
                return value.find(quote).map(|end| &value[..end]);
            }
        }
        search = after;
    }
    None
}

/// The sheet's path in a bundle's emoji config (`emojiImg:"assets/emoji.<hash>.png?v=..."`),
/// without the query.
pub fn sheet_path(bundle: &str) -> Option<&str> {
    let at = bundle.find("emojiImg:\"")? + "emojiImg:\"".len();
    let rest = &bundle[at..];
    let value = &rest[..rest.find('"')?];
    let path = value.split('?').next()?;
    (has_ext(path, ".png") && !path.contains(['<', '>', ' '])).then_some(path)
}

/// The cell table of a bundle: finds `emojiRC:<loader>("<id>")`, then the module
/// `<id>:function(<arg>){<arg>.exports=JSON.parse('...')}` and parses its JSON.
pub fn cell_table(bundle: &str) -> Option<BTreeMap<String, (u16, u16)>> {
    let at = bundle.find("emojiRC:")? + "emojiRC:".len();
    let rest = &bundle[at..];
    let open = rest.find("(\"")?;
    // The loader is a short identifier (`n`, `a`, ...).
    if open > 4
        || !rest[..open]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    let id_start = open + 2;
    let id = &rest[id_start..id_start + rest[id_start..].find('"')?];
    if id.is_empty() || id.len() > 16 {
        return None;
    }
    // The module definition: `<id>:function(e){e.exports=JSON.parse('` (the id may be quoted).
    for key in [format!("{id}:function("), format!("\"{id}\":function(")] {
        let mut search = bundle;
        while let Some(found) = search.find(&key) {
            let body = &search[found + key.len()..];
            if let Some(json) = json_parse_literal(body)
                && let Some(table) = parse_cells(&json)
            {
                return Some(table);
            }
            search = &search[found + key.len()..];
        }
    }
    None
}

/// The string literal of the first `JSON.parse('...')` within the next few bytes of `body`,
/// unescaped.
fn json_parse_literal(body: &str) -> Option<String> {
    let head = &body[..body.floor_char_boundary(64)];
    let at = head.find("JSON.parse('")? + "JSON.parse('".len();
    unescape_single_quoted(&body[at..])
}

/// Reads a JavaScript single-quoted string body up to its closing quote and unescapes it.
fn unescape_single_quoted(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    let unit = u16::from_str_radix(&hex, 16).ok()?;
                    // A surrogate pair is two `\u` escapes.
                    if (0xD800..0xDC00).contains(&unit) {
                        let rest = chars.as_str();
                        let low = rest.strip_prefix("\\u")?.get(..4)?;
                        let low = u16::from_str_radix(low, 16).ok()?;
                        chars = rest[6..].chars();
                        out.push_str(&String::from_utf16(&[unit, low]).ok()?);
                    } else {
                        out.push(char::from_u32(u32::from(unit))?);
                    }
                }
                'x' => {
                    let hex: String = chars.by_ref().take(2).collect();
                    out.push(char::from(u8::from_str_radix(&hex, 16).ok()?));
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// `{"key":"col row", ...}` into a table. `None` unless it looks like the emoji table.
fn parse_cells(json: &str) -> Option<BTreeMap<String, (u16, u16)>> {
    let raw: BTreeMap<String, String> = serde_json::from_str(json).ok()?;
    let mut cells = BTreeMap::new();
    for (key, value) in raw {
        let mut it = value.split_whitespace().map(str::parse::<u16>);
        if let (Some(Ok(col)), Some(Ok(row)), None) = (it.next(), it.next(), it.next())
            && col >= 1
            && row >= 1
            && u32::from(col) <= SHEET_COLUMNS
        {
            cells.insert(key, (col, row));
        }
    }
    (cells.len() >= 16).then_some(cells)
}

/// Finds the sheet URL and its cell table from the web client's page and bundles.
pub async fn discover<F: Fetch>(fetch: &F) -> Result<SheetIndex, String> {
    let page = fetch.get(WEB_ORIGIN).await?;
    let page = String::from_utf8_lossy(&page);
    let scripts = script_urls(&page, WEB_ORIGIN);
    if scripts.is_empty() {
        return Err("the web client page names no scripts".into());
    }
    for url in scripts.iter().rev().take(MAX_BUNDLES) {
        let Ok(bundle) = fetch.get(url).await else {
            continue;
        };
        let bundle = String::from_utf8_lossy(&bundle);
        if let (Some(path), Some(cells)) = (sheet_path(&bundle), cell_table(&bundle)) {
            let sheet_url = resolve(WEB_ORIGIN, path).ok_or("bad sheet path")?;
            return Ok(SheetIndex { sheet_url, cells });
        }
    }
    Err("no bundle of the web client has the emoji config".into())
}

/// The on-disk cache: `index.json` (zalor's own format) and the sheet PNG, named after the
/// sheet URL's file name (which carries the content hash).
#[derive(Clone, Debug)]
pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// `<cache dir>/emoji` under zalor's cache directory.
    pub fn in_default_dir() -> Option<Self> {
        directories::ProjectDirs::from("", "", "zalor")
            .map(|d| Self::new(d.cache_dir().join("emoji")))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn png_path(&self, index: &SheetIndex) -> Option<PathBuf> {
        let name = index.sheet_url.split('?').next()?.rsplit('/').next()?;
        let ok = !name.is_empty()
            && has_ext(name, ".png")
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        ok.then(|| self.dir.join(name))
    }

    /// The cached sheet, if both files are there and readable.
    pub fn read(&self) -> Option<Sheet> {
        let index: SheetIndex =
            serde_json::from_slice(&std::fs::read(self.dir.join(INDEX_FILE)).ok()?).ok()?;
        let png = std::fs::read(self.png_path(&index)?).ok()?;
        png.starts_with(b"\x89PNG").then_some(Sheet { index, png })
    }

    /// Forgets the cached sheet, so that the next [`load`] downloads it again.
    pub fn clear(&self) {
        let _ = std::fs::remove_file(self.dir.join(INDEX_FILE));
    }

    /// Stores `sheet`, replacing an older one.
    pub fn write(&self, sheet: &Sheet) -> std::io::Result<()> {
        let png_path = self
            .png_path(&sheet.index)
            .ok_or_else(|| std::io::Error::other("bad sheet file name"))?;
        std::fs::create_dir_all(&self.dir)?;
        // Drop sheets of older versions.
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "png") && path != png_path {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        std::fs::write(&png_path, &sheet.png)?;
        let index = serde_json::to_vec(&sheet.index).map_err(std::io::Error::other)?;
        std::fs::write(self.dir.join(INDEX_FILE), index)
    }
}

/// The built-in fallback table holds Zalo's own emoticons only (ASCII codes); the web client's
/// table also has the Unicode emoji.
pub fn is_partial(index: &SheetIndex) -> bool {
    index.cells.keys().all(|k| k.is_ascii())
}

/// The sheet from `cache`, or else discovered and downloaded with `fetch` and then cached.
pub async fn load<F: Fetch>(fetch: &F, cache: Option<&Cache>) -> Result<Sheet, String> {
    load_with_fallback(fetch, cache, None).await
}

/// Like [`load`], but when the web client's bundle cannot be read (it changed, or only the CDN
/// is reachable) the sheet at `fallback.sheet_url` is used with `fallback.cells`, a small
/// built-in table. A cached fallback sheet is replaced by the full one as soon as discovery
/// works again.
pub async fn load_with_fallback<F: Fetch>(
    fetch: &F,
    cache: Option<&Cache>,
    fallback: Option<&SheetIndex>,
) -> Result<Sheet, String> {
    let cached = cache.and_then(Cache::read);
    if let Some(sheet) = &cached
        && !is_partial(&sheet.index)
    {
        return Ok(sheet.clone());
    }
    let index = match discover(fetch).await {
        Ok(index) => index,
        // Keep what is cached, else fall back to the built-in table.
        Err(e) => match (cached, fallback) {
            (Some(sheet), _) => return Ok(sheet),
            (None, Some(fallback)) => {
                log::info!("emoji table not found in the web client ({e}); using the built-in one");
                fallback.clone()
            }
            (None, None) => return Err(e),
        },
    };
    let png = fetch.get(&index.sheet_url).await?;
    if !png.starts_with(b"\x89PNG") {
        return Err("the sheet is not a PNG".into());
    }
    let sheet = Sheet { index, png };
    if let Some(cache) = cache
        && let Err(e) = cache.write(&sheet)
    {
        log::warn!(
            "cannot cache the emoji sheet in {}: {e}",
            zalo_redact::file_label(cache.dir())
        );
    }
    Ok(sheet)
}

#[cfg(test)]
mod tests;
