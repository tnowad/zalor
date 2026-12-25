//! The crates that read input from outside keep integer overflow checks in release builds
//! (Cargo.toml, `[profile.release.package.*]`).

const PARSING: &[&str] = &[
    "zalo-proto",
    "zalo-backup",
    "zalo-client",
    "zalo-e2ee",
    "zalo-sync",
    "zalo-realtime",
    "zalo-call",
    "zalo-call-media",
    "zalor-video",
    "zalor-audio",
    "zalor-backend",
];

#[test]
fn release_builds_check_overflow_where_outside_input_is_read() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    // A Windows checkout has "\r\n" endings.
    let manifest = std::fs::read_to_string(path)
        .expect("the workspace manifest")
        .replace('\r', "");
    let off: Vec<_> = PARSING
        .iter()
        .filter(|name| {
            let table = format!("\n[profile.release.package.{name}]\noverflow-checks = true\n");
            !manifest.contains(&table)
        })
        .collect();
    assert!(off.is_empty(), "no overflow checks in release for {off:?}");
}
