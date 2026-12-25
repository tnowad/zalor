//! `zalor whoami`, `zalor accounts` and `zalor logout`: local session store only.

use std::path::Path;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use zalo_client::accounts;
use zalo_client::realtime::FileQueueStore;
use zalo_client::roster::Roster;
use zalo_client::session::{
    SessionStore, data_dir, default_store, forget_account, note_signed_out, store_for,
};
use zalo_client::sync2::{HistoryStore, IDENTITY_FILE, SyncIdentity};

/// The account of `--account`.
static SELECTED: OnceLock<String> = OnceLock::new();

pub fn select(uid: Option<String>) {
    if let Some(uid) = uid {
        let _ = SELECTED.set(uid);
    }
}

/// The store of the account the command is for.
pub fn store() -> anyhow::Result<Box<dyn SessionStore>> {
    match SELECTED.get() {
        Some(uid) => store_for(uid),
        None => default_store(),
    }
    .context("opening the session store")
}

pub fn list() -> anyhow::Result<()> {
    let roster = Roster::new(data_dir()?);
    let active = roster.active_uid();
    let others = roster.list();
    if let Some(uid) = &active {
        println!("{uid}  (active)");
    }
    for other in others.iter().filter(|a| Some(&a.uid) != active.as_ref()) {
        println!("{}  {}", other.uid, printable(&other.name));
    }
    if active.is_none() && others.is_empty() {
        println!("Not logged in. Run `zalor login`.");
    }
    Ok(())
}

/// A name from the server, fit for a terminal.
fn printable(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).collect()
}

pub fn whoami() -> anyhow::Result<()> {
    let store = store()?;
    let Some(session) = store.load().context("loading the session")? else {
        println!("Not logged in. Run `zalor login`.");
        return Ok(());
    };
    println!("uid:         {}", session.uid);
    println!(
        "logged in:   {} ago",
        format_age(now_ms().saturating_sub(session.created_at))
    );
    Ok(())
}

pub fn logout(remove: bool) -> anyhow::Result<()> {
    let roster = Roster::new(data_dir()?);
    // Whether this is the account `session.json` holds (or nobody else is).
    let active = SELECTED
        .get()
        .is_none_or(|uid| roster.active_uid().as_ref().is_none_or(|a| a == uid));
    let (uid, had) = if let Some(uid) = SELECTED.get() {
        if roster.active_uid().as_ref() != Some(uid) && !roster.contains(uid) {
            anyhow::bail!("that account is not remembered on this computer");
        }
        forget_account(uid).context("removing the session")?;
        (Some(uid.clone()), true)
    } else {
        let store = default_store().context("opening the session store")?;
        let uid = store.load().ok().flatten().map(|s| s.uid);
        if let Some(uid) = &uid {
            roster.unpark(uid).context("removing the session")?;
        }
        store.clear().context("clearing the session")?;
        let had = uid.is_some();
        (uid, had)
    };
    remove_account_files(&data_dir()?, uid.as_deref(), active)?;
    if !had {
        println!("No stored session.");
        return Ok(());
    }
    println!(
        "Stored session, queue cursors, sync key and synced history removed. The server-side \
         session is not revoked."
    );
    if remove && let Some(uid) = &uid {
        remove_everything(&data_dir()?, uid)?;
        println!(
            "The account's chats, files, imported history, saved bank accounts and settings \
             are removed; its passcode entry goes when the desktop app next starts. \
             Encrypted-chat keys and the files you saved stay."
        );
    } else {
        println!(
            "The desktop app removes its chats and downloaded files: at once if it runs, else \
             when it next starts. Kept: imported history, saved bank accounts, its settings and passcode, and \
             encrypted-chat keys (`logout --remove` deletes all but the keys)."
        );
    }
    Ok(())
}

