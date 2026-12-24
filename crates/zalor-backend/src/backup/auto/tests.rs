use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use zalor_ui::auto_backup::{AutoBackup as _, Every};

use super::*;

#[derive(Default)]
struct TestHost {
    fs: FsHost,
    metered: AtomicBool,
    failures: AtomicUsize,
    corrupt: AtomicBool,
}

impl Host for Arc<TestHost> {
    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        self.fs.list(folder)
    }
    fn read(&self, folder: &str, name: &str) -> io::Result<Vec<u8>> {
        let mut bytes = self.fs.read(folder, name)?;
        if self.corrupt.load(Ordering::SeqCst)
            && let Some(last) = bytes.last_mut()
        {
            *last ^= 1;
        }
        Ok(bytes)
    }
    fn write(&self, folder: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.fs.write(folder, name, bytes)
    }
    fn remove(&self, folder: &str, name: &str) -> io::Result<()> {
        self.fs.remove(folder, name)
    }
    fn unmetered_wifi(&self) -> Option<bool> {
        Some(!self.metered.load(Ordering::SeqCst))
    }
    fn failed(&self) {
        self.failures.fetch_add(1, Ordering::SeqCst);
    }
}

struct Rig {
    root: PathBuf,
    folder: PathBuf,
    host: Arc<TestHost>,
    account: Arc<Mutex<Option<String>>>,
    backups: AutoBackup,
    /// What restores gave the app.
    restored: Arc<Mutex<Drafts>>,
}

/// The drafts file of one chat.
fn drafts_file() -> Vec<u8> {
    let draft = StoredDraft {
        text: zalor_model::RichText::plain("my draft"),
        quote: None,
        time: zalor_model::Timestamp(7),
    };
    serde_json::to_vec(&Drafts::from([("u:1".to_owned(), draft)])).unwrap()
}

impl Rig {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("zalor-auto-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let data = root.join("data");
        let folder = root.join("out");
        fs::create_dir_all(data.join("drafts")).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(data.join("drafts/42.json"), drafts_file()).unwrap();
        let host = Arc::new(TestHost::default());
        let account = Arc::new(Mutex::new(Some("42".to_owned())));
        let signed_in = Arc::clone(&account);
        let restored = Arc::new(Mutex::new(Drafts::new()));
        let given = Arc::clone(&restored);
        let app = App {
            account: Box::new(move || signed_in.lock().unwrap().clone()),
            restore: Box::new(move |_, _, drafts| given.lock().unwrap().extend(drafts)),
            wake: Box::new(|| {}),
        };
        let dirs = Dirs {
            data: Some(data),
            config: None,
        };
        let backups = AutoBackup::new(dirs, Arc::new(Arc::clone(&host)), app);
        backups.follow_account();
        Self {
            root,
            folder,
            host,
            account,
            backups,
            restored,
        }
    }

