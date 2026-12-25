//! The folders kept by account are all on [`PER_ACCOUNT`].

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use zalo_client::accounts::PER_ACCOUNT;

/// Folders that a constant names and that hold nothing by account: pictures, sealed copies of
/// keys, and `accounts/` of the config folder (handled by name where it is used).
const NOT_BY_ACCOUNT: [&str; 5] = [
    "accounts",
    // Notes of backups being written, by the file's name.
    "backup-parts",
    // The history's name inside a backup, not a folder.
    "message-history",
    "sealed",
    "zalo-icons",
];

fn sources(dir: &Path, into: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = entry.file_name().into_string().unwrap();
        if path.is_dir() {
            if name != "tests" && name != "target" {
                sources(&path, into);
            }
        } else if path.extension().is_some_and(|e| e == "rs") && !name.ends_with("tests.rs") {
            let text = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
            // Without the test module at the end.
            let text = text.split("#[cfg(test)]\nmod ").next().unwrap();
            into.push(text.to_owned());
        }
    }
}

fn literal(text: &str) -> Option<&str> {
    text.trim_start().strip_prefix('"')?.split('"').next()
}

/// The folders the sources make entries by account in: every `const …DIR…: &str`, and every
/// `join("…")` or `join(CONSTANT)` followed by a join of the account's id.
fn folders(files: &[String]) -> BTreeSet<String> {
    // Several stores call theirs `DIR`.
    let mut constants: Vec<(&str, &str)> = Vec::new();
    for text in files {
        for declaration in text.split("const ").skip(1) {
            if let Some((name, rest)) = declaration.split_once(": &str =")
                && !name.contains(char::is_whitespace)
                && let Some(value) = literal(rest)
            {
                constants.push((name, value));
            }
        }
    }
    let mut found: BTreeSet<String> = constants
        .iter()
        .filter(|(name, _)| name.split('_').any(|word| word == "DIR"))
        .map(|(_, value)| (*value).to_owned())
        .collect();
    for text in files {
        let dense: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let by_account = [".join(format!(\"{uid}", ".join(uid)"];
        for marker in by_account {
            let mut at = 0;
            while let Some(i) = dense[at..].find(marker) {
                let before = &dense[..at + i];
                at += i + marker.len();
                let Some(argument) = before
                    .strip_suffix(')')
                    .and_then(|b| b.rsplit_once("join("))
                    .map(|(_, argument)| argument)
                else {
                    continue;
                };
                // A constant's value is in the set already when its name says `DIR`; any
                // other constant is looked up.
                let name = argument.rsplit("::").next().unwrap_or(argument);
                match literal(argument) {
                    Some(value) => {
                        found.insert(value.to_owned());
                    }
                    None => found.extend(
                        constants
                            .iter()
                            .filter(|(constant, _)| *constant == name)
                            .map(|(_, value)| (*value).to_owned()),
                    ),
                }
            }
        }
    }
    found
}

/// A store that adds a folder of an account's files must put it on the list, or signing out and
/// "remove other accounts' data" leave it on disk.
#[test]
fn every_folder_kept_by_account_is_on_the_list() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in [
        "crates/zalo-client/src",
        "crates/zalo-backup/src",
        "crates/zalor-backend/src",
        "crates/zalor-ui/src",
        "apps/zalor/src",
        "apps/zalor-cli/src",
        "apps/zalor-android/src",
    ] {
        sources(&root.join(dir), &mut files);
    }
    let found = folders(&files);
    // The scan sees both ways of naming a folder.
    for name in ["outbox", "list-cache", "history"] {
        assert!(found.contains(name), "{name} not seen: {found:?}");
    }
    let missing: Vec<&String> = found
        .iter()
        .filter(|name| !NOT_BY_ACCOUNT.contains(&name.as_str()))
        .filter(|name| !PER_ACCOUNT.iter().any(|d| d.name == **name))
        .collect();
    assert!(missing.is_empty(), "not on PER_ACCOUNT: {missing:?}");
}

/// The backup takes what the list says it does.
#[test]
fn the_backup_takes_the_listed_folders() {
    let listed: BTreeSet<String> = PER_ACCOUNT
        .iter()
        .filter(|d| d.backup)
        .map(|d| format!("{}/me.json", d.name))
        .collect();
    let taken = crate::backup::archive::account_files("me");
    assert_eq!(listed, taken.into_iter().collect());
}