/// Removes a file or a folder, links not followed.
fn remove_path(path: &Path) -> std::io::Result<()> {
    let removed = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// What "Remove from this device" deletes besides the login.
fn remove_everything(data: &Path, uid: &str) -> anyhow::Result<()> {
    let config = accounts::config_dir();
    for path in accounts::account_files(data, config.as_deref(), uid) {
        remove_path(&path).context("removing the account's files")?;
    }
    // Pictures are kept by address, so whose they are is not known: they are fetched again.
    if let Some(cache) = accounts::cache_dir() {
        for folder in ["media", "resp_cache"] {
            let Ok(entries) = std::fs::read_dir(cache.join(folder)) else {
                continue;
            };
            for file in entries.flatten() {
                if file.file_type().is_ok_and(|t| !t.is_dir()) {
                    remove_path(&file.path()).context("removing the picture cache")?;
                }
            }
        }
    }
    accounts::note_removed(data, uid).context("noting what the app has to forget")?;
    Ok(())
}

/// What the CLI itself writes for account `uid` below the data directory `root`, and a note
/// for the app, whose own sign-out code removes the rest. Other accounts keep their files.
/// `active`: a sync key that names no account is taken to be this one's.
fn remove_account_files(root: &Path, uid: Option<&str>, active: bool) -> anyhow::Result<()> {
    if let Some(uid) = uid {
        accounts::remember_accounts(root, [uid]).context("noting the account")?;
        note_signed_out(root, uid).context("noting what the app has to remove")?;
    }
    if uid.is_some() {
        // The desktop app's log, crash records and reports.
        let diagnostics = root.join(zalo_redact::report::FOLDER);
        for name in zalo_redact::report::ACCOUNT_FILES {
            match std::fs::remove_file(diagnostics.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).context("removing the diagnostics files");
                }
                _ => {}
            }
        }
    }
    FileQueueStore::remove_account(root, uid).context("removing the realtime queue cursors")?;
    // The sync identity key and the history synced from the phone (`zalor sync`).
    let key = root.join(IDENTITY_FILE);
    let owner = SyncIdentity::owner(&key);
    if owner.as_deref().map_or(active, |owner| Some(owner) == uid) {
        SyncIdentity::remove(&key).context("removing the sync identity key")?;
    }
    if let Some(uid) = uid.filter(|uid| zalo_client::session::is_account_id(uid)) {
        HistoryStore::open(HistoryStore::dir_in(root, uid))
            .clear()
            .context("removing the synced history")?;
    }
    Ok(())
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// `3d 4h`, `2h 5m`, `7m 12s`, `40s`.
pub fn format_age(ms: u64) -> String {
    let s = ms / 1000;
    let (d, h, m, sec) = (s / 86_400, s / 3600 % 24, s / 60 % 60, s % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {sec}s")
    } else {
        format!("{sec}s")
    }
}

#[cfg(test)]
mod tests {
    use super::{format_age, remove_account_files};

    #[test]
    fn ages() {
        assert_eq!(format_age(999), "0s");
        assert_eq!(format_age(42_000), "42s");
        assert_eq!(format_age(7 * 60_000 + 12_000), "7m 12s");
        assert_eq!(format_age(2 * 3_600_000 + 5 * 60_000), "2h 5m");
        assert_eq!(format_age(3 * 86_400_000 + 4 * 3_600_000 + 1), "3d 4h");
    }

    #[test]
    fn logout_leaves_other_accounts_files() {
        let dir = std::env::temp_dir().join(format!("zalor-cli-logout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let theirs = ["queues/222.json", "history/222/u_1.json", "sync2.json"];
        let mine = [
            "queues.json",
            "queues/100.json",
            "history/100/u_1.json",
            "diagnostics/log.txt",
            "diagnostics/live-checks.json",
            "diagnostics/last-crash.txt",
        ];
        for file in theirs.iter().chain(&mine) {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                path,
                br#"{"version":1,"uid":"222","identityKey":"","pending":[]}"#,
            )
            .unwrap();
        }
        // A mark that says nothing about an account.
        std::fs::write(dir.join("diagnostics/welcome-seen"), "1").unwrap();
        remove_account_files(&dir, Some("100"), true).unwrap();
        assert!(dir.join("diagnostics/welcome-seen").exists());
        for file in theirs {
            assert!(dir.join(file).exists(), "{file}");
        }
        for file in mine {
            assert!(!dir.join(file).exists(), "{file}");
        }
        assert!(dir.join("signed-out/100").exists());
        // Nobody signed in: nothing that names an account goes.
        remove_account_files(&dir, None, true).unwrap();
        assert!(dir.join("queues/222.json").exists() && dir.join("sync2.json").exists());
        // A key that does not say whose it is stays when another account than the active one
        // is removed.
        std::fs::write(dir.join("sync2.json"), b"{}").unwrap();
        remove_account_files(&dir, Some("100"), false).unwrap();
        assert!(dir.join("sync2.json").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
