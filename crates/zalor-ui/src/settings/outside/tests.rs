use std::fs;
use std::path::{Path, PathBuf};

use super::LIST;
use crate::i18n::{Lang, t, with_lang};

/// Addresses in the code that nothing connects to: XML and plist namespaces.
const NAMES_ONLY: &[&str] = &["schemas.android.com", "www.w3.org", "www.apple.com"];

/// The files that open network connections, and the list's entry for each.
const CONNECTS: &[(&str, &str)] = &[
    ("apps/zalor/src/update/mod.rs", "leaves.update"),
    (
        "crates/zalo-client/src/http/reqwest_transport.rs",
        "leaves.zalo",
    ),
    ("crates/zalo-realtime/src/tungstenite.rs", "leaves.zalo"),
    ("crates/zalor-backend/src/real/call/mod.rs", "leaves.calls"),
    (
        "crates/zalor-backend/src/real/call/route.rs",
        "leaves.calls",
    ),
    ("crates/zalor-backend/src/transfer/mod.rs", "leaves.move"),
    (
        "crates/zalor-backend/src/transfer/receive.rs",
        "leaves.move",
    ),
];

/// How a connection is opened, in Rust and in Java.
const OPENERS: &[&str] = &[
    "reqwest::Client",
    "reqwest::get",
    "ureq::",
    "hyper::Client",
    "connect_async",
    "client_async",
    "TcpStream::connect",
    "UdpSocket::bind",
    "openConnection(",
    "openStream(",
    "loadUrl(",
    "XMLHttpRequest",
    "web_sys::WebSocket",
    "new Socket(",
    "OkHttpClient",
    "new WebView",
    "DownloadManager",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every source file that ships: no test files, no fake backend.
fn shipped() -> Vec<(String, String)> {
    let root = root();
    let mut folders = vec![root.join("apps"), root.join("crates")];
    let mut sources = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("the sources") {
            let path = entry.expect("an entry").path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if path.is_dir() {
                let skipped = ["tests", "ui_tests", "target", "build", "dist", "zalor-fake"];
                if !skipped.contains(&name) && !name.starts_with('.') {
                    folders.push(path);
                }
                continue;
            }
            let a_test = name == "tests.rs" || name == "testing.rs" || name.ends_with("_tests.rs");
            let code_file = ["rs", "java", "kt", "js", "html", "xml"]
                .iter()
                .any(|e| path.extension().is_some_and(|x| x == *e));
            if code_file && !a_test {
                let relative = path.strip_prefix(&root).expect("inside");
                let text = fs::read_to_string(&path).expect("a source file");
                let relative = relative.to_string_lossy().replace('\\', "/");
                sources.push((relative, code(&text)));
            }
        }
    }
    sources
}

