//! The report: one text file, readable from top to bottom. It is put together from fixed
//! words, numbers that count things, and the reduced log ([`super::ring`]). No name, id,
//! address, file name or text of a message goes in, and nothing sends it anywhere.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Mutex;

use zalo_redact::report::{Codes, mask_note};
use zalor_model::{ConnectionState, Session, State, SyncPhase};

use super::checks::Check;
use super::{crash, live, lock, now_secs, read, ring, save, stamp};

pub(super) const LAST_SYNC: &str = "last-sync";
/// The copy handed to Android's export.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SAVED: &str = "zalor-report.txt";
const LOG_LINES: usize = 400;

/// When the connection was last up, and the sync phase last seen.
static SEEN: Mutex<(Option<i64>, Option<SyncPhase>, bool)> = Mutex::new((None, None, false));

/// Forgets what was noted, at sign-out.
pub(super) fn forget() {
    *lock(&SEEN) = (None, None, false);
}

/// Notes the connection and the end of a sync. Cheap: called every frame.
pub(crate) fn observe(state: &State) {
    let online = state.connection() == ConnectionState::Online;
    let phase = state.sync_status().map(|s| s.phase);
    let mut seen = lock(&SEEN);
    let (was_online, was_phase) = (seen.2, seen.1);
    if online != was_online {
        seen.2 = online;
        if online {
            seen.0 = Some(now_secs());
        }
        log::info!(
            "connection {}",
            if online { "online" } else { "not online" }
        );
    }
    if phase != was_phase {
        seen.1 = phase;
        if let Some(phase) = phase.filter(|_| {
            !state
                .sync_status()
                .is_some_and(zalor_model::SyncStatus::is_active)
        }) {
            save(LAST_SYNC, &format!("{} {phase:?}", stamp(now_secs())));
        }
    }
}

fn connection(state: &State) -> String {
    match state.connection() {
        ConnectionState::Offline => "offline".to_owned(),
        ConnectionState::Connecting => "connecting".to_owned(),
        ConnectionState::Online => "online".to_owned(),
        ConnectionState::Reconnecting { attempt, .. } => format!("reconnecting (try {attempt})"),
    }
}

fn session(state: &State) -> &'static str {
    match state.session() {
        Session::SignedOut => "signed out",
        Session::QrLogin(_) => "signing in",
        Session::SignedIn(_) => "signed in",
    }
}

/// The bytes under `dir`. Links are not followed.
pub(crate) fn size_of(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size_of(&e.path()),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

/// The state's facts, taken on the UI thread.
pub(crate) fn facts(state: &State) -> String {
    let seen = *lock(&SEEN);
    let mut out = format!(
        "session: {}\nconnection: {}\n",
        session(state),
        connection(state)
    );
    let _ = writeln!(
        out,
        "last online: {}",
        seen.0.map_or_else(|| "not in this run".to_owned(), stamp)
    );
    let _ = writeln!(
        out,
        "last sync from the phone: {}",
        read(LAST_SYNC).unwrap_or_else(|| "none recorded".to_owned())
    );
    let _ = writeln!(out, "chats loaded: {}", state.conversations().len());
    if let Some(at_rest) = state.at_rest() {
        let words = match at_rest {
            zalor_model::AtRest::Encrypted => "encrypted",
            zalor_model::AtRest::Off => "not encrypted",
            zalor_model::AtRest::ChangingOver => "changing over",
            zalor_model::AtRest::NoStore => "not encrypted: no secret store",
            zalor_model::AtRest::Locked => "new data not encrypted: the key is not available",
        };
        let _ = writeln!(out, "stored on this device: {words}");
    }
    out
}

/// The whole report. Reads files: not for the UI thread's every frame.
pub(crate) fn build(facts: &str, checks: &[Check], storage_bytes: Option<u64>) -> String {
    compose(
        facts,
        checks,
        storage_bytes,
        crash::last().as_deref(),
        &live::Results::load(),
        &ring::tail(LOG_LINES),
    )
}

/// [`build`] from what was read.
pub(crate) fn compose(
    facts: &str,
    checks: &[Check],
    storage_bytes: Option<u64>,
    crash: Option<&str>,
    results: &live::Results,
    lines: &[String],
) -> String {
    let codes = Codes::new();
    let mut out = String::from(
        "zalor diagnostics report\n\
         Read it before you share it. zalor does not send it anywhere.\n\n",
    );
    let _ = writeln!(out, "made: {}", stamp(now_secs()));
    let _ = writeln!(out, "version: {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "system: {}", super::checks::system());
    let _ = writeln!(out, "language: {}", crate::i18n::language().code());
    out.push_str(facts);
    for line in super::vitals::lines() {
        let _ = writeln!(out, "{line}");
    }
    if let Some(bytes) = storage_bytes {
        let _ = writeln!(out, "storage used: {} MiB", bytes.div_ceil(1024 * 1024));
    }
    out.push_str("\n== self-checks ==\n");
    for check in checks {
        let _ = writeln!(out, "{}: {}", check.id.name(), check.status.name());
    }
    out.push_str("\n== last crash ==\n");
    match crash {
        Some(text) => out.push_str(&codes.recode(text)),
        None => out.push_str("none\n"),
    }
    out.push_str("\n== live checks ==\n");
    if results.is_empty() {
        out.push_str("none done\n");
    }
    for (id, result) in results.iter() {
        let _ = write!(
            out,
            "{id}: {}",
            result.outcome.map_or("-", live::Outcome::name)
        );
        if !result.note.trim().is_empty() {
            let _ = write!(out, " ({})", mask_note(&result.note));
        }
        out.push('\n');
    }
    out.push_str("\n== log ==\n");
    for line in lines {
        let _ = writeln!(out, "{}", codes.recode(&stored(line, &codes)));
    }
    out
}

/// `line` as the report may hold it. What [`ring`] wrote is reduced already; a line in another
/// logger's form (the terminal's or the journal's, as builds without the ring wrote), or one with
/// the whole settings in it (`settings saved: Settings {..}`), is reduced here.
fn stored<'a>(line: &'a str, codes: &Codes) -> std::borrow::Cow<'a, str> {
    if line.starts_with(['[', '<']) || line.contains("Settings {") {
        zalo_redact::report::reduce(line, codes).into()
    } else {
        line.into()
    }
}
