//! The Flatpak asks for what the list in docs/packaging.md says, and nothing else.

const MANIFEST: &str = include_str!("../../../packaging/flatpak/io.github.tnowad.Zalor.yml");
const DOCS: &str = include_str!("../../../docs/packaging.md");

/// The `finish-args`, each with whether a comment stands above it.
fn granted() -> Vec<(&'static str, bool)> {
    let mut commented = false;
    let mut out = Vec::new();
    for line in MANIFEST
        .lines()
        .skip_while(|l| l.trim_end() != "finish-args:")
        .skip(1)
    {
        let line = line.trim();
        if line.starts_with('#') {
            commented = true;
        } else if let Some(arg) = line.strip_prefix("- ") {
            out.push((arg, commented));
            commented = false;
        } else {
            break;
        }
    }
    out
}

/// The permissions in the table of the docs.
fn listed() -> Vec<&'static str> {
    DOCS.lines()
        .filter_map(|l| l.strip_prefix("| `--")?.split_once('`'))
        .map(|(arg, _)| arg)
        .collect()
}

#[test]
fn the_manifest_grants_what_the_list_says() {
    let mut granted: Vec<&str> = granted()
        .iter()
        .map(|(arg, _)| arg.strip_prefix("--").unwrap_or(arg))
        .collect();
    let mut listed = listed();
    assert!(granted.len() > 5, "{granted:?}");
    granted.sort_unstable();
    listed.sort_unstable();
    assert_eq!(granted, listed);
}

#[test]
fn every_permission_has_its_reason() {
    for (arg, commented) in granted() {
        assert!(commented, "{arg} has no comment above it");
    }
}

#[test]
fn the_wide_ones_stay_out() {
    for (arg, _) in granted() {
        for wide in [
            "--device=all",
            "--filesystem=home",
            "--filesystem=host",
            "--socket=session-bus",
            "--socket=system-bus",
        ] {
            assert!(!arg.starts_with(wide), "{arg}");
        }
    }
}
