#![allow(
    clippy::float_cmp,
    clippy::needless_pass_by_value,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // exact layout sizes; short helpers; pixel maths

use super::*;
use std::collections::HashMap;

fn base() -> TextFormat {
    TextFormat {
        font_id: FontId::proportional(15.0),
        color: Color32::BLACK,
        ..Default::default()
    }
}

fn texts(text: &str) -> Vec<&str> {
    clusters(text).into_iter().map(|r| &text[r]).collect()
}

#[test]
fn finds_emoji_clusters() {
    assert_eq!(texts("hi 😀 there"), ["😀"]);
    assert_eq!(texts("❤️❤"), ["❤️", "❤"]);
    assert_eq!(texts("👍🏽 ok"), ["👍🏽"]);
    assert_eq!(texts("👨‍👩‍👧 family"), ["👨‍👩‍👧"]);
    assert_eq!(texts("🇻🇳🇺🇸"), ["🇻🇳", "🇺🇸"]);
    assert_eq!(texts("1️⃣ 2 #⃣"), ["1️⃣", "#⃣"]);
    assert_eq!(texts("Tiếng Việt :) 123"), Vec::<&str>::new());
    assert_eq!(texts("© 2026"), ["©"]);
}

#[test]
fn append_keeps_characters_one_to_one() {
    let text = "a 😀 b 👨‍👩‍👧 c";
    let mut job = LayoutJob::default();
    append(&mut job, text, 0.0, &base());
    assert_eq!(job.text, text);
    // a, 😀, b, 👨, tail, c
    assert_eq!(job.sections.len(), 6);
    assert!(is_hidden(&job.sections[1].format));
    assert_eq!(job.sections[4].format.font_id.size, TAIL_SIZE);
    assert!(!is_hidden(&job.sections[0].format));

    let mut plain = LayoutJob::default();
    append(&mut plain, "no emoji here", 4.0, &base());
    assert_eq!(plain.sections.len(), 1);
    assert_eq!(plain.sections[0].leading_space, 4.0);
}

#[test]
fn emoji_in_a_row_stay_separate() {
    // egui merges neighbouring sections of the same format: each emoji must still be its own.
    let mut job = LayoutJob::default();
    append(&mut job, "😆❤👍 😀😀", 0.0, &base());
    let spots = layout(job);
    let keys: Vec<&str> = spots.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, ["😆", "❤", "👍", "😀", "😀"]);
}

fn layout(job: LayoutJob) -> Vec<Spot> {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    let mut spots_out = Vec::new();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let galley = ui.painter().layout_job(job.clone());
        spots_out = spots(&galley);
    });
    out.textures_delta.clear();
    spots_out
}

#[test]
fn spots_follow_the_layout_across_lines() {
    let mut job = LayoutJob::default();
    append(
        &mut job,
        "x 😀\nsecond line 👨‍👩‍👧 and a long tail that wraps 👍🏽",
        0.0,
        &base(),
    );
    job.wrap.max_width = 120.0;
    let spots = layout(job);
    let keys: Vec<&str> = spots.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, ["😀", "👨‍👩‍👧", "👍🏽"]);
    assert_eq!(spots[1].fallback, "👨");
    // Each later spot is on a lower (or the same) line.
    assert!(spots[0].rect.min.y < spots[1].rect.min.y);
    assert!(spots[1].rect.min.y <= spots[2].rect.min.y);
    assert!(spots.iter().all(|s| s.rect.width() > 1.0));
}

#[test]
fn emoticons_use_their_own_key() {
    let index = crate::composer::shortcuts::EMOTICONS
        .iter()
        .position(|(k, _)| *k == "/-heart")
        .unwrap();
    let mut job = LayoutJob::default();
    append(&mut job, "love ", 0.0, &base());
    append_emoticon(&mut job, index, "❤", &base());
    append(&mut job, " 😀", 0.0, &base());
    assert_eq!(job.text.chars().count(), 5 + emoticon_chars("❤") + 2);
    let spots = layout(job);
    let keys: Vec<&str> = spots.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, ["/-heart", "😀"]);
    assert_eq!(spots[0].fallback, "❤");
}

fn sheet() -> EmojiSheet {
    let mut cells = HashMap::new();
    cells.insert("😀".to_owned(), (2, 3));
    cells.insert(":)".to_owned(), (51, 4));
    EmojiSheet {
        width: 51 * 4,
        height: 4 * 4,
        rgba: vec![255; 51 * 4 * 16 * 4].into(),
        columns: 51,
        cells: Arc::new(cells),
    }
}

