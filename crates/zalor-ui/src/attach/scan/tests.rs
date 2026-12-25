#![allow(clippy::many_single_char_names, reason = "coordinates")]
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "small pictures"
)]

use egui::Context;
use image::{Rgba, RgbaImage};

use super::detect::{Quad, find_corners};
use super::filter::Look;
use super::*;

/// A light sheet with dark writing, its corners at `q`, on a dark table.
fn photo(w: u32, h: u32, q: Quad) -> RgbaImage {
    let p = q.map(|(x, y)| (x * w as f32, y * h as f32));
    let inside = |x: f32, y: f32| {
        (0..4).all(|i| {
            let (a, b) = (p[i], p[(i + 1) % 4]);
            (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0) >= 0.0
        })
    };
    RgbaImage::from_fn(w, h, |x, y| {
        if !inside(x as f32, y as f32) {
            Rgba([60, 45, 35, 255])
        } else if (x / 9) % 3 == 0 && (y / 11) % 4 == 0 && x > w / 3 && x < 2 * w / 3 {
            Rgba([30, 30, 30, 255])
        } else {
            Rgba([228, 224, 214, 255])
        }
    })
}

const TILTED: Quad = [(0.18, 0.12), (0.83, 0.17), (0.79, 0.9), (0.13, 0.84)];

fn close(a: Quad, b: Quad) -> bool {
    a.iter()
        .zip(&b)
        .all(|(a, b)| (a.0 - b.0).abs() < 0.035 && (a.1 - b.1).abs() < 0.035)
}

#[test]
fn a_tilted_sheet_on_a_table_is_found() {
    let found = find_corners(&photo(900, 1200, TILTED)).expect("no page found");
    assert!(close(found, TILTED), "{found:?}");
}

#[test]
fn a_plain_picture_has_no_page() {
    let flat = RgbaImage::from_pixel(400, 300, Rgba([120, 120, 120, 255]));
    assert_eq!(find_corners(&flat), None);
    assert_eq!(find_corners(&RgbaImage::new(4, 4)), None);
}

#[test]
fn flattening_takes_the_sheet_and_leaves_the_table() {
    let img = photo(600, 800, TILTED);
    let flat = warp::flatten(&img, &TILTED).unwrap();
    let (w, h) = flat.dimensions();
    assert!(
        (370..430).contains(&w) && (560..640).contains(&h),
        "{w}x{h}"
    );
    for (x, y) in [(4, 4), (w - 5, 4), (w - 5, h - 5), (4, h - 5)] {
        assert!(flat.get_pixel(x, y).0[0] > 200, "table at {x},{y}");
    }
    let line = [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0), (0.0, 1.0)];
    assert!(warp::flatten(&img, &[(0.5, 0.5); 4]).is_none());
    // Three corners in a line still map somewhere, or are refused; neither may panic.
    let _ = warp::flatten(&img, &line);
}

#[test]
fn the_looks_whiten_paper_and_keep_ink() {
    // A sheet with a shadow across it, and one dark stroke in the shade.
    let img = RgbaImage::from_fn(200, 200, |x, y| {
        let light = 230 - (x / 2) as u8;
        if (90..100).contains(&y) && x > 150 {
            Rgba([20, 20, 20, 255])
        } else {
            Rgba([light, light, light, 255])
        }
    });
    for look in Look::ALL {
        let out = look.apply(&img);
        assert!(out.get_pixel(10, 10).0[0] > 240, "{look:?}");
        assert!(out.get_pixel(190, 10).0[0] > 225, "{look:?}");
        assert!(out.get_pixel(180, 95).0[0] < 60, "{look:?}");
    }
    let bw = Look::BlackWhite.apply(&img);
    assert!(bw.pixels().all(|p| p.0[0] == 0 || p.0[0] == 255));
}

