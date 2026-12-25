//! Recognition of pictures drawn here, with the installed Tesseract. `ZALOR_TESSERACT` names
//! one that is not in `PATH`. Without one that reads Vietnamese these say so and pass.

#![expect(clippy::cast_sign_loss, reason = "a few hundred pixels")]

mod common;

use common::{draw, errors_per_thousand, paint};
use zalor_ocr::tesseract::Tesseract;
use zalor_ocr::{Cancel, Engine, Limits, Page, recognise};

fn engine() -> Option<Tesseract> {
    let found = std::env::var_os("ZALOR_TESSERACT")
        .and_then(Tesseract::at)
        .or_else(Tesseract::find)
        .filter(|t| t.info().vietnamese);
    if found.is_none() {
        eprintln!("skipped: no Tesseract with Vietnamese");
    }
    found
}

fn read(engine: &Tesseract, (rgba, w, h): &(Vec<u8>, u32, u32)) -> Page {
    recognise(engine, rgba, *w, *h, &Limits::default(), &Cancel::default()).unwrap()
}

const VIETNAMESE: [&str; 5] = [
    "Chiều nay mình gặp nhau ở quán cà phê nhé.",
    "Đường Nguyễn Huệ, Phường Bến Nghé, Quận 1",
    "Số tài khoản: 19036123456789 tại ngân hàng",
    "Vui lòng chuyển khoản trước thứ Bảy, cảm ơn bạn!",
    "Những đoá hoa hướng dương nở rực rỡ giữa trời hè.",
];

const ENGLISH: [&str; 3] = [
    "The quick brown fox jumps over the lazy dog.",
    "Meeting moved to Friday at 10:30, room 4B.",
    "Read more at https://example.com/notes today",
];

#[test]
fn printed_vietnamese_and_english_are_read() {
    let Some(engine) = engine() else { return };
    for (lines, size, most) in [
        (&VIETNAMESE[..], 32.0, 30),
        (&VIETNAMESE[..], 15.0, 60),
        (&ENGLISH[..], 28.0, 30),
    ] {
        let page = read(&engine, &draw(lines, size, (size * 28.0) as u32));
        let errors = errors_per_thousand(&lines.join("\n"), &page.text());
        eprintln!("{size} px: {errors} per 1000 wrong");
        assert!(errors <= most, "{errors} per 1000:\n{}", page.text());
    }
}

#[test]
fn words_come_with_their_places() {
    let Some(engine) = engine() else { return };
    let page = read(&engine, &draw(&["Xin chào", "các bạn"], 40.0, 600));
    assert_eq!(page.text(), "Xin chào\ncác bạn");
    let words: Vec<_> = page.words().collect();
    assert!(words[0].rect.x < words[1].rect.x, "left to right");
    assert!(words[0].rect.y < words[2].rect.y, "top to bottom");
    assert!(words.iter().all(|w| w.rect.w > 0.0 && w.rect.h > 0.0));
}

#[test]
fn a_picture_without_text_gives_no_words() {
    let Some(engine) = engine() else { return };
    assert!(read(&engine, &(vec![200; 320 * 200 * 4], 320, 200)).is_empty());
}

/// Pictures less kind than a screenshot. The bounds are loose: they catch a broken pipeline,
/// and the figures printed are the ones `docs/ocr.md` gives.
#[test]
fn harder_pictures() {
    let Some(engine) = engine() else { return };
    let want = VIETNAMESE.join("\n");
    for (what, size, look, most) in [
        ("light on dark", 28.0, (25, 230, 0.0), 80),
        ("grey on grey", 28.0, (170, 90, 0.0), 80),
        ("turned 2 degrees", 28.0, (255, 20, 2.0), 150),
        ("11 px letters", 11.0, (255, 20, 0.0), 300),
    ] {
        let picture = paint(&VIETNAMESE, size, (size * 28.0) as u32, look);
        let errors = errors_per_thousand(&want, &read(&engine, &picture).text());
        eprintln!("{what}: {errors} per 1000 wrong");
        assert!(errors <= most, "{what}: {errors} per 1000");
    }
}