/// `text` without comment lines and without the test modules written in the file.
fn code(text: &str) -> String {
    let mut out = String::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        // Not every line that starts with `*`: `*url = "https://..."` is code.
        let block = trimmed == "*" || trimmed.starts_with("* ") || trimmed.starts_with("*/");
        if trimmed.starts_with("//") || block || trimmed.starts_with("<!--") {
            continue;
        }
        let inline = |l: &&str| l.trim_start().contains("mod ") && l.trim_end().ends_with('{');
        if trimmed == "#[cfg(test)]" && lines.peek().is_some_and(inline) {
            // To the brace that closes it, at the same indent.
            let indent = &line[..line.len() - trimmed.len()];
            let end = format!("{indent}}}");
            for inner in lines.by_ref() {
                if inner == end {
                    break;
                }
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The hosts of the addresses written in `code`. A host put together at run time is empty.
fn hosts(code: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for (at, _) in code.match_indices("://") {
        let before = &code[..at];
        if !["http", "https", "ws", "wss"]
            .iter()
            .any(|s| before.ends_with(s))
        {
            continue;
        }
        let rest = &code[at + 3..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || ".-".contains(c)))
            .unwrap_or(rest.len());
        found.push(rest[..end].trim_end_matches('.'));
    }
    found
}

fn listed(host: &str) -> bool {
    LIST.iter()
        .flat_map(|e| e.hosts)
        .any(|known| host == *known || host.strip_suffix(known).is_some_and(|s| s.ends_with('.')))
}

#[test]
fn every_address_in_the_code_is_on_the_list() {
    let mut unlisted = Vec::new();
    let sources = shipped();
    // The walk reaches the apps too.
    let known = "https://api.github.com";
    assert!(sources.iter().any(|(_, code)| code.contains(known)));
    for (path, code) in sources {
        for host in hosts(&code) {
            // One letter or nothing: an example or a template, not an address.
            let real = host.contains('.') && !host.starts_with("127.");
            if real && !listed(host) && !NAMES_ONLY.contains(&host) {
                unlisted.push(format!("{path}: {host}"));
            }
        }
    }
    assert!(
        unlisted.is_empty(),
        "say in Settings > Privacy (settings/outside.rs) what goes there:\n{}",
        unlisted.join("\n")
    );
}

#[test]
fn only_the_known_files_open_connections() {
    let mut found: Vec<String> = shipped()
        .into_iter()
        .filter(|(_, code)| OPENERS.iter().any(|o| code.contains(o)))
        .map(|(path, _)| path)
        .collect();
    found.sort();
    let mut known: Vec<String> = CONNECTS.iter().map(|c| c.0.to_owned()).collect();
    known.sort();
    assert_eq!(
        found, known,
        "a file that opens connections: say in settings/outside.rs what it sends"
    );
    for (_, entry) in CONNECTS {
        assert!(LIST.iter().any(|e| e.title == *entry), "{entry}");
    }
}

/// The crates that bring a network library with them: a new one can connect with addresses
/// the scan above cannot read, put together as they are from parts.
const NETWORK: &[&str] = &["apps/zalor", "crates/zalo-client", "crates/zalo-realtime"];

const LIBRARIES: &[&str] = &[
    "reqwest",
    "ureq",
    "hyper",
    "ehttp",
    "curl",
    "isahc",
    "tokio-tungstenite",
    "tungstenite",
    "gloo-net",
];

/// Whether the manifest has one of [`LIBRARIES`] among what ships.
fn brings_network(manifest: &str) -> bool {
    let mut ships = false;
    manifest.lines().any(|line| {
        if let Some(table) = line.strip_prefix('[') {
            ships = table.contains("dependencies") && !table.contains("dev-dependencies");
            // `[dependencies.name]`
            let name = table.trim_end_matches(']').rsplit('.').next();
            return ships && name.is_some_and(|n| LIBRARIES.contains(&n));
        }
        let name = line.split(['=', '.', ' ']).next().unwrap_or_default();
        ships && LIBRARIES.contains(&name)
    })
}

#[test]
fn only_the_known_crates_bring_a_network_library() {
    let root = root();
    let mut found = Vec::new();
    for parent in ["apps", "crates"] {
        for entry in fs::read_dir(root.join(parent)).expect("the sources") {
            let folder = entry.expect("an entry");
            let manifest = fs::read_to_string(folder.path().join("Cargo.toml"));
            if manifest.is_ok_and(|m| brings_network(&m)) {
                found.push(format!("{parent}/{}", folder.file_name().to_string_lossy()));
            }
        }
    }
    found.sort();
    assert_eq!(
        found, NETWORK,
        "a crate that can open connections: say in settings/outside.rs what it sends"
    );
    assert!(brings_network("[dependencies.ureq]\nversion = \"3\"\n"));
    assert!(!brings_network("[dev-dependencies]\nreqwest = \"0.12\"\n"));
}

#[test]
fn every_entry_has_its_words() {
    for lang in Lang::ALL {
        with_lang(lang, || {
            for entry in LIST {
                assert_ne!(t(entry.title), entry.title, "{lang:?}");
                assert_ne!(t(entry.body), entry.body, "{lang:?}");
            }
        });
    }
}

#[test]
fn the_scan_sees_what_it_should() {
    let text = "// https://comment.example\nlet a = \"wss://ws.evil.example/x\";\n\
                #[cfg(test)]\nmod tests {\n    let b = \"https://test.example\";\n}\n";
    assert_eq!(hosts(&code(text)), ["ws.evil.example"]);
    assert!(listed("chat.zalo.me") && listed("zalo.me") && !listed("evilzalo.me"));
}

#[test]
fn pictures_from_other_sites_lead_to_their_switch() {
    let entry = LIST
        .iter()
        .find(|e| e.title == "leaves.pictures")
        .expect("listed");
    assert_eq!(
        entry.setting.map(|(label, _)| label),
        Some("settings.foreign_pictures")
    );
}