#[test]
fn a_pdf_has_a_page_per_scan_and_true_offsets() {
    let pages = [
        RgbaImage::from_pixel(100, 140, Rgba([255; 4])),
        RgbaImage::from_pixel(140, 100, Rgba([0, 0, 0, 255])),
    ];
    let bytes = pdf::pdf(&pages).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.starts_with("%PDF-1.4") && text.ends_with("%%EOF\n"));
    assert!(text.contains("/Count 2"));
    assert!(text.contains("/MediaBox [0 0 595.00 833.00]"));
    assert!(text.contains("/MediaBox [0 0 833.00 595.00]"));
    // Every offset in the table points at its object.
    let start: usize = text
        .rsplit("startxref\n")
        .next()
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let table = std::str::from_utf8(&bytes[start..]).unwrap();
    for (i, line) in table.lines().skip(3).take(8).enumerate() {
        let at: usize = line.split(' ').next().unwrap().parse().unwrap();
        assert!(bytes[at..].starts_with(format!("{} 0 obj", i + 1).as_bytes()));
    }
    assert!(pdf::pdf(&[]).is_err());
}

#[test]
fn corners_follow_a_turn_of_the_picture() {
    let turned = corners::rotated_right(TILTED);
    assert!(close(corners::rotated_left(turned), TILTED));
    // The bottom left corner comes to the top left.
    assert_eq!(turned[0], (1.0 - TILTED[3].1, TILTED[3].0));
}

fn frame(ctx: &Context, d: &mut ScanDialog) {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        assert!(matches!(d.show(ui.ctx()), ScanOutcome::Open));
    });
    out.textures_delta.clear();
}

#[test]
fn pages_are_added_and_sent_as_pictures_or_a_document() {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    let mut d = ScanDialog::default();
    frame(&ctx, &mut d);
    assert_eq!(Step::of(&d), Step::Pages);
    d.shot = Some(Box::new(Shot::new(photo(300, 400, TILTED))));
    assert_eq!(Step::of(&d), Step::Corners);
    frame(&ctx, &mut d);
    add(&ctx, &mut d);
    d.shot = Some(Box::new(Shot::new(RgbaImage::new(40, 40))));
    assert!(!d.shot.as_ref().unwrap().found);
    add(&ctx, &mut d);
    // Corners that make no page bring the photo back.
    let mut bad = Shot::new(RgbaImage::new(40, 40));
    bad.corners = [(0.5, 0.5); 4];
    d.shot = Some(Box::new(bad));
    add(&ctx, &mut d);
    assert!(d.shot.is_some() && d.error.is_some() && d.pages.len() == 2);
    d.shot = None;
    d.look = Look::Grey;
    frame(&ctx, &mut d);
    let ScanOutcome::Pictures(pictures) = made(&ctx, &mut d, false) else {
        panic!("no pictures");
    };
    assert_eq!(pictures.len(), 2);
    assert_eq!(pictures[1].0, "scan-2.png");
    assert!(matches!(made(&ctx, &mut d, true), ScanOutcome::Pdf(b) if b.starts_with(b"%PDF")));
}

/// Adds the photo as a page and waits for the thread that flattens it.
fn add(ctx: &Context, d: &mut ScanDialog) {
    d.add_page();
    assert_eq!(Step::of(d), Step::Loading);
    while d.flattening.is_some() {
        d.flattened(ctx);
        std::thread::yield_now();
    }
}

/// Waits for the thread that writes the pages.
fn made(ctx: &Context, d: &mut ScanDialog, pdf: bool) -> ScanOutcome {
    d.make(pdf);
    loop {
        if let Some(done) = d.made(ctx) {
            return done;
        }
        std::thread::yield_now();
    }
}

#[test]
fn a_file_that_is_not_a_picture_says_so() {
    let path = std::env::temp_dir().join(format!("zalor-scan-bad-{}", std::process::id()));
    std::fs::write(&path, b"nothing").unwrap();
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    let mut d = ScanDialog::with_file(path.clone());
    let shot = d.loading.as_ref().unwrap().recv().unwrap();
    assert!(shot.is_err());
    std::fs::remove_file(path).unwrap();
    frame(&ctx, &mut d);
}

/// The scanner with two pages, for a look at the "Copy text" button.
#[test]
fn snapshot_scanner() {
    crate::ocr::tests::snapshot_dark("scanner", true, |ctx| {
        let mut d = ScanDialog::default();
        for _ in 0..2 {
            d.shot = Some(Box::new(Shot::new(photo(300, 400, TILTED))));
            add(ctx, &mut d);
        }
        Box::new(move |ui| {
            let _ = d.show(ui.ctx());
        })
    });
}
