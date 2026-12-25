//! A language key nobody asks for is a string somebody translates for nothing: every key of
//! `en.txt` has to stand, as a string, in some source of the workspace.

use std::collections::HashSet;
use std::path::Path;

/// Keys put together at run time, by their beginning.
const BUILT: [&str; 1] = ["err.what."];

/// Every string literal without spaces in the Rust sources under `folder`.
fn literals(folder: &Path, found: &mut HashSet<String>) {
    for entry in std::fs::read_dir(folder).expect("a source folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name != "target") {
                literals(&path, found);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).expect("a source file");
            // Quotes pair up differently after `'"'` or an escaped one, so every piece between
            // two quotes counts, not every other one.
            found.extend(
                text.split('"')
                    .filter(|piece| !piece.contains(char::is_whitespace))
                    .map(str::to_owned),
            );
        }
    }
}

#[test]
fn every_language_key_is_used() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut used = HashSet::new();
    literals(&root.join("crates"), &mut used);
    literals(&root.join("apps"), &mut used);
    let unused: Vec<&str> = crate::i18n::Lang::En
        .source()
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('=').map(|(key, _)| key.trim()))
        .filter(|key| !used.contains(*key) && !BUILT.iter().any(|b| key.starts_with(b)))
        .collect();
    assert!(
        unused.is_empty(),
        "keys no source asks for; remove them from every file in assets/lang: {unused:#?}"
    );
}