#[test]
fn installed_sheet_maps_cells_to_uv() {
    let ctx = Context::default();
    assert!(installed(&ctx).is_none());
    install(&ctx, sheet());
    let s = installed(&ctx).unwrap();
    let uv = s.uv("😀").unwrap();
    assert!((uv.min.x - 1.0 / 51.0).abs() < 1e-6);
    assert!((uv.min.y - 0.5).abs() < 1e-6);
    assert!((uv.width() - 1.0 / 51.0).abs() < 1e-6);
    assert!((uv.height() - 0.25).abs() < 1e-6);
    let last = s.uv(":)").unwrap();
    assert!((last.max.x - 1.0).abs() < 1e-5 && (last.max.y - 1.0).abs() < 1e-5);
    assert!(s.uv("nope").is_none());

    // A malformed sheet is ignored.
    let ctx = Context::default();
    let mut bad = sheet();
    bad.rgba = vec![0; 3].into();
    install(&ctx, bad);
    assert!(installed(&ctx).is_none());
}

#[test]
fn paints_with_and_without_the_sheet() {
    for with_sheet in [false, true] {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        if with_sheet {
            install(&ctx, sheet());
        }
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut job = LayoutJob::default();
            append(&mut job, "a 😀 b", 0.0, &base());
            let galley = ui.painter().layout_job(job);
            paint(ui.painter(), &galley, pos2(0.0, 0.0), Color32::BLACK);
            let _ = button(ui, "😀", 20.0, 34.0);
        });
        out.textures_delta.clear();
    }
}

#[test]
fn own_art_covers_the_reactions() {
    let mut seen = std::collections::HashSet::new();
    for c in faces::KEYS {
        assert!(seen.insert(*c), "{c:?} twice in KEYS");
        let img = faces::render(*c).unwrap_or_else(|| panic!("no art for {c:?}"));
        assert_eq!(img.size, [faces::CELL; 2]);
        // Something is drawn, and the corners are clear.
        assert!(img.pixels.iter().any(|p| p.a() == 255), "{c:?} is empty");
        assert_eq!(img.pixels[0], Color32::TRANSPARENT);
    }
    for reaction in crate::reactions::PALETTE {
        assert!(has_art(reaction), "{reaction}");
    }
    assert!(has_art("\u{2764}\u{FE0F}"));
    assert!(!has_art("\u{1F44D}\u{1F3FD}"));
    assert!(!has_art("a"));
}

#[test]
fn own_art_stands_in_for_emoji_and_emoticons() {
    assert_eq!(own_char("\u{1F600}", "\u{1F600}"), Some('\u{1F600}'));
    assert_eq!(own_char(":)", "\u{1F60A}"), Some('\u{1F60A}'));
    assert_eq!(own_char("/-heart", "\u{2764}"), Some('\u{2764}'));
    assert_eq!(own_char("\u{1F44D}\u{1F3FD}", "\u{1F44D}"), None);
    assert_eq!(own_char("\u{1F680}", "\u{1F680}"), None);
}

/// A synthetic 51 x 41 sheet of 2 px cells, cell `(c, r)` filled with `[c, r, 7, 255]`: nothing of
/// Zalo's art, only the geometry.
fn fixture() -> EmojiSheet {
    let (w, h) = (51 * 2, 41 * 2);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            rgba.extend([(x / 2 + 1) as u8, (y / 2 + 1) as u8, 7, 255]);
        }
    }
    let mut cells = HashMap::new();
    cells.insert(":d".to_owned(), (42, 1));
    cells.insert(":)".to_owned(), (42, 8));
    cells.insert("\u{1F600}".to_owned(), (27, 21));
    EmojiSheet {
        width: w as u32,
        height: h as u32,
        rgba: rgba.into(),
        columns: 51,
        cells: Arc::new(cells),
    }
}

