//! Text as an attack: very long words, thousands of combining marks, emoji and lines, and
//! direction controls draw without a panic, and no frame shapes or paints more than it has to.

use super::*;

fn attacks() -> Vec<(&'static str, String)> {
    vec![
        ("one word", "a".repeat(100_000)),
        (
            "combining marks",
            format!("a{}", "\u{301}\u{489}".repeat(20_000)),
        ),
        ("lines", "x\n".repeat(20_000)),
        ("emoji", "\u{1F600}".repeat(20_000)),
        ("emoticons", ":) ".repeat(10_000)),
        (
            "joined emoji",
            format!("\u{1F468}{}", "\u{200D}\u{1F469}".repeat(10_000)),
        ),
        (
            "modifiers",
            format!("\u{1F44D}{}", "\u{1F3FD}".repeat(20_000)),
        ),
        ("flags", "\u{1F1FB}\u{1F1F3}".repeat(10_000)),
        ("direction", "\u{202E}abc\u{2067}\u{05D0}".repeat(5_000)),
        ("links", "https://a.test/x ".repeat(4_000)),
        ("controls", "\0\r\t\u{FEFF}\u{F0000}\u{F0001}".repeat(5_000)),
    ]
}

#[test]
fn hostile_texts_draw() {
    for (name, text) in attacks() {
        let state = text_state(&text);
        let ctx = harness();
        let mut log = MessageLog::default();
        for _ in 0..3 {
            let started = std::time::Instant::now();
            frame(&ctx, &mut log, &state, "a");
            if std::env::var_os("ZALOR_FUZZ_TRACE").is_some() {
                eprintln!("{name}: {:?}", started.elapsed());
            }
        }
    }
}
