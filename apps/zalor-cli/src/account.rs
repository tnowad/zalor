//! `zalor whoami` and `zalor logout`: local session store only.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use zalo_client::realtime::FileQueueStore;
use zalo_client::session::{data_dir, default_store, note_signed_out};
use zalo_client::sync2::{HistoryStore, IDENTITY_FILE, SyncIdentity};

pub fn whoami() -> anyhow::Result<()> {
    let store = default_store().context("opening the session store")?;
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

pub fn logout() -> anyhow::Result<()> {
    let store = default_store().context("opening the session store")?;
    let uid = store.load().ok().flatten().map(|s| s.uid);
    let had = uid.is_some();
    store.clear().context("clearing the session")?;
    remove_account_files(&data_dir()?, uid.as_deref())?;
    if had {
        println!(
            "Stored session, queue cursors, sync key and synced history removed. The server-side \
             session is not revoked. The desktop app removes the account's other files: at once \
             if it runs, else when it next starts."
        );
    } else {
        println!("No stored session.");
    }
    Ok(())
}

/// What the CLI itself writes for account `uid` below the data directory `root`, and a note
/// for the app, whose own sign-out code removes the rest. Other accounts keep their files.
fn remove_account_files(root: &Path, uid: Option<&str>) -> anyhow::Result<()> {
    if let Some(uid) = uid {
        zalo_client::accounts::remember_accounts(root, [uid]).context("noting the account")?;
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
    if SyncIdentity::owner(&key).is_none_or(|owner| Some(owner.as_str()) == uid) {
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
        remove_account_files(&dir, Some("100")).unwrap();
        assert!(dir.join("diagnostics/welcome-seen").exists());
        for file in theirs {
            assert!(dir.join(file).exists(), "{file}");
        }
        for file in mine {
            assert!(!dir.join(file).exists(), "{file}");
        }
        assert!(dir.join("signed-out/100").exists());
        // Nobody signed in: nothing that names an account goes.
        remove_account_files(&dir, None).unwrap();
        assert!(dir.join("queues/222.json").exists() && dir.join("sync2.json").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