#[test]
fn background_position_82_0_is_column_41_of_51() {
    // The picker's `:d` is `background-position: 82% 0%` with `background-size: 5100%`: 82% of
    // (51 - 1) cells is zero-based column 41, the 42nd.
    let (col, row) = zalor_model::emoji_set::cell_at_position(82.0, 0.0, 51, 41);
    assert_eq!((col, row), (42, 1));
    let sheet = fixture();
    let pixels = sheet.rgba.clone();
    let ctx = Context::default();
    install(&ctx, sheet);
    let uv = installed(&ctx).unwrap().uv(":d").unwrap();
    assert!((uv.min.x * 51.0 - 41.0).abs() < 1e-4, "{uv:?}");
    assert!(uv.min.y.abs() < 1e-6);
    // The centre of that rectangle lands on the fixture's cell (42, 1).
    let (x, y) = (
        (uv.center().x * 102.0) as usize,
        (uv.center().y * 82.0) as usize,
    );
    assert_eq!(&pixels[(y * 102 + x) * 4..][..3], [42, 1, 7]);
    // `:)` is 82% 17.5%: the same column, 8th row.
    let uv = installed(&ctx).unwrap().uv(":)").unwrap();
    assert!((uv.min.y * 41.0 - 7.0).abs() < 1e-4, "{uv:?}");
}

/// The textures of the pictures a frame painted.
fn painted_textures(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::TextureId> {
    fn walk(shape: &egui::Shape, out: &mut Vec<egui::TextureId>) {
        match shape {
            egui::Shape::Mesh(mesh) => out.push(mesh.texture_id),
            egui::Shape::Vec(list) => list.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in shapes {
        walk(&s.shape, &mut out);
    }
    out
}

/// Draws `emoji` as a picture in a fresh context (with the fixture sheet or without) and returns
/// the sheet's texture id (if any) and the textures painted.
fn draw_one(emoji: &str, with_sheet: bool) -> (Option<egui::TextureId>, Vec<egui::TextureId>) {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    if with_sheet {
        install(&ctx, fixture());
    }
    let sheet_id = installed(&ctx).map(|s| s.texture.id());
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(40.0, 40.0));
        sprite(ui, emoji, emoji, rect, 26.0);
    });
    out.textures_delta.clear();
    (sheet_id, painted_textures(&out.shapes))
}

#[test]
fn the_downloaded_sheet_is_drawn_before_own_art() {
    // 😀 has own art, and a cell in the fixture: the sheet wins.
    let (sheet, painted) = draw_one("\u{1F600}", true);
    assert_eq!(painted, [sheet.unwrap()]);
    // A cell the sheet lacks falls back to own art (😮 is drawn by `faces`).
    let (sheet, painted) = draw_one("\u{1F62E}", true);
    assert_eq!(painted.len(), 1);
    assert_ne!(painted[0], sheet.unwrap());
}

#[test]
fn without_the_sheet_own_art_then_the_font_draws() {
    // No sheet (offline, headless tests): zalor's own art for what it has ...
    let (none, painted) = draw_one("\u{1F600}", false);
    assert!(none.is_none());
    assert_eq!(painted.len(), 1);
    // ... and plain text for the rest (a rocket): no picture at all.
    let (_, painted) = draw_one("\u{1F680}", false);
    assert!(painted.is_empty());
    let (_, painted) = draw_one("\u{1F680}", true);
    assert!(painted.is_empty(), "no cell and no art: the font draws");
}

/// Writes the atlas of own art as a PNG for a look:
///
///     ZALOR_SNAPSHOT_DIR=/tmp/zalor-emoji cargo test -p zalor-ui --release emoji_atlas_png
#[test]
fn emoji_atlas_png() {
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    std::fs::create_dir_all(dir).expect("create the folder");
    let cell = faces::CELL;
    let n = faces::KEYS.len();
    let cols = OWN_COLUMNS;
    let rows = n.div_ceil(cols);
    let mut out = image::RgbaImage::from_pixel(
        (cell * cols) as u32,
        (cell * rows) as u32,
        image::Rgba([255, 255, 255, 255]),
    );
    for (i, c) in faces::KEYS.iter().enumerate() {
        let img = faces::render(*c).unwrap();
        for y in 0..cell {
            for x in 0..cell {
                let p = img.pixels[y * cell + x];
                let a = f32::from(p.a()) / 255.0;
                let blend =
                    |v: u8| (f32::from(v) + 255.0 * (1.0 - a)).clamp(0.0, 255.0).round() as u8;
                out.put_pixel(
                    ((i % cols) * cell + x) as u32,
                    ((i / cols) * cell + y) as u32,
                    image::Rgba([blend(p.r()), blend(p.g()), blend(p.b()), 255]),
                );
            }
        }
    }
    out.save(dir.join("atlas.png")).expect("write the atlas");
}
