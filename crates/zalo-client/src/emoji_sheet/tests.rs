use std::fmt::Write as _;

use super::*;
use crate::testing::{ScriptedTransport, TempDir};

/// A synthetic bundle with the same shape as the web client's emoji config (not its code).
fn bundle() -> String {
    let mut table =
        String::from(r#"{":)":"42 8","/-heart":"43 5",":\')":"42 3","😀":"20 1","©":"1 1""#);
    for i in 1..=20 {
        let _ = write!(table, r#","k{i}":"2 {i}""#);
    }
    table.push('}');
    format!(
        "var a=1;cfg={{emojiData:n(\"l/2e\"),emojiRC:n(\"tDit\"),\
         emojiImg:\"assets/emoji.0123abcd.png?v=20180604\"}};\
         other:function(e){{e.exports=JSON.parse('{{\"x\":1}}')}},\
         tDit:function(e){{e.exports=JSON.parse('{table}')}}"
    )
}

const PAGE: &str = r#"<html><head><script src="https://stc.example/sdk.min.js"></script>
<script src="libs/local.js"></script><script defer="defer" src="https://cdn.example/v1/render.abc.js"></script>
<link href="x.css"></head></html>"#;

fn png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend_from_slice(b"fake");
    v
}

const SHEET: &str = "https://chat.zalo.me/assets/emoji.0123abcd.png";

fn served() -> ScriptedTransport {
    let t = ScriptedTransport::new();
    t.serve_bytes(WEB_ORIGIN, 200, PAGE.as_bytes().to_vec());
    t.serve_bytes(
        "https://cdn.example/v1/render.abc.js",
        200,
        bundle().into_bytes(),
    );
    t.serve_bytes("https://chat.zalo.me/libs/local.js", 404, Vec::new());
    t.serve_bytes(SHEET, 200, png());
    t
}

#[test]
fn scripts_are_found_and_resolved() {
    assert_eq!(
        script_urls(PAGE, WEB_ORIGIN),
        [
            "https://stc.example/sdk.min.js",
            "https://chat.zalo.me/libs/local.js",
            "https://cdn.example/v1/render.abc.js",
        ]
    );
}

#[test]
fn sheet_path_and_cells_come_from_the_bundle() {
    let b = bundle();
    assert_eq!(sheet_path(&b), Some("assets/emoji.0123abcd.png"));
    let cells = cell_table(&b).unwrap();
    assert_eq!(cells[":)"], (42, 8));
    assert_eq!(cells[":')"], (42, 3));
    assert_eq!(cells["/-heart"], (43, 5));
    assert_eq!(cells["\u{1f600}"], (20, 1));
    assert_eq!(cells["©"], (1, 1));
    assert_eq!(cells.len(), 25);
}

#[test]
fn a_bundle_without_the_config_has_no_table() {
    assert_eq!(
        cell_table("emojiRC:n(\"q\"),q:function(e){e.exports=JSON.parse('{\"a\":\"1 1\"}')}"),
        None
    );
    assert_eq!(sheet_path("var x=1"), None);
}

#[test]
fn unescapes_javascript_strings() {
    assert_eq!(
        unescape_single_quoted(r"a\'b\\cé😀'rest").unwrap(),
        "a'b\\cé😀"
    );
    assert_eq!(unescape_single_quoted("unterminated"), None);
}

#[tokio::test]
async fn load_discovers_downloads_and_caches() {
    let dir = TempDir::new("emoji-sheet");
    let cache = Cache::new(dir.path().join("emoji"));
    let t = served();
    let sheet = load(&t, Some(&cache)).await.unwrap();
    assert_eq!(sheet.index.sheet_url, SHEET);
    assert_eq!(sheet.png, png());
    assert!(dir.path().join("emoji/emoji.0123abcd.png").exists());
    assert_eq!(cache.read(), Some(sheet.clone()));

    // A second load is served from the cache: no more downloads.
    let before = t.downloads().len();
    let again = load(&t, Some(&cache)).await.unwrap();
    assert_eq!(again, sheet);
    assert_eq!(t.downloads().len(), before);
}

#[tokio::test]
async fn load_fails_cleanly_without_the_network() {
    let t = ScriptedTransport::new();
    t.serve_bytes(WEB_ORIGIN, 503, Vec::new());
    assert!(load(&t, None).await.is_err());

    // A sheet that is not a PNG is refused and not cached.
    let dir = TempDir::new("emoji-sheet-bad");
    let cache = Cache::new(dir.path());
    let t = served();
    t.serve_bytes(SHEET, 200, b"<html>".to_vec());
    assert!(load(&t, Some(&cache)).await.is_err());
    assert_eq!(cache.read(), None);
}

#[test]
fn a_new_version_replaces_the_old_sheet() {
    let dir = TempDir::new("emoji-sheet-versions");
    let cache = Cache::new(dir.path());
    let mut sheet = Sheet {
        index: SheetIndex {
            sheet_url: "https://chat.zalo.me/assets/emoji.old.png".into(),
            cells: BTreeMap::new(),
        },
        png: png(),
    };
    cache.write(&sheet).unwrap();
    sheet.index.sheet_url = "https://chat.zalo.me/assets/emoji.new.png".into();
    cache.write(&sheet).unwrap();
    assert!(!dir.path().join("emoji.old.png").exists());
    assert_eq!(cache.read().unwrap().index.sheet_url, sheet.index.sheet_url);
    // Odd file names in a URL are refused.
    sheet.index.sheet_url = "https://x/assets/..%2f..%2fevil.png?".into();
    assert!(cache.png_path(&sheet.index).is_none());
}

fn builtin() -> SheetIndex {
    SheetIndex {
        sheet_url: SHEET.into(),
        cells: BTreeMap::from([(":)".to_owned(), (42, 8))]),
    }
}

#[tokio::test]
async fn load_falls_back_to_the_built_in_table() {
    let dir = TempDir::new("emoji-sheet-fallback");
    let cache = Cache::new(dir.path().join("emoji"));
    // The page has no bundle with the config, but the CDN has the sheet.
    let t = ScriptedTransport::new();
    t.serve_bytes(WEB_ORIGIN, 200, b"<html></html>".to_vec());
    t.serve_bytes(SHEET, 200, png());
    assert!(load(&t, Some(&cache)).await.is_err());
    let sheet = load_with_fallback(&t, Some(&cache), Some(&builtin()))
        .await
        .unwrap();
    assert_eq!(sheet.index, builtin());
    // Cached, but the next start looks for the full table again and keeps this one if none.
    assert_eq!(cache.read(), Some(sheet.clone()));
    let again = load_with_fallback(&t, Some(&cache), Some(&builtin()))
        .await
        .unwrap();
    assert_eq!(again, sheet);

    // Once the web client can be read, the full table replaces the fallback one.
    let full = served();
    let upgraded = load_with_fallback(&full, Some(&cache), Some(&builtin()))
        .await
        .unwrap();
    assert_eq!(upgraded.index.cells.len(), 25);
    assert_eq!(upgraded.index.cells["/-heart"], (43, 5));
}

/// The window searched for `JSON.parse(` must not cut a character in half.
#[test]
fn a_multibyte_character_at_the_window_edge() {
    let body = format!(r#"emojiRC:n("12") 12:function({}é"#, "a".repeat(63));
    assert_eq!(cell_table(&body), None);
}

#[test]
fn truncated_bundles_never_panic() {
    let bundle = "emojiRC:n(\"12\") emojiImg:\"assets/é.png?v=1\" \
                  12:function(e){e.exports=JSON.parse('{\"é\":\"1 2\",\"\\u\\x\\ud800\":\"é\"}')}";
    for (end, _) in bundle.char_indices() {
        let _ = cell_table(&bundle[..end]);
        let _ = sheet_path(&bundle[..end]);
        let _ = cell_table(&format!("{}{}", &bundle[..end], "é".repeat(40)));
    }
}
