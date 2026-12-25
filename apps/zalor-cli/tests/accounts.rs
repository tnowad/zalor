//! `zalor accounts`, `--account`, `logout` and `whoami` over a throwaway home: no network, and
//! neither this user's files nor keyring (the session bus is pointed nowhere).

// The data directory follows `XDG_DATA_HOME` only there.
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::{Command, Output};

use zalo_client::session::{FileSessionStore, SessionStore as _};

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data/zalor/sessions")).unwrap();
        Self(dir)
    }

    fn data(&self, file: &str) -> PathBuf {
        self.0.join("data/zalor").join(file)
    }

    /// Stores a login of `uid` at `file`.
    fn login(&self, file: &str, uid: &str) {
        let session = serde_json::from_value(serde_json::json!({
            "uid": uid, "imei": "i", "zpw_enk": "enk", "cookies": [], "refresh_token": null,
            "hosts": zalo_client::HostMap::new(), "created_at": 0,
        }))
        .unwrap();
        FileSessionStore::new(self.data(file))
            .save(&session)
            .unwrap();
    }

    /// Account 100 active, 222 remembered.
    fn two(name: &str) -> Self {
        let home = Self::new(name);
        home.login("session.json", "100");
        home.login("sessions/222.json", "222");
        home
    }

    fn zalor(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_zalor"))
            .args(args)
            .env_clear()
            .env("HOME", &self.0)
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .output()
            .unwrap()
    }

    fn says(&self, args: &[&str]) -> String {
        let out = self.zalor(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn accounts_are_listed_and_picked_without_changing_the_active_one() {
    let home = Home::two("list");
    let listed = home.says(&["accounts"]);
    assert!(listed.contains("100  (active)"), "{listed}");
    assert!(listed.lines().any(|l| l.trim() == "222"), "{listed}");
    assert!(home.says(&["whoami"]).contains("uid:         100"));
    assert!(
        home.says(&["--account", "222", "whoami"])
            .contains("uid:         222")
    );
    assert!(home.says(&["whoami"]).contains("uid:         100"));
    assert!(!home.zalor(&["--account", "333", "whoami"]).status.success());
    assert!(
        !home
            .zalor(&["--account", "../222", "whoami"])
            .status
            .success()
    );
}

#[test]
fn logging_out_one_account_leaves_the_other() {
    let home = Home::two("logout-other");
    std::fs::write(home.data("sync2.json"), b"{}").unwrap();
    home.says(&["--account", "222", "logout"]);
    assert!(!home.data("sessions/222.json").exists());
    assert!(home.data("signed-out/222").exists());
    assert!(!home.data("signed-out/100").exists());
    // It does not say whose it is: the active account's, as far as can be told.
    assert!(home.data("sync2.json").exists());
    assert!(home.says(&["whoami"]).contains("uid:         100"));

    let home = Home::two("logout-active");
    home.says(&["logout"]);
    assert!(!home.data("session.json").exists());
    assert!(home.data("sessions/222.json").exists());
    assert!(home.says(&["accounts"]).contains("222"));
}

#[test]
fn login_takes_no_account_and_a_dry_run_changes_nothing() {
    let home = Home::two("login");
    let before = std::fs::read(home.data("session.json")).unwrap();
    assert!(!home.zalor(&["--account", "222", "login"]).status.success());
    home.says(&["login", "--add", "--dry-run"]);
    assert_eq!(std::fs::read(home.data("session.json")).unwrap(), before);
    assert!(home.data("sessions/222.json").exists());
}

/// Files the app keeps for account `uid`.
fn app_files(home: &Home, uid: &str) -> Vec<PathBuf> {
    let files = [
        home.data(&format!("imported-history/{uid}.json")),
        home.data(&format!("attachments/{uid}.json")),
        home.data(&format!("chat-cache/{uid}/index")),
        home.data(&format!("media/{uid}/ZaloDownloads/a.pdf")),
        home.data(&format!("e2ee/{uid}.json")),
        home.0.join(format!("config/zalor/accounts/{uid}.json")),
    ];
    for file in &files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"{}").unwrap();
    }
    files.into()
}

#[test]
fn logout_says_what_stays_and_remove_deletes_it() {
    let home = Home::two("remove");
    let kept = app_files(&home, "100");
    let theirs = app_files(&home, "222");
    let said = home.says(&["--account", "222", "logout"]);
    assert!(said.contains("Kept: imported history"), "{said}");
    assert!(theirs.iter().all(|f| f.exists()));

    home.login("sessions/222.json", "222");
    home.says(&["--account", "222", "logout", "--remove"]);
    for file in &theirs {
        // The keys stay.
        let keys = file.parent().unwrap().ends_with("e2ee");
        assert_eq!(file.exists(), keys, "{}", file.display());
    }
    assert!(kept.iter().all(|f| f.exists()));
    assert!(home.data("removed/222").exists());
}
