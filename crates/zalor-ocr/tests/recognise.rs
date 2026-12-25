//! Recognition of pictures drawn here, with the installed Tesseract. `ZALOR_TESSERACT` names
//! one that is not in `PATH`. Without one that reads Vietnamese these say so and pass.

#![expect(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "a few hundred pixels"
)]

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};
use zalor_ocr::tesseract::Tesseract;
use zalor_ocr::{Cancel, Engine, Limits, Page, recognise};

const FONT: &[u8] = include_bytes!("../../zalor-ui/assets/fonts/Inter-Regular.ttf");

struct Pen<'a> {
    path: &'a mut PathBuilder,
    at: (f32, f32),
}

/// Font outlines point up; pictures down.
impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.at.0 + x, self.at.1 - y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.at.0 + x, self.at.1 - y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (ox, oy) = self.at;
        self.path.quad_to(ox + cx, oy - cy, ox + x, oy - y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (ox, oy) = self.at;
        self.path
            .cubic_to(ox + ax, oy - ay, ox + bx, oy - by, ox + x, oy - y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

/// `lines` in `size` pixel letters, dark on light.
fn draw(lines: &[&str], size: f32, width: u32) -> (Vec<u8>, u32, u32) {
    paint(lines, size, width, (255, 20, 0.0))
}

/// The same with the greys of paper and ink, and the page turned by `degrees`.
fn paint(
    lines: &[&str],
    size: f32,
    width: u32,
    (paper, ink, degrees): (u8, u8, f32),
) -> (Vec<u8>, u32, u32) {
    let font = FontRef::new(FONT).unwrap();
    let outlines = font.outline_glyphs();
    let metrics = font.glyph_metrics(Size::new(size), LocationRef::default());
    let charmap = font.charmap();
    let step = size * 1.6;
    let height = (step * (lines.len() as f32 + 0.6)) as u32;
    let mut picture = Pixmap::new(width, height).unwrap();
    picture.fill(Color::from_rgba8(paper, paper, paper, 255));
    let mut path = PathBuilder::new();
    for (i, line) in lines.iter().enumerate() {
        let mut x = size;
        let y = step * (i as f32 + 1.0);
        for c in line.chars() {
            let glyph = charmap.map(c).unwrap();
            if let Some(outline) = outlines.get(glyph) {
                let settings = DrawSettings::unhinted(Size::new(size), LocationRef::default());
                let mut pen = Pen {
                    path: &mut path,
                    at: (x, y),
                };
                outline.draw(settings, &mut pen).unwrap();
            }
            x += metrics.advance_width(glyph).unwrap_or(size / 2.0);
        }
        assert!(x < width as f32, "the line does not fit");
    }
    let mut paint = Paint::default();
    paint.set_color_rgba8(ink, ink, ink, 255);
    paint.anti_alias = true;
    picture.fill_path(
        &path.finish().unwrap(),
        &paint,
        FillRule::Winding,
        Transform::from_rotate_at(degrees, width as f32 / 2.0, height as f32 / 2.0),
        None,
    );
    (picture.take(), width, height)
}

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

/// How many characters of `want` are not read back, of 1000: the edit distance.
fn errors_per_thousand(want: &str, got: &str) -> usize {
    let (want, got): (Vec<char>, Vec<char>) = (want.chars().collect(), got.chars().collect());
    let mut row: Vec<usize> = (0..=got.len()).collect();
    for (i, a) in want.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, b) in got.iter().enumerate() {
            let next = (corner + usize::from(a != b))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            corner = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[got.len()] * 1000 / want.len().max(1)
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
