//! What may go into a diagnostics report or the log kept on disk.
//!
//! Free text cannot be cleaned reliably: a name looks like any other word. So nothing is
//! cleaned here. A message that is not a literal of the source is *withheld*, and only things
//! from closed lists are read out of it: fixed error words, short numbers that follow a fixed
//! key, and a salted short code in place of each long number (to tell "the same chat again").

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

/// The folder of the diagnostics files, below the app's data folder.
pub const FOLDER: &str = "diagnostics";

/// The files there that sign-out removes, by whoever signs out. The others hold only marks
/// that say nothing about an account (the welcome was seen, and the like).
pub const ACCOUNT_FILES: &[&str] = &[
    "log.txt",
    "log.old.txt",
    "crash.txt",
    "last-crash.txt",
    "crash-offer",
    "live-checks.json",
    "last-sync",
    "zalor-report.txt",
];

/// Words that say what went wrong and identify nobody. Matched whole, in any case.
const WORDS: &[&str] = &[
    "aborted",
    "broken pipe",
    "busy",
    "certificate",
    "closed",
    "connection",
    "corrupt",
    "decrypt",
    "denied",
    "disconnected",
    "dns",
    "expired",
    "failed",
    "forbidden",
    "full",
    "invalid",
    "keyring",
    "keystore",
    "locked",
    "no space",
    "not found",
    "offline",
    "panicked",
    "permission",
    "read-only",
    "reconnect",
    "refused",
    "reset",
    "timed out",
    "timeout",
    "tls",
    "unauthorized",
    "unreachable",
    "unsupported",
];

/// Keys after which a number is a code, and how many digits it may have.
const CODES: &[(&str, usize)] = &[
    ("os error", 4),
    ("error_code", 5),
    ("error code", 5),
    ("status", 3),
    ("http", 3),
    ("cmd", 4),
    ("code", 3),
];

/// From this many digits on, a number is taken to identify someone or something.
const ID_DIGITS: usize = 6;

/// Salted short codes: the same input gives the same code only with the same salt.
#[derive(Default)]
pub struct Codes(RandomState);

impl Codes {
    pub fn new() -> Self {
        Self::default()
    }

    /// Four hex digits after a `#`.
    pub fn code(&self, value: &str) -> String {
        format!("#{:04x}", self.0.hash_one(value) & 0xffff)
    }

    /// Replaces every `#xxxx` code of `line` by this salt's code for it.
    pub fn recode(&self, line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut rest = line;
        while let Some(at) = rest.find('#') {
            out.push_str(&rest[..at]);
            let code = rest.get(at..at + 5);
            if let Some(code) = code.filter(|c| c[1..].bytes().all(|b| b.is_ascii_hexdigit())) {
                out.push_str(&self.code(code));
                rest = &rest[at + 5..];
            } else {
                out.push('#');
                rest = &rest[at + 1..];
            }
        }
        out.push_str(rest);
        out
    }
}

/// The reduced form of a log or panic message that was built from values. It holds nothing
/// of `message` but what the lists above name.
pub fn reduce(message: &str, codes: &Codes) -> String {
    let lower = message.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let whole = |at: usize, len: usize| {
        let edge = |b: Option<&u8>| b.is_none_or(|b| !b.is_ascii_alphanumeric() && *b < 0x80);
        edge(at.checked_sub(1).and_then(|i| bytes.get(i))) && edge(bytes.get(at + len))
    };
    let mut found: Vec<String> = WORDS
        .iter()
        .filter(|w| lower.match_indices(**w).any(|(at, _)| whole(at, w.len())))
        .map(|w| (*w).to_owned())
        .collect();
    for &(key, digits) in CODES {
        for (at, _) in lower.match_indices(key) {
            let edge = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
            let after = lower[at + key.len()..].trim_start_matches([' ', ':', '=', '(', '"']);
            let negative = after.starts_with('-');
            let number = after.strip_prefix('-').unwrap_or(after);
            let n = number.bytes().take_while(u8::is_ascii_digit).count();
            let ends = number[n..]
                .bytes()
                .next()
                .is_none_or(|b| !b.is_ascii_alphanumeric());
            if edge && ends && n > 0 && n <= digits {
                let sign = if negative { "-" } else { "" };
                let item = format!("{key} {sign}{}", &number[..n]);
                // "error code 5" also holds "code 5".
                if !found.iter().any(|f| f.ends_with(&item)) {
                    found.push(item);
                }
            }
        }
    }
    let mut ids: Vec<String> = Vec::new();
    for run in lower.split(|c: char| !c.is_ascii_digit()) {
        if run.len() >= ID_DIGITS && ids.len() < 4 {
            let code = codes.code(run);
            if !ids.contains(&code) {
                ids.push(code);
            }
        }
    }
    found.extend(ids);
    if found.is_empty() {
        "[withheld]".to_owned()
    } else {
        format!("[withheld] {}", found.join(", "))
    }
}

