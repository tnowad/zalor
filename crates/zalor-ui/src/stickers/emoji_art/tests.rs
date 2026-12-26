#![allow(
    clippy::float_cmp,
    clippy::needless_pass_by_value,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // exact layout sizes; short helpers; pixel maths

use super::tokens::{Piece, tokenize};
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
    let cols = 10;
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

// ---- the shared tokenizer, big emoji, copy and search ----------------------------------------

fn pieces(text: &str) -> Vec<(char, &str)> {
    tokenize(text)
        .into_iter()
        .map(|p| {
            let kind = match &p {
                Piece::Text(_) => 't',
                Piece::Emoji(_) => 'e',
                Piece::Emoticon { .. } => 'c',
            };
            (kind, &text[p.range().clone()])
        })
        .collect()
}

#[test]
fn tokenizer_splits_unicode_emoji_and_emoticons() {
    assert_eq!(
        pieces("hi :) 👨‍👩‍👧 /-heart 👍🏽 🇻🇳 ❤️ 1️⃣ x"),
        [
            ('t', "hi "),
            ('c', ":)"),
            ('t', " "),
            ('e', "👨‍👩‍👧"),
            ('t', " "),
            ('c', "/-heart"),
            ('t', " "),
            ('e', "👍🏽"),
            ('t', " "),
            ('e', "🇻🇳"),
            ('t', " "),
            ('e', "❤️"),
            ('t', " "),
            ('e', "1️⃣"),
            ('t', " x"),
        ]
    );
    // Emoticons only count as whole words, as in the official client.
    assert_eq!(pieces("a:)b"), [('t', "a:)b")]);
    assert_eq!(pieces(""), []);
    // The pieces always cover the text.
    let text = "x 😀:) :d.\n_()_ 🏳️‍🌈 y";
    let joined: String = pieces(text).iter().map(|(_, s)| *s).collect();
    assert_eq!(joined, text);
}

#[test]
fn only_emoji_messages_are_big() {
    assert_eq!(only_emoji("😀"), Some(1));
    assert_eq!(only_emoji("😀 😀\n👍🏽"), Some(3));
    assert_eq!(only_emoji(":) /-strong"), Some(2));
    assert_eq!(only_emoji("👨‍👩‍👧"), Some(1));
    // No upper limit, like the official client.
    assert_eq!(only_emoji(&"😀".repeat(12)), Some(12));
    assert_eq!(only_emoji("😀 ok"), None);
    assert_eq!(only_emoji("a:)"), None);
    assert_eq!(only_emoji(""), None);
    assert_eq!(only_emoji("   "), None);
}

fn galley_text(text: &str) -> String {
    let mut job = LayoutJob::default();
    append_text(&mut job, text, 0.0, &base());
    job.text
}

#[test]
fn copy_round_trips_emoji_and_emoticons() {
    let text = "a :) b /-heart 👨‍👩‍👧 c 👍🏽 :d";
    let galley = galley_text(text);
    // The laid-out text has markers and fallback emoji, so it differs from the source.
    assert_ne!(galley.chars().count(), text.chars().count());
    assert_eq!(decode(&galley).text, text);
    let n = galley.chars().count();
    assert_eq!(source_slice(&galley, 0, n), text);
    // Selections through the middle keep the pieces whole and in order.
    let src = decode(&galley);
    let at = |needle: &str| {
        let byte = src.text.find(needle).unwrap();
        src.at[src.text[..byte].chars().count()]
    };
    let (lo, hi) = (at("b /-heart"), at("c 👍🏽"));
    assert_eq!(source_slice(&galley, lo, hi), "b /-heart 👨‍👩‍👧 ");
    // Text without emoji is untouched and one to one.
    let plain = galley_text("no emoji");
    assert_eq!(plain, "no emoji");
    assert_eq!(source_slice(&plain, 3, 8), "emoji");
}

