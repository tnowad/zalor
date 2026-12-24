//! A panic that is caught must be caught with `zalo_redact::catching`: the crash record would
//! otherwise take it for one that ended the app, and offer it at the next start.

use std::path::Path;

/// The line numbers of `source` that catch a panic without saying so, test modules aside.
fn bare(source: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut test_end: Option<String> = None;
    let mut cfg_test = false;
    for (number, line) in source.lines().enumerate() {
        if let Some(end) = &test_end {
            if line == end {
                test_end = None;
            }
            continue;
        }
        let code = line.trim_start();
        let indent = &line[..line.len() - code.len()];
        if code.starts_with("#[cfg(test)]") {
            cfg_test = true;
            continue;
        }
        if cfg_test && !code.starts_with("#[") {
            cfg_test = false;
            // Only an inline module is skipped: its closing brace is at the same indentation.
            if code.contains("mod ") && code.ends_with('{') {
                test_end = Some(format!("{indent}}}"));
                continue;
            }
        }
        let code = code.split("//").next().unwrap_or_default();
        if code.contains("catch_unwind") {
            found.push(number + 1);
        }
    }
    found
}

fn walk(dir: &Path, found: &mut Vec<String>, files: &mut usize) {
    for entry in std::fs::read_dir(dir).expect("a readable source folder") {
        let path = entry.expect("a readable entry").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if path.is_dir() {
            if !["target", "tests", "ui_tests", "ui_guard_tests"].contains(&name) {
                walk(&path, found, files);
            }
        } else if path.extension().is_some_and(|e| e == "rs")
            && name != "tests.rs"
            && !name.ends_with("_tests.rs")
            // Where `catching` itself is.
            && !path.ends_with("zalo-redact/src/lib.rs")
        {
            *files += 1;
            let source = std::fs::read_to_string(&path).expect("a readable source file");
            for line in bare(&source) {
                found.push(format!("{}:{line}", path.display()));
            }
        }
    }
}

#[test]
fn every_caught_panic_is_caught_as_one() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (mut found, mut files) = (Vec::new(), 0);
    for part in ["crates", "apps"] {
        walk(&root.join(part), &mut found, &mut files);
    }
    assert!(files > 300, "only {files} source files were read");
    assert!(found.is_empty(), "use zalo_redact::catching: {found:#?}");
}

#[test]
fn the_search_sees_code_and_passes_over_tests_and_comments() {
    let source = "use std::panic::catch_unwind;\n\
                  // catch_unwind in words\n\
                  #[cfg(test)]\n\
                  mod tests {\n    \
                      fn f() { std::panic::catch_unwind(|| ()); }\n\
                  }\n\
                  fn g() { std::panic::catch_unwind(|| ()); }\n";
    assert_eq!(bare(source), [1, 7]);
}