/// A source path without the folders of the machine that built it.
pub fn short_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    for (marker, keep) in [
        ("/registry/src/", 1),
        ("/git/checkouts/", 1),
        ("/rustc/", 1),
    ] {
        if let Some((_, rest)) = path.split_once(marker) {
            return rest.splitn(keep + 1, '/').last().unwrap_or(rest).to_owned();
        }
    }
    for marker in ["crates/", "apps/"] {
        if let Some(at) = path.find(marker) {
            return path[at..].to_owned();
        }
    }
    if path.starts_with('/') || path.contains(':') {
        return path.rsplit('/').next().unwrap_or_default().to_owned();
    }
    path
}

/// A note the user typed for the report. It is theirs to read before sharing; what is surely
/// private (numbers, addresses, links, file names, long tokens) is masked all the same.
pub fn mask_note(note: &str) -> String {
    let private = |word: &str| {
        let digits = word.chars().filter(char::is_ascii_digit).count();
        let file = word
            .rsplit_once('.')
            .is_some_and(|(name, ext)| !name.is_empty() && (2..=5).contains(&ext.len()));
        digits >= 4 || word.chars().count() >= 24 || word.contains(['/', '\\', '@', '=']) || file
    };
    // Digits written apart ("090 123 4567") count together.
    let digits = note.chars().filter(char::is_ascii_digit).count();
    note.split_whitespace()
        .map(|word| {
            let spread = digits >= 6 && word.chars().any(|c| c.is_ascii_digit());
            if private(word) || spread {
                "[..]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of every kind of thing a report must not hold.
    pub const SECRETS: &[&str] = &[
        "Xin chào bạn, hẹn gặp ở quán cũ",
        "Nguyễn Thị Lan",
        "0901234567",
        "090 123 4567",
        "+84901234567",
        "1234567890123456789",
        "g7654321098765432",
        "eyJhbGciOiJIUzI1NiJ9.c2VjcmV0.c2ln",
        "zpw_sek=AbC123dEf456",
        "3f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c",
        "bao-cao-luong.xlsx",
        "/home/lan/Downloads/anh.jpg",
        "https://chat.zalo.me/?token=abc",
        "192.168.1.23",
        "lan@example.com",
    ];

    #[test]
    fn a_reduced_message_holds_no_secret() {
        let codes = Codes::new();
        for secret in SECRETS {
            for message in [
                format!("cannot send {secret}: connection refused (os error 111)"),
                format!("status {secret}, code {secret}, cmd={secret}"),
                (*secret).to_owned(),
            ] {
                let out = reduce(&message, &codes);
                for part in secret.split([' ', '/', '=', '?', '.', '@']) {
                    // Words of the lists, and short numbers after a key, are not secrets.
                    let listed = WORDS.contains(&part) || part.len() < 4;
                    assert!(listed || !out.contains(part), "{secret:?} -> {out}");
                }
            }
        }
    }

    #[test]
    fn what_helps_is_kept() {
        let codes = Codes::new();
        let out = reduce(
            "request to 123456789012 failed: Connection reset by peer (os error 104), code -216",
            &codes,
        );
        for part in ["connection", "failed", "reset", "os error 104", "code -216"] {
            assert!(out.contains(part), "{part}: {out}");
        }
        assert!(out.contains(&codes.code("123456789012")), "{out}");
        // A word inside another is not the word.
        assert_eq!(reduce("Fullerton hotels", &codes), "[withheld]");
    }

    #[test]
    fn codes_differ_between_reports() {
        let line = "chat #00ab and #00ab, #zz";
        let (a, b) = (Codes::new(), Codes::new());
        let out = a.recode(line);
        assert!(out.ends_with(", #zz"), "{out}");
        assert_eq!(a.recode(line), out);
        // Four hex digits: two salts agree by chance once in 65536.
        let many: Vec<String> = (0..8).map(|i| i.to_string()).collect();
        assert!(many.iter().any(|v| a.code(v) != b.code(v)));
    }

    #[test]
    fn source_paths_lose_the_builders_folders() {
        assert_eq!(
            short_path("/home/x/.cargo/registry/src/index-1a/tokio-1.0.0/src/a.rs"),
            "tokio-1.0.0/src/a.rs"
        );
        assert_eq!(
            short_path("/home/x/zalor/crates/zalor-ui/src/a.rs"),
            "crates/zalor-ui/src/a.rs"
        );
        assert_eq!(short_path("/opt/secret/a.rs"), "a.rs");
        assert_eq!(short_path("C:\\Users\\Lan\\a.rs"), "a.rs");
    }

    #[test]
    fn notes_lose_numbers_and_addresses() {
        for secret in SECRETS.iter().filter(|s| !s.starts_with(['X', 'N'])) {
            let out = mask_note(&format!("failed for {secret} twice"));
            assert!(!out.contains(secret), "{out}");
            assert!(out.starts_with("failed for ") && out.ends_with("twice"));
        }
        assert_eq!(
            mask_note("nothing after 2 tries."),
            "nothing after 2 tries."
        );
    }
}