#[test]
fn decode_maps_every_source_char_to_a_galley_char() {
    let text = "x :) y";
    let galley = galley_text(text);
    let d = decode(&galley);
    assert_eq!(d.text, text);
    assert_eq!(d.at.len(), text.chars().count());
    // Characters after the emoticon sit after its marker and fallback emoji.
    assert_eq!(d.at[0], 0);
    assert!(d.at[5] >= d.at[3] + 2);
    assert!(d.at.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn marked_text_cuts_around_emoji_and_keeps_them_whole() {
    let text = "ab 😀 cd :) ef";
    let hot = TextFormat {
        color: Color32::RED,
        ..base()
    };
    // Mark "b 😀 c" and ":) e".
    let b = text.find('b').unwrap();
    let c_end = text.find("cd").unwrap() + 1;
    let colon = text.find(":)").unwrap();
    let e = text.find("ef").unwrap() + 1;
    let mut job = LayoutJob::default();
    append_marked(&mut job, text, &[b..c_end, colon..e], 0.0, &base(), &hot);
    assert_eq!(decode(&job.text).text, text);
    let red: String = job
        .sections
        .iter()
        .filter(|s| s.format.color == Color32::RED)
        .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
        .collect();
    assert!(
        red.contains('b') && red.contains('c') && red.contains('e'),
        "{red:?}"
    );
    assert!(!red.contains('a') && !red.contains('f'));
}

#[test]
fn search_highlights_emoticons_by_their_source_text() {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    let mut hits = (Vec::new(), Vec::new(), Vec::new());
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let mut job = LayoutJob::default();
        append_text(&mut job, "xin chào :) và 😀 nhé", 0.0, &base());
        job.wrap.max_width = 400.0;
        let galley = ui.painter().layout_job(job);
        hits.0 = crate::log_extras::highlight_rects(&galley, ":)");
        hits.1 = crate::log_extras::highlight_rects(&galley, "😀 nhé");
        hits.2 = crate::log_extras::highlight_rects(&galley, "chào :) và");
    });
    out.textures_delta.clear();
    // The emoticon is found by its spelling, and its rect is the picture's, not zero wide.
    assert_eq!(hits.0.len(), 1);
    assert!(hits.0[0].width() > 8.0, "{:?}", hits.0);
    assert_eq!(hits.1.len(), 1);
    // A match across the emoticon is one rect, wider than the emoticon alone.
    assert_eq!(hits.2.len(), 1);
    assert!(hits.2[0].width() > hits.0[0].width());
    assert!(hits.2[0].min.x < hits.0[0].min.x && hits.2[0].max.x > hits.0[0].max.x);
}

#[test]
fn labels_use_the_shared_layer() {
    let mut job = single_line("hi :) 😀", FontId::proportional(14.0), Color32::BLACK);
    assert_eq!(job.wrap.max_rows, 1);
    job.wrap.max_width = 300.0;
    let spots = layout(job);
    let keys: Vec<&str> = spots.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, [":)", "😀"]);
}

#[test]
fn reactions_use_their_zalo_emoticon_cell() {
    let ctx = egui::Context::default();
    let cells = [("/-strong", (43, 34)), ("👍", (1, 1))];
    install(
        &ctx,
        EmojiSheet {
            width: 102,
            height: 82,
            rgba: vec![255; 102 * 82 * 4].into(),
            columns: 51,
            cells: std::sync::Arc::new(cells.iter().map(|(k, c)| ((*k).to_owned(), *c)).collect()),
        },
    );
    let sheet = installed(&ctx);
    assert_eq!(reaction_key(sheet.as_deref(), "👍"), "/-strong");
    // Without the emoticon's cell, or a sheet, the emoji itself is drawn.
    assert_eq!(reaction_key(sheet.as_deref(), "❤"), "❤");
    assert_eq!(reaction_key(None, "👍"), "👍");
}

#[test]
fn an_endless_joined_sequence_is_cut_into_pieces() {
    let text = format!("\u{1F468}{}", "\u{200D}\u{1F469}".repeat(5000));
    let found = clusters(&text);
    assert!(found.len() > 500);
    assert!(
        found
            .iter()
            .all(|r| text[r.clone()].chars().count() <= MAX_CLUSTER_CHARS + 1)
    );
    // A family with skin tones, among the longest real ones, stays one.
    let family = "\u{1F468}\u{1F3FD}\u{200D}\u{1F469}\u{1F3FD}\u{200D}\u{1F467}\u{1F3FD}\u{200D}\u{1F466}\u{1F3FD}";
    assert_eq!(clusters(family), std::slice::from_ref(&(0..family.len())));
}

#[test]
fn a_reaction_kept_as_its_code_is_drawn_as_a_picture() {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    // No sheet: every extended reaction still fits its cell, never as the letters of its code.
    let unknown = ["/-newcode", ":brandnew"];
    for code in zalor_model::emoji_set::EXTRA_REACTIONS
        .iter()
        .chain(&unknown)
    {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let cell = Rect::from_min_size(egui::pos2(10.0, 10.0), Vec2::splat(18.0));
            reaction(ui, code, cell, 16.0);
            reaction_button(ui, code, 22.0, 44.0);
        });
        out.textures_delta.clear();
        let painted = crate::test_support::texts(&out);
        assert!(painted.iter().all(|t| t != *code), "{code}: {painted:?}");
        assert!(
            painted.iter().all(|t| t.chars().count() <= 2),
            "{code}: {painted:?}"
        );
    }
}

