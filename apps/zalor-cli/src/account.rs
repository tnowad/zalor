//! `zalor whoami` and `zalor logout`: local session store only.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use zalo_client::session::default_store;
use zalo_client::sync2::{HistoryStore, SyncIdentity};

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
    if let Ok(path) = zalo_client::realtime::FileQueueStore::default_path() {
        zalo_client::realtime::FileQueueStore::remove(&path)
            .context("removing the realtime queue cursors")?;
    }
    // The sync identity key and the history synced from the phone (`zalor sync`).
    if let Ok(path) = SyncIdentity::default_path() {
        SyncIdentity::remove(&path).context("removing the sync identity key")?;
    }
    if let Some(uid) = &uid
        && let Ok(history) = HistoryStore::at_default_path(uid)
    {
        history.clear().context("removing the synced history")?;
    }
    if had {
        println!(
            "Stored session, sync key and synced history removed. The server-side session is \
             not revoked."
        );
    } else {
        println!("No stored session.");
    }
    Ok(())
}

fn now_ms() -> u64 {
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
    use super::format_age;

    #[test]
    fn ages() {
        assert_eq!(format_age(999), "0s");
        assert_eq!(format_age(42_000), "42s");
        assert_eq!(format_age(7 * 60_000 + 12_000), "7m 12s");
        assert_eq!(format_age(2 * 3_600_000 + 5 * 60_000), "2h 5m");
        assert_eq!(format_age(3 * 86_400_000 + 4 * 3_600_000 + 1), "3d 4h");
    }
}
