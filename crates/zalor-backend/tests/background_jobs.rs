//! A new background job cannot be forgotten: every file that starts threads or tasks, or is
//! called by the platform, has its row in `docs/background.md`, with their number.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const MARKS: [&str; 10] = [
    "thread::spawn(",
    "thread::Builder",
    "tokio::spawn(",
    "task::spawn(",
    "spawn_blocking(",
    "spawn_local(",
    "scope.spawn(",
    "s.spawn(",
    "spawn_tracked(",
    "extern \"system\" fn Java_",
];

fn jobs(root: &Path, dir: &Path, into: &mut BTreeMap<String, usize>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = entry.file_name().into_string().unwrap();
        if path.is_dir() {
            if !["target", "tests", "benches", "examples"].contains(&name.as_str()) {
                jobs(root, &path, into);
            }
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs")
            || name.ends_with("tests.rs")
            || name == "testing.rs"
        {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let count = text
            .split("#[cfg(test)]\nmod ")
            .next()
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .filter(|line| MARKS.iter().any(|mark| line.contains(mark)))
            .count();
        if count > 0 {
            let file = path.strip_prefix(root).unwrap().components();
            let file: Vec<_> = file.map(|c| c.as_os_str().to_string_lossy()).collect();
            into.insert(file.join("/"), count);
        }
    }
}

#[test]
fn every_background_job_has_its_row() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = BTreeMap::new();
    for dir in ["apps", "crates"] {
        jobs(&root, &root.join(dir), &mut found);
    }
    let table = fs::read_to_string(root.join("docs/background.md")).unwrap();
    let listed: BTreeMap<String, usize> = table
        .lines()
        .filter_map(|line| {
            let mut cells = line.strip_prefix("| `")?.split(" | ");
            let file = cells.next()?.strip_suffix('`')?;
            Some((file.to_owned(), cells.next()?.parse().ok()?))
        })
        .collect();
    let wrong: Vec<String> = found
        .iter()
        .filter(|(file, count)| listed.get(*file) != Some(count))
        .map(|(file, count)| format!("{file}: {count}"))
        .chain(
            listed
                .keys()
                .filter(|file| !found.contains_key(*file))
                .map(|file| format!("{file}: none")),
        )
        .collect();
    assert!(wrong.is_empty(), "update docs/background.md: {wrong:#?}");
}
