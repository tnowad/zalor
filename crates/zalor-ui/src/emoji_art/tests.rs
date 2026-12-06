#![allow(clippy::float_cmp, clippy::needless_pass_by_value)] // exact layout sizes; short helpers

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