    /// Waits for the job and the saves that run on their own threads.
    fn settle(&self, ready: impl Fn(&View) -> bool) -> View {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let view = self.backups.view().unwrap();
            if !view.busy && ready(&view) {
                return view;
            }
            assert!(Instant::now() < end, "the job did not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn set_up(&self, keep: u8) {
        self.backups.request(Request::Folder {
            path: self.folder.to_str().unwrap().to_owned(),
            name: "out".into(),
        });
        self.backups
            .request(Request::Passphrase(Password("correct horse".into())));
        self.settle(|v| v.has_passphrase);
        self.backups.request(Request::Schedule(Schedule {
            enabled: true,
            keep,
            ..Schedule::default()
        }));
    }

    fn files(&self) -> Vec<String> {
        let mut names = self.host.fs.list(self.folder.to_str().unwrap()).unwrap();
        names.sort();
        names
    }

    fn run(&self, request: Request) -> Outcome {
        let before = self.backups.view().unwrap().last;
        // Two jobs in one millisecond would have the same name.
        std::thread::sleep(Duration::from_millis(2));
        self.backups.request(request);
        self.settle(|v| v.last != before).last.unwrap().0
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn setup(enabled: bool, saved_ms: Option<i64>) -> Setup {
    Setup {
        schedule: Schedule {
            enabled,
            every: Every::Week,
            ..Schedule::default()
        },
        folder: Some("f".into()),
        salt: STANDARD.encode([1; 16]),
        key: STANDARD.encode([2; 32]),
        saved_ms,
        ..Setup::default()
    }
}

#[test]
fn a_backup_is_due_by_its_interval_and_retried_after_a_failure() {
    let week = Every::Week.millis();
    let now = 100 * week;
    assert!(!setup(false, None).due(now));
    assert!(setup(true, None).due(now));
    assert!(!setup(true, Some(now - week + 1)).due(now));
    assert!(setup(true, Some(now - week)).due(now));
    // A clock set back.
    assert!(setup(true, Some(now + 1)).due(now));
    let mut failed = setup(true, None);
    failed.last = Some((Outcome::Folder, now - 1));
    assert!(!failed.due(now));
    failed.last = Some((Outcome::Folder, now - RETRY_MS));
    assert!(failed.due(now));
    let mut no_key = setup(true, None);
    no_key.key.clear();
    assert!(!no_key.due(now));
}

#[test]
fn only_this_accounts_backups_are_counted() {
    let mine = name_prefix("42");
    let theirs = name_prefix("43");
    assert_ne!(mine, theirs);
    assert!(!mine.contains("42-"));
    let names = vec![
        format!("{mine}20250101-000000000.zalorbak"),
        format!("{theirs}20260101-000000000.zalorbak"),
        "zalor-20260101.zalorbak".into(),
        format!("{mine}20260101-000000000.zalorbak"),
        format!("{mine}notes.txt"),
        // Copies a sync tool or the user made.
        format!("{mine}20260101-000000000 (1).zalorbak"),
        format!("{mine}keep-this.zalorbak"),
    ];
    let found = backups_of(names, "42");
    assert_eq!(found.len(), 2);
    assert!(found[0].contains("2026"));
}

#[test]
fn backups_are_checked_pruned_tested_and_sealed() {
    let rig = Rig::new("round");
    fs::write(rig.folder.join("holiday.jpg"), b"mine").unwrap();
    rig.set_up(3);
    for _ in 0..5 {
        assert_eq!(rig.run(Request::Now), Outcome::Saved);
    }
    let files = rig.files();
    assert_eq!(
        files.len(),
        4,
        "three backups and the user's file: {files:?}"
    );
    assert!(files.contains(&"holiday.jpg".to_owned()));
    let newest = fs::read(rig.folder.join(&files[2])).unwrap();
    assert!(archive::is_sealed(&newest));
    assert!(!newest.windows(8).any(|w| w == b"my draft"));
    let wrong = Request::Test(Password("wrong horse".into()));
    assert_eq!(rig.run(wrong), Outcome::WrongPassphrase);
    let right = || Password("correct horse".into());
    assert_eq!(rig.run(Request::Test(right())), Outcome::Tested);
    let drafts = rig.root.join("data/drafts/42.json");
    fs::write(&drafts, b"newer").unwrap();
    assert_eq!(rig.run(Request::Restore(right())), Outcome::Restored);
    // Given to the running app, which keeps what it has; the file is its own to write.
    assert_eq!(fs::read(&drafts).unwrap(), b"newer");
    assert_eq!(
        rig.restored.lock().unwrap()["u:1"].text.text,
        "my draft".to_owned()
    );
    // The passphrase is not kept.
    let kept = fs::read_to_string(rig.root.join("data/auto-backup/42.json")).unwrap();
    assert!(!kept.contains("correct horse"));
}

#[test]
fn a_backup_that_does_not_read_back_is_removed() {
    let rig = Rig::new("corrupt");
    rig.set_up(3);
    rig.host.corrupt.store(true, Ordering::SeqCst);
    assert_eq!(rig.run(Request::Now), Outcome::Verify);
    assert!(rig.files().is_empty());
}

#[test]
fn a_due_backup_waits_for_its_conditions_and_reports_a_failure_once() {
    let rig = Rig::new("conditions");
    rig.set_up(3);
    rig.host.metered.store(true, Ordering::SeqCst);
    let now = chrono::Utc::now().timestamp_millis();
    rig.backups.check(now);
    assert_eq!(rig.backups.view().unwrap().waiting, Some(Waiting::Wifi));
    assert!(rig.files().is_empty());
    rig.host.metered.store(false, Ordering::SeqCst);
    fs::remove_dir_all(&rig.folder).unwrap();
    rig.backups.check(now);
    rig.settle(|v| v.last.is_some());
    rig.backups.check(now + 2 * RETRY_MS);
    rig.settle(|_| true);
    assert_eq!(rig.host.failures.load(Ordering::SeqCst), 1);
    assert!(!rig.folder.exists());
}

#[test]
fn nothing_is_shown_or_written_after_a_sign_out() {
    let rig = Rig::new("signout");
    rig.set_up(3);
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let setup = rig.root.join("data/auto-backup/42.json");
    fs::remove_file(&setup).unwrap();
    *rig.account.lock().unwrap() = None;
    // Before the thread has seen it.
    rig.backups.request(Request::Schedule(Schedule::default()));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!setup.exists());
    rig.backups.follow_account();
    assert!(rig.backups.view().is_none());
}

#[test]
fn the_new_backup_stays_when_older_names_sort_after_it() {
    let rig = Rig::new("clock");
    rig.set_up(3);
    let future: Vec<String> = (1..=3)
        .map(|day| format!("{}2999010{day}-000000000.zalorbak", name_prefix("42")))
        .collect();
    for name in &future {
        fs::write(rig.folder.join(name), b"from a clock that was wrong").unwrap();
    }
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let files = rig.files();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(files.iter().any(|f| !future.contains(f)), "{files:?}");
}
