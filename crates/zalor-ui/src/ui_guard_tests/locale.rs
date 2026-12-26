//! Numbers, sizes, dates and times become text in `locale_fmt`, which knows the language. A
//! screen that formats one on its own fails here.

use std::fmt::Write as _;

use super::sources;

/// What only `locale_fmt` calls.
const OWN_FORMATS: [&str; 5] = [".format(\"", "format_bytes(", "human_size(", ":.1}", ":.2}"];

/// Formats that are not read as a date or a number in the person's language: file names, the
/// values handed to the export and the diagnostic log, PDF drawing commands, developer
/// overlays. The file and how many lines of it.
const DELIBERATE: &[(&str, usize)] = &[
    // The date in a backup file's name.
    ("settings/move_ui.rs", 1),
    ("attach/scan/pdf.rs", 2),
    ("app/frame_stats.rs", 1),
    ("diagnostics/mod.rs", 1),
    ("export_ui/dialog.rs", 2),
    ("settings/settings_ui.rs", 1),
    // SPIKE: the developer readout of the surface host.
    ("host/mod.rs", 1),
    ("host/meter.rs", 2),
];

fn own_formats(code: &str) -> usize {
    // An inline test module ends the file; tests may spell out what they expect.
    // A Windows checkout has "\r\n" endings.
    let code = code.replace("\r\n", "\n");
    let code = code
        .split("#[cfg(test)]\nmod tests {")
        .next()
        .unwrap_or_default();
    code.lines()
        .map(str::trim_start)
        .filter(|line| !line.starts_with("//"))
        .filter(|line| OWN_FORMATS.iter().any(|f| line.contains(f)))
        .count()
}

#[test]
fn numbers_and_dates_are_formatted_in_one_place() {
    let mut wrong = String::new();
    for (name, code) in sources() {
        if name == "locale_fmt.rs" {
            continue;
        }
        let allowed = DELIBERATE
            .iter()
            .find(|(file, _)| *file == name)
            .map_or(0, |(_, n)| *n);
        let found = own_formats(&code);
        if found != allowed {
            let _ = write!(wrong, "\n{name}: {found} (allowed {allowed})");
        }
    }
    assert!(wrong.is_empty(), "use crate::locale_fmt:{wrong}");
}

#[test]
fn a_screen_of_its_own_format_is_found() {
    assert_eq!(
        own_formats("let x = at.format(\"%H\");\n// .format(\"\n"),
        1
    );
    let with_tests = "let x = 1;\n#[cfg(test)]\nmod tests {\nlet y = at.format(\"%H\");\n}\n";
    assert_eq!(own_formats(with_tests), 0);
    assert_eq!(own_formats(&with_tests.replace('\n', "\r\n")), 0);
}
