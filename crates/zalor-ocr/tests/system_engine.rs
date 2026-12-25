//! The operating system's own engine reads a line drawn here. Run on macOS and Windows only; a
//! system without the engine or its language says so and passes. The lines go straight to
//! stderr, so that a log shows them for a test that passed too.
#![cfg(any(target_os = "macos", windows))]

mod common;

use std::io::Write;

use common::{draw, errors_per_thousand};
use zalor_ocr::{Cancel, Engine, Limits, recognise, system_engine};

const ENGLISH: &str = "The quick brown fox jumps over the lazy dog.";
const VIETNAMESE: &str = "Chiều nay mình gặp nhau ở quán cà phê nhé.";

fn say(words: std::fmt::Arguments<'_>) {
    drop(writeln!(std::io::stderr(), "system OCR: {words}"));
}

/// The characters of 1000 not read back.
fn read(engine: &dyn Engine, line: &str) -> usize {
    let (rgba, w, h) = draw(&[line], 40.0, 1100);
    let page = recognise(engine, &rgba, w, h, &Limits::default(), &Cancel::default())
        .unwrap_or_else(|e| panic!("{} did not run: {e}", engine.info().name));
    let got = page.text();
    let errors = errors_per_thousand(line, &got);
    say(format_args!("{errors} per 1000 wrong, read {got:?}"));
    for word in page.words() {
        let r = word.rect;
        assert!(
            r.w > 0.0 && r.h > 0.0 && r.x >= 0.0 && r.x + r.w <= 1.01,
            "{r:?}"
        );
    }
    errors
}

/// Every way of handing Apple Vision a picture, each with its result.
#[cfg(target_os = "macos")]
fn probe() {
    let (rgba, w, h) = draw(&[ENGLISH], 40.0, 1100);
    let grey = rgba.chunks(4).map(|p| p[0]).collect();
    let grey = image::GrayImage::from_raw(w, h, grey).expect("the drawn picture");
    for (way, result) in zalor_ocr::apple_probe(&grey) {
        say(format_args!("{way}: {result:?}"));
    }
}

#[test]
fn the_system_engine_reads_a_drawn_line() {
    let Some(engine) = system_engine() else {
        say(format_args!(
            "SKIPPED: this system has no engine or no language for it"
        ));
        return;
    };
    let info = engine.info();
    say(format_args!(
        "running {} (Vietnamese: {})",
        info.name, info.vietnamese
    ));
    #[cfg(target_os = "macos")]
    probe();
    assert!(read(engine.as_ref(), ENGLISH) <= 70, "English is misread");
    let errors = read(engine.as_ref(), VIETNAMESE);
    if info.vietnamese {
        assert!(errors <= 150, "Vietnamese is misread");
    } else {
        say(format_args!(
            "SKIPPED the Vietnamese comparison: no Vietnamese in this engine"
        ));
    }
}
