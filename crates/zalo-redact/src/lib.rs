//! Keeps message text (decrypted end-to-end chats included), names, phone numbers, tokens,
//! cookies, keys, passwords and the hidden-chat PIN hash out of logs, errors and panics.
//!
//! - [`redacted_debug!`]: a `Debug` that shows only what it is told to, for every type that
//!   carries such data. New fields are hidden until listed; a new variant does not compile
//!   until listed.
//! - [`scrub`]: for text made elsewhere (serde and panic messages quote the value they choked
//!   on).
//! - [`install_panic_hook`]: panic messages go through [`scrub`].
//! - [`QUIET_TARGETS`]: libraries whose debug logs carry payloads or cookies.

pub mod report;

/// Implements `Debug` without printing contents.
///
/// An enum prints the variant's name; a variant behind a `#[cfg]` repeats it here. A variant listed in `nested` (a one-field tuple variant
/// whose field has a redacted `Debug` of its own) also prints that field.
///
/// A struct prints only the listed fields, which must be harmless (ids, counts, flags).
///
/// ```
/// struct Note { id: u32, text: String }
/// zalo_redact::redacted_debug!(struct Note { id });
/// let note = Note { id: 7, text: "private".into() };
/// assert_eq!(format!("{note:?}"), "Note { id: 7, .. }");
///
/// enum Body { Text(String), Gone }
/// zalo_redact::redacted_debug!(enum Body { Text, Gone });
/// assert_eq!(format!("{:?}", Body::Text("private".into())), "Text");
/// ```
#[macro_export]
macro_rules! redacted_debug {
    (enum $ty:ident $(<$lt:lifetime>)? { $($(#[$attr:meta])* $variant:ident),* $(,)? } $(,)? $(nested { $($nested:ident),* $(,)? })?) => {
        impl $(<$lt>)? ::core::fmt::Debug for $ty $(<$lt>)? {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                match self {
                    $($(#[$attr])* Self::$variant { .. } => f.write_str(stringify!($variant)),)*
                    $($(Self::$nested(inner) => f.debug_tuple(stringify!($nested)).field(inner).finish(),)*)?
                }
            }
        }
    };
    (struct $ty:ident $(<$lt:lifetime>)? { $($field:ident),* $(,)? }) => {
        impl $(<$lt>)? ::core::fmt::Debug for $ty $(<$lt>)? {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.debug_struct(stringify!($ty))
                    $(.field(stringify!($field), &self.$field))*
                    .finish_non_exhaustive()
            }
        }
    };
}

/// A file of zalor's for a log line: its folder and name, without the folders above (the home
/// folder has the user's name) and with long numbers (account ids) masked.
pub fn file_label(path: &std::path::Path) -> String {
    let mut parts: Vec<_> = path
        .components()
        .rev()
        .take(2)
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    parts.reverse();
    let mut out = String::new();
    let mut digits = String::new();
    for c in parts.join("/").chars().chain(['\0']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        out.push_str(if digits.len() >= 6 { "#" } else { &digits });
        digits.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

/// Log targets to keep at `warn` unless `RUST_LOG` names them: at `debug` or `trace` they print
/// frames, headers, cookies or bus messages (notification text, keyring secrets).
pub const QUIET_TARGETS: &[&str] = &[
    "cookie_store",
    "h2",
    "hyper",
    "hyper_util",
    "keyring",
    "notify_rust",
    "reqwest",
    "secret_service",
    "tokio_tungstenite",
    "tracing",
    "tungstenite",
    "zbus",
];

/// `text` with everything between double quotes or backticks replaced by `..`.
///
/// ```
/// let e = r#"invalid type: string "hi Lan", expected u64 at line 1 column 9"#;
/// assert_eq!(zalo_redact::scrub(e), r#"invalid type: string "..", expected u64 at line 1 column 9"#);
/// ```
pub fn scrub(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(c);
        if c != '"' && c != '`' {
            continue;
        }
        out.push_str("..");
        while let Some(inner) = chars.next() {
            if inner == '\\' {
                chars.next();
            } else if inner == c {
                out.push(c);
                break;
            }
        }
    }
    out
}

thread_local! {
    static CATCHING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// [`std::panic::catch_unwind`] that says so: a panic hook can tell from [`is_catching`] that
/// the panic it sees does not end anything.
pub fn catching<R>(f: impl FnOnce() -> R + std::panic::UnwindSafe) -> std::thread::Result<R> {
    CATCHING.set(CATCHING.get() + 1);
    let result = std::panic::catch_unwind(f);
    CATCHING.set(CATCHING.get() - 1);
    result
}

/// Whether this thread is inside [`catching`].
pub fn is_catching() -> bool {
    CATCHING.get() > 0
}

/// The line a panic prints: where it happened and its scrubbed message.
pub fn panic_line(location: Option<(&str, u32)>, payload: &(dyn std::any::Any + Send)) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .map_or_else(|| "(no message)".to_owned(), scrub);
    match location {
        Some((file, line)) => format!("panicked at {file}:{line}: {message}"),
        None => format!("panicked: {message}"),
    }
}

/// Replaces the default panic hook, which prints the message as it is. A failed string slice,
/// `unwrap` or `assert_eq!` quotes its operands there. `RUST_BACKTRACE` works as before.
pub fn install_panic_hook() {
    install_panic_hook_to(|text| eprintln!("{text}"));
}

/// [`install_panic_hook`] writing through `report`, for a platform that discards stderr
/// (Android).
pub fn install_panic_hook_to(report: fn(&str)) {
    std::panic::set_hook(Box::new(move |info| {
        let location = info.location().map(|l| (l.file(), l.line()));
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("<unnamed>");
        report(&format!(
            "thread '{name}' {}",
            panic_line(location, info.payload())
        ));
        let backtrace = std::backtrace::Backtrace::capture();
        if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
            report(&backtrace.to_string());
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_can_tell_a_caught_panic() {
        assert!(!is_catching());
        assert!(catching(is_catching).unwrap());
        assert!(catching(|| panic!("gone")).is_err());
        assert!(!is_catching());
    }

    #[test]
    fn quoted_text_is_scrubbed() {
        assert_eq!(scrub(r#"a "x \" y" b `z` c"#), r#"a ".." b `..` c"#);
        assert_eq!(scrub(r#"cut "off"#), r#"cut ".."#);
        assert_eq!(scrub("can't connect"), "can't connect");
    }

    #[test]
    fn panic_messages_lose_the_text_they_quote() {
        let payload = std::panic::catch_unwind(|| {
            let text = String::from("é secret words");
            text[1..].len()
        })
        .unwrap_err();
        let line = panic_line(Some(("a.rs", 3)), &*payload);
        assert!(line.starts_with("panicked at a.rs:3: "), "{line}");
        assert!(!line.contains("secret"), "{line}");
    }
}

#[cfg(test)]
mod file_label_tests {
    use super::file_label;

    #[test]
    fn a_files_label_has_no_home_folder_and_no_account_id() {
        let path = std::path::Path::new("/home/lan/.local/share/zalor/drafts/123456789012.json");
        assert_eq!(file_label(path), "drafts/#.json");
        assert_eq!(file_label(std::path::Path::new("a/v2.json")), "a/v2.json");
    }
}