// ---- every context gets the sheet ---------------------------------------------------------------

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use zalor_model::{Account, ClientEvent, EmojiSheetSource, State, UserId};

/// A client's source: how often it was loaded, and the pixels it gave out last.
#[derive(Default)]
struct Loads {
    count: AtomicUsize,
    last: Mutex<Option<Weak<[u8]>>>,
    broken: std::sync::atomic::AtomicBool,
}

fn deliver(state: &mut State) -> Arc<Loads> {
    let loads = Arc::new(Loads::default());
    let kept = loads.clone();
    state.apply(ClientEvent::EmojiSheetLoaded(EmojiSheetSource::new(
        move || {
            kept.count.fetch_add(1, Ordering::SeqCst);
            if kept.broken.load(Ordering::SeqCst) {
                return Err("broken".to_owned());
            }
            let sheet = sheet();
            *kept.last.lock().unwrap() = Some(Arc::downgrade(&sheet.rgba));
            Ok(sheet)
        },
    )));
    loads
}

fn frame(ctx: &Context, state: &State, time: f64) {
    let input = egui::RawInput {
        time: Some(time),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| keep(ui.ctx(), state));
    out.textures_delta.clear();
}

/// Frames until the loading thread's sheet is uploaded.
fn until_installed(ctx: &Context, state: &State) -> Arc<Installed> {
    for _ in 0..1000 {
        frame(ctx, state, 0.0);
        if let Some(installed) = installed(ctx) {
            return installed;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the sheet never arrived");
}

#[test]
fn every_context_gets_the_sheet_and_none_keeps_the_pixels() {
    let mut state = State::new();
    let loads = deliver(&mut state);
    let (window, bubble) = (Context::default(), Context::default());
    // Two at once.
    frame(&window, &state, 0.0);
    frame(&bubble, &state, 0.0);
    let first = until_installed(&window, &state);
    let second = until_installed(&bubble, &state);
    assert!(first.sheet.rgba.is_empty() && second.sheet.rgba.is_empty());
    assert_eq!(loads.count.load(Ordering::SeqCst), 2);
    let last = loads.last.lock().unwrap().clone().expect("loaded");
    assert!(last.upgrade().is_none(), "pixels kept");
    // Once per context, not once per frame.
    frame(&window, &state, 1.0);
    frame(&window, &state, 100.0);
    assert_eq!(loads.count.load(Ordering::SeqCst), 2);
    // The window opened again after the first was dropped.
    drop(window);
    let reopened = Context::default();
    assert!(until_installed(&reopened, &state).uv("😀").is_some());
    assert_eq!(loads.count.load(Ordering::SeqCst), 3);
}

#[test]
fn a_context_older_than_the_download_gets_the_sheet_when_it_arrives() {
    let mut state = State::new();
    let ctx = Context::default();
    frame(&ctx, &state, 0.0);
    assert!(installed(&ctx).is_none());
    deliver(&mut state);
    until_installed(&ctx, &state);
}

#[test]
fn an_account_switch_keeps_the_sheet() {
    let account = |id: &str| Account {
        user_id: UserId::new(id),
        display_name: id.to_owned(),
        phone: None,
        avatar_url: None,
    };
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(account("1")));
    let loads = deliver(&mut state);
    state.apply(ClientEvent::AccountSwitched {
        next: Some(account("2")),
        cache: None,
    });
    assert_eq!(state.account().map(|a| a.user_id.as_str()), Some("2"));
    until_installed(&Context::default(), &state);
    assert_eq!(loads.count.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_load_is_tried_again_later() {
    let mut state = State::new();
    let loads = deliver(&mut state);
    loads.broken.store(true, Ordering::SeqCst);
    let ctx = Context::default();
    frame(&ctx, &state, 0.0);
    // Until the thread has answered and a frame has read it.
    let kept = || {
        ctx.data(|d| d.get_temp::<Kept>(Id::unique("zalor-emoji-sheet-kept")))
            .unwrap()
    };
    let failed = || {
        matches!(
            &kept().lock().unwrap().as_ref().unwrap().step,
            Step::Failed(_)
        )
    };
    for _ in 0..1000 {
        frame(&ctx, &state, 1.0);
        if failed() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(failed());
    for time in [2.0, 30.0, 60.0] {
        frame(&ctx, &state, time);
    }
    assert_eq!(loads.count.load(Ordering::SeqCst), 1);
    loads.broken.store(false, Ordering::SeqCst);
    for _ in 0..1000 {
        frame(&ctx, &state, 62.0);
        if installed(&ctx).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(installed(&ctx).is_some());
    assert_eq!(loads.count.load(Ordering::SeqCst), 2);
}
