use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use zalor_ui::auto_backup::{AutoBackup as _, Every};

use zalo_client::session::SecretBackend;
use zalo_client::testing::MemorySecrets;

use super::files::{finished, name_prefix};
use super::*;

#[derive(Default)]
struct TestHost {
    fs: FsHost,
    metered: AtomicBool,
    failures: AtomicUsize,
    worked: Mutex<Vec<Option<Work>>>,
    corrupt: AtomicBool,
    secrets: MemorySecrets,
    /// The system has no secret store.
    no_secrets: AtomicBool,
    /// The folder cannot rename.
    no_rename: AtomicBool,
    /// There is no room for a file.
    full: AtomicBool,
    /// Run when the job asks for the secret store.
    on_secrets: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Run when the job gives a file its name.
    on_rename: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Run when the job writes a file to the folder.
    on_write: Mutex<Option<Box<dyn FnMut() + Send>>>,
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
        if self.full.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        if let Some(run) = self.on_write.lock().unwrap().as_mut() {
            run();
        }
        self.fs.write(folder, name, bytes)
    }
    fn remove(&self, folder: &str, name: &str) -> io::Result<()> {
        self.fs.remove(folder, name)
    }
    fn rename(&self, folder: &str, from: &str, to: &str) -> io::Result<()> {
        if let Some(run) = self.on_rename.lock().unwrap().as_mut() {
            run();
        }
        if self.no_rename.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.fs.rename(folder, from, to)
    }
    fn secrets(&self) -> Option<Arc<dyn SecretBackend>> {
        if let Some(run) = self.on_secrets.lock().unwrap().as_mut() {
            run();
        }
        (!self.no_secrets.load(Ordering::SeqCst)).then(|| Arc::new(self.secrets.clone()) as _)
    }
    fn unmetered_wifi(&self) -> Option<bool> {
        Some(!self.metered.load(Ordering::SeqCst))
    }
    fn failed(&self) {
        self.failures.fetch_add(1, Ordering::SeqCst);
    }
    fn working(&self, work: Option<Work>) {
        self.worked.lock().unwrap().push(work);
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
        images: Vec::new(),
        older: None,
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
            changes: Mutex::new(None),
            account: Box::new(move || signed_in.lock().unwrap().clone()),
            restore: Box::new(move |_, _, drafts, _| given.lock().unwrap().extend(drafts)),
            wake: Box::new(|| {}),
            shown: Box::new(|convs| {
                Some(
                    convs
                        .into_iter()
                        .filter(|c| c.as_str() != "u:secret")
                        .collect(),
                )
            }),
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

    fn set_up(&self) {
        self.backups.request(Request::Folder {
            path: self.folder.to_str().unwrap().to_owned(),
            name: "out".into(),
        });
        self.backups
            .request(Request::Passphrase(Password("correct horse".into())));
        self.settle(|v| v.has_passphrase);
        self.backups.request(Request::Schedule(Schedule {
            enabled: true,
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
        kept: true,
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
    let mut never_set = setup(true, None);
    never_set.salt.clear();
    assert!(!never_set.due(now));
}

#[test]
fn only_this_accounts_whole_backups_are_counted() {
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
        // Interrupted, and one marked as finished where the folder cannot rename.
        format!("{mine}20270101-000000000.zalorbak.part"),
        format!("{mine}20240101-000000000.zalorbak.part"),
        format!("{mine}20240101-000000000.zalorbak.part.ok"),
    ];
    let found: Vec<String> = finished(&names, "42").into_iter().map(|f| f.file).collect();
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(found[0].contains("2026") && found[2].ends_with(".zalorbak.part"));
}

#[test]
fn backups_are_checked_pruned_tested_and_sealed() {
    let rig = Rig::new("round");
    fs::write(rig.folder.join("holiday.jpg"), b"mine").unwrap();
    rig.set_up();
    for _ in 0..3 {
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
    // A test is not announced; what writes or brings back chats is, from start to end.
    let told = std::mem::take(&mut *rig.host.worked.lock().unwrap());
    assert!(told.ends_with(&[None]) && !told.contains(&Some(Work::Restore)));
    let drafts = rig.root.join("data/drafts/42.json");
    fs::write(&drafts, b"newer").unwrap();
    assert_eq!(
        rig.run(Request::Restore(Password("correct horse".into()))),
        Outcome::Restored
    );
    // Given to the running app, which keeps what it has; the file is its own to write.
    assert_eq!(fs::read(&drafts).unwrap(), b"newer");
    assert_eq!(
        rig.restored.lock().unwrap()["u:1"].text.text,
        "my draft".to_owned()
    );
    assert_eq!(
        *rig.host.worked.lock().unwrap(),
        [Some(Work::Restore), None]
    );
    // The passphrase is not kept.
    let kept = fs::read_to_string(rig.root.join("data/auto-backup/42.json")).unwrap();
    assert!(!kept.contains("correct horse"));
}

#[test]
fn a_backup_that_does_not_read_back_is_removed() {
    let rig = Rig::new("corrupt");
    rig.set_up();
    rig.host.corrupt.store(true, Ordering::SeqCst);
    assert_eq!(rig.run(Request::Now), Outcome::Verify);
    assert!(rig.files().is_empty());
}

#[test]
fn a_due_backup_waits_for_its_conditions_and_reports_a_failure_once() {
    let rig = Rig::new("conditions");
    rig.set_up();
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

/// What sign-out does to the files of account 42: marks it as going and removes its setup, under
/// the lock that account files are written under.
fn remove_files(data: &Path) {
    let _files = crate::cache::signing_out(data, "42");
    let _ = fs::remove_file(data.join("auto-backup/42.json"));
}

#[test]
fn nothing_is_shown_or_written_after_a_sign_out() {
    let rig = Rig::new("signout");
    rig.set_up();
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let data = rig.root.join("data");
    let setup = data.join("auto-backup/42.json");
    // In the app's order: the window shows signed out, then the files go.
    *rig.account.lock().unwrap() = None;
    remove_files(&data);
    // Before the thread has seen it.
    rig.backups.request(Request::Schedule(Schedule::default()));
    rig.backups.change("42", 0, |s| s.history_cut = true);
    assert!(!setup.exists());
    rig.backups.follow_account();
    assert!(rig.backups.view().is_none());
}

/// Signs out from inside a hook of the job; `told` is whether the model has heard of it yet.
fn sign_out_hook(rig: &Rig, told: bool) -> Box<dyn FnMut() + Send> {
    let (account, data) = (Arc::clone(&rig.account), rig.root.join("data"));
    let mut done = false;
    Box::new(move || {
        if !std::mem::replace(&mut done, true) {
            if told {
                *account.lock().unwrap() = None;
            }
            remove_files(&data);
        }
    })
}

/// A scheduled backup that a sign-out overtakes, before it collects and while it writes: it
/// leaves no file, brings no setup back, removes no older backup and says nothing.
#[test]
fn a_backup_overtaken_by_a_sign_out_leaves_nothing() {
    for told in [true, false] {
        for while_writing in [false, true] {
            let rig = Rig::new(&format!("overtaken-{told}-{while_writing}"));
            rig.set_up();
            assert_eq!(rig.run(Request::Now), Outcome::Saved);
            let before = rig.files();
            let hook = sign_out_hook(&rig, told);
            if while_writing {
                *rig.host.on_write.lock().unwrap() = Some(hook);
            } else {
                *rig.host.on_secrets.lock().unwrap() = Some(hook);
            }
            let due = chrono::Utc::now().timestamp_millis() + 2 * Every::Month.millis();
            rig.backups.check(due);
            rig.settle(|_| true);
            let case = format!("told {told}, while writing {while_writing}");
            assert_eq!(rig.files(), before, "{case}");
            assert!(
                !rig.root.join("data/auto-backup/42.json").exists(),
                "{case}"
            );
            assert_eq!(rig.host.failures.load(Ordering::SeqCst), 0, "{case}");
        }
    }
}

/// Signed out and in again before the thread has looked: the new sign-in starts from nothing,
/// and a job of the old one writes nothing into it.
#[test]
fn signing_in_again_at_once_starts_fresh() {
    let rig = Rig::new("again");
    rig.set_up();
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let before = rig.files();
    let data = rig.root.join("data");
    let mut hook = sign_out_hook(&rig, false);
    let again = data.clone();
    *rig.host.on_write.lock().unwrap() = Some(Box::new(move || {
        hook();
        crate::cache::signed_in(&again, "42");
    }));
    let due = chrono::Utc::now().timestamp_millis() + 2 * Every::Month.millis();
    rig.backups.check(due);
    rig.settle(|_| true);
    assert_eq!(rig.files(), before);
    assert!(!data.join("auto-backup/42.json").exists());
    assert_eq!(rig.host.failures.load(Ordering::SeqCst), 0);
    // What is still shown of the old one cannot be saved.
    rig.backups.change("42", 0, |s| s.history_cut = true);
    assert!(!data.join("auto-backup/42.json").exists());
    assert!(rig.backups.follow_account());
    let view = rig.backups.view().unwrap();
    assert!(view.folder.is_none() && !view.has_passphrase);
    *rig.host.on_write.lock().unwrap() = None;
    fs::write(data.join("drafts/42.json"), drafts_file()).unwrap();
    rig.set_up();
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
}

/// The next account gets nothing of the one before: not its setup, not its job's results.
#[test]
fn the_next_account_gets_nothing_of_an_overtaken_backup() {
    let rig = Rig::new("next");
    rig.set_up();
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let before = rig.files();
    let mut hook = sign_out_hook(&rig, false);
    let (account, backups) = (Arc::clone(&rig.account), rig.backups.clone());
    *rig.host.on_write.lock().unwrap() = Some(Box::new(move || {
        hook();
        *account.lock().unwrap() = Some("43".into());
        backups.follow_account();
    }));
    let due = chrono::Utc::now().timestamp_millis() + 2 * Every::Month.millis();
    rig.backups.check(due);
    rig.settle(|_| true);
    assert_eq!(rig.files(), before);
    assert_eq!(rig.host.failures.load(Ordering::SeqCst), 0);
    let view = rig.backups.view().unwrap();
    assert!(view.folder.is_none() && view.last.is_none() && view.history_bytes == 0);
    assert!(!rig.root.join("data/auto-backup/43.json").exists());
}

/// The same while the passphrase is being set: nothing is left in the secret store.
#[test]
fn a_passphrase_set_as_the_account_signs_out_is_not_kept() {
    let rig = Rig::new("signout-passphrase");
    rig.set_up();
    key::forget(&rig.host.secrets, "42").unwrap();
    *rig.host.on_secrets.lock().unwrap() = Some(sign_out_hook(&rig, false));
    rig.backups
        .request(Request::Passphrase(Password(PASSPHRASE.into())));
    rig.settle(|_| true);
    assert!(rig.host.secrets.is_empty());
    assert!(!rig.root.join("data/auto-backup/42.json").exists());
}

#[test]
fn the_new_backup_stays_when_older_names_sort_after_it() {
    let rig = Rig::new("clock");
    rig.set_up();
    let future: Vec<String> = (1..=3)
        .map(|day| format!("{}2999010{day}-000000000.zalorbak", name_prefix("42")))
        .collect();
    for name in &future {
        fs::write(rig.folder.join(name), b"from a clock that was wrong").unwrap();
    }
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let files = rig.files();
    assert_eq!(files.len(), 4, "{files:?}");
    assert!(files.iter().any(|f| !future.contains(f)), "{files:?}");
}

const PASSPHRASE: &str = "correct horse";

fn setup_file(rig: &Rig) -> String {
    fs::read_to_string(rig.root.join("data/auto-backup/42.json")).unwrap()
}

fn test_request() -> Request {
    Request::Test(Password(PASSPHRASE.into()))
}

#[test]
fn the_key_is_in_the_secret_store_and_not_in_the_file() {
    let rig = Rig::new("sealed-key");
    rig.set_up();
    assert!(!rig.host.secrets.is_empty());
    let file = setup_file(&rig);
    assert!(
        !file.contains("\"key\"") && file.contains("\"kept\":true"),
        "{file}"
    );
    assert!(rig.backups.view().unwrap().kept);
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
}

#[test]
fn an_earlier_builds_plain_key_is_moved_out_of_every_setup() {
    for no_secrets in [false, true] {
        let rig = Rig::new(if no_secrets {
            "upgrade-none"
        } else {
            "upgrade"
        });
        rig.host.no_secrets.store(no_secrets, Ordering::SeqCst);
        let dir = rig.root.join("data/auto-backup");
        fs::create_dir_all(&dir).unwrap();
        let key = STANDARD.encode([9; 32]);
        let old = format!(
            "{{\"salt\":\"{}\",\"key\":\"{key}\",\"folder\":\"f\"}}",
            STANDARD.encode([1; 16])
        );
        // Another account's too, and what an interrupted save left.
        fs::write(dir.join("77.json"), &old).unwrap();
        fs::write(dir.join("77.tmp"), &old).unwrap();
        rig.backups.upgrade();
        let now = fs::read_to_string(dir.join("77.json")).unwrap();
        assert!(!now.contains(&key) && !dir.join("77.tmp").exists(), "{now}");
        assert_eq!(rig.host.secrets.is_empty(), no_secrets);
    }
}

#[test]
fn without_a_secret_store_the_passphrase_is_asked_again_after_a_restart() {
    let rig = Rig::new("no-store");
    rig.host.no_secrets.store(true, Ordering::SeqCst);
    rig.set_up();
    assert!(!rig.backups.view().unwrap().kept);
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    assert!(!setup_file(&rig).contains("\"kept\":true"));
    // A new run of the app: the key that was in memory is gone.
    *rig.account.lock().unwrap() = None;
    rig.backups.follow_account();
    *rig.account.lock().unwrap() = Some("42".into());
    rig.backups.follow_account();
    let view = rig.backups.view().unwrap();
    assert!(!view.has_passphrase);
    let now = chrono::Utc::now().timestamp_millis() + 2 * Every::Month.millis();
    rig.backups.check(now);
    rig.backups.check(now + 2 * RETRY_MS);
    let view = rig.settle(|_| true);
    assert_eq!(view.last.unwrap().0, Outcome::NeedPassphrase);
    assert_eq!(rig.host.failures.load(Ordering::SeqCst), 1, "told once");
}

#[test]
fn a_stored_key_that_is_gone_asks_for_the_passphrase() {
    let rig = Rig::new("lost-key");
    rig.set_up();
    key::forget(&rig.host.secrets, "42").unwrap();
    assert_eq!(rig.run(Request::Now), Outcome::NeedPassphrase);
    assert!(!rig.backups.view().unwrap().has_passphrase);
    assert!(rig.files().is_empty());
}

#[test]
fn an_interrupted_backup_does_not_count() {
    let rig = Rig::new("interrupted");
    rig.set_up();
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let whole = rig.files();
    let partial = format!("{}29990101-000000000.zalorbak.part", name_prefix("42"));
    let stale = format!("{}20000101-000000000.zalorbak.part", name_prefix("42"));
    for name in [&partial, &stale] {
        fs::write(rig.folder.join(name), b"half").unwrap();
    }
    assert_eq!(rig.run(test_request()), Outcome::Tested);
    assert_eq!(rig.backups.view().unwrap().used.unwrap().skipped, 0);
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let files = rig.files();
    assert!(
        files.contains(&whole[0]) && !files.contains(&stale),
        "{files:?}"
    );
    assert!(files.contains(&partial), "a young one may still be writing");
}

#[test]
fn a_folder_that_cannot_rename_gets_a_marker() {
    let rig = Rig::new("marker");
    rig.host.no_rename.store(true, Ordering::SeqCst);
    rig.set_up();
    rig.backups.request(Request::Thin(true));
    rig.settle(|v| v.thinning == Some(true));
    for _ in 0..3 {
        assert_eq!(rig.run(Request::Now), Outcome::Saved);
    }
    let files = rig.files();
    assert_eq!(
        files.len(),
        2,
        "one backup of the day and its marker: {files:?}"
    );
    assert_eq!(rig.run(test_request()), Outcome::Tested);
}

#[test]
fn test_and_restore_fall_back_to_the_next_older_good_backup() {
    let rig = Rig::new("fallback");
    rig.set_up();
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let good = rig.files()[0].clone();
    let good_at = finished(&[good], "42")[0].at;
    fs::write(
        rig.folder
            .join(format!("{}29990101-000000000.zalorbak", name_prefix("42"))),
        b"cut off",
    )
    .unwrap();
    for request in [
        test_request(),
        Request::Restore(Password(PASSPHRASE.into())),
    ] {
        assert!(!rig.run(request).failed());
        let used = rig.backups.view().unwrap().used.unwrap();
        assert_eq!((used.at, used.skipped), (good_at, 1));
    }
    let wrong = Request::Test(Password("wrong horse".into()));
    assert!(rig.run(wrong).failed());
    assert_eq!(rig.backups.view().unwrap().used, None);
}

/// The account changes while the job that sets the passphrase runs: nothing of the one that
/// left is written or stored, and the new one's setup is untouched.
#[test]
fn a_passphrase_set_during_an_account_change_leaves_nothing() {
    let rig = Rig::new("switch");
    rig.backups.request(Request::Folder {
        path: rig.folder.to_str().unwrap().to_owned(),
        name: "out".into(),
    });
    rig.settle(|v| v.folder.is_some());
    // The folder is written on a thread of its own.
    let end = Instant::now() + Duration::from_secs(60);
    while !rig.root.join("data/auto-backup/42.json").exists() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    let before = setup_file(&rig);
    let account = Arc::clone(&rig.account);
    *rig.host.on_secrets.lock().unwrap() = Some(Box::new(move || {
        *account.lock().unwrap() = Some("43".into());
    }));
    rig.backups
        .request(Request::Passphrase(Password(PASSPHRASE.into())));
    rig.settle(|_| true);
    rig.backups.follow_account();
    assert_eq!(setup_file(&rig), before);
    assert!(rig.host.secrets.is_empty());
    let view = rig.backups.view().unwrap();
    assert!(!view.has_passphrase && view.folder.is_none());
    assert!(!rig.root.join("data/auto-backup/43.json").exists());
}

/// The message history goes only into the backups that asked for it, and comes back with them.
#[test]
fn the_history_is_in_an_automatic_backup_only_when_asked_for() {
    use zalor_model::{ConvId, HistoryOp, IncomingMessage, MessageBody, MsgId, Timestamp, UserId};

    let rig = Rig::new("history");
    let data = rig.root.join("data");
    let history = crate::cache::history::History::open(&data, "42").unwrap();
    history
        .apply(&[HistoryOp::Put {
            conv: ConvId::new("u:1"),
            message: Box::new(IncomingMessage {
                server_id: MsgId::new("1"),
                local_id: None,
                sender: UserId::new("1"),
                ts: Timestamp(1_700_000_000_000),
                body: MessageBody::Text("long ago".into()),
                reactions: zalor_model::Reactions::default(),
            }),
            ttl: 0,
            plain: false,
        }])
        .unwrap();
    rig.backups.follow_account();
    rig.set_up();
    let held = |rig: &Rig| {
        let name = rig.files().pop().unwrap();
        let bytes = fs::read(rig.folder.join(name)).unwrap();
        let plain = archive::open(&bytes, "correct horse").unwrap();
        let files = archive::read_archive(&plain).unwrap();
        files.iter().any(|(n, _)| n.starts_with(MESSAGES_DIR))
    };
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    assert!(!held(&rig), "off unless asked for");
    rig.backups.request(Request::Schedule(Schedule {
        enabled: true,
        history: true,
        ..Schedule::default()
    }));
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    assert!(held(&rig));
    let checked = rig.backups.view().unwrap().checked.unwrap();
    assert_eq!(checked.messages, Some(1));
    fs::remove_dir_all(data.join("message-history")).ok();
    let kept = crate::cache::history::path_for(&data, "42").unwrap();
    fs::remove_dir_all(kept).unwrap();
    assert_eq!(
        rig.run(Request::Restore(Password("correct horse".into()))),
        Outcome::Restored
    );
    let back = crate::cache::history::History::open(&data, "42").unwrap();
    assert_eq!(back.convs().unwrap().0, [ConvId::new("u:1")]);
    // The same, picked chat by chat: nothing of a chat that is not picked.
    for (picked, expected) in [(vec![], 0), (vec!["u:1".to_owned()], 1)] {
        let kept = crate::cache::history::path_for(&data, "42").unwrap();
        fs::remove_dir_all(kept).ok();
        assert_eq!(rig.run(test_request()), Outcome::Tested);
        let look = rig.backups.view().unwrap().look.unwrap();
        assert_eq!((look.chats.len(), look.chats[0].messages), (1, 1));
        assert_eq!(rig.run(Request::RestoreChats(picked)), Outcome::Restored);
        let back = crate::cache::history::History::open(&data, "42");
        let convs = back
            .and_then(|h| h.convs().ok())
            .map(|c| c.0)
            .unwrap_or_default();
        assert_eq!(convs.len(), expected);
    }
}

/// Quitting while a backup is written leaves its temporary files: they go at the next start,
/// and nothing zalor did not note, or that another running copy still writes, goes with them.
#[test]
fn what_quitting_in_a_write_left_goes_at_the_next_start() {
    let rig = Rig::new("parts");
    let data = rig.root.join("data");
    let folder = rig.folder.to_str().unwrap();
    let now = chrono::Utc::now();
    let (_, temp) = files::names("42", now);
    let (_, busy) = files::names("43", now);
    let (_, unnoted) = files::names("44", now);
    for name in [&temp, &format!("{temp}.tmp"), &busy, &unnoted] {
        rig.host.fs.write(folder, name, b"sealed").unwrap();
    }
    fs::write(rig.folder.join("holiday.part"), b"mine").unwrap();
    // As a killed process leaves it: written, no longer locked.
    fs::create_dir_all(data.join(parts::DIR)).unwrap();
    fs::write(data.join(parts::DIR).join(&temp), folder).unwrap();
    fs::write(data.join(parts::DIR).join("holiday.part"), folder).unwrap();
    let writing = parts::Note::new(&data, folder, &busy).unwrap();

    rig.backups.upgrade();
    let mut left = vec![busy.clone(), unnoted, "holiday.part".into()];
    left.sort();
    assert_eq!(rig.files(), left);
    assert!(!data.join(parts::DIR).join(&temp).exists());
    drop(writing);
}

/// A sign-out as the earlier build's plain key is moved: neither the setup nor the key is
/// written for the account.
#[test]
fn moving_an_old_key_overtaken_by_a_sign_out_leaves_nothing() {
    let rig = Rig::new("oldkey-signout");
    let data = rig.root.join("data");
    let path = setup_path(&data, "42").unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = format!(
        r#"{{"salt":"{}","key":"{}"}}"#,
        STANDARD.encode([1; 16]),
        STANDARD.encode([2; 32])
    );
    fs::write(&path, old).unwrap();
    let (at, file) = (data.clone(), path.clone());
    let mut once = true;
    *rig.host.on_secrets.lock().unwrap() = Some(Box::new(move || {
        if std::mem::take(&mut once) {
            crate::cache::mark_signed_out(&at, "42");
            let _ = fs::remove_file(&file);
        }
    }));
    rig.backups.upgrade();
    assert!(!path.exists(), "the setup is back");
    assert!(rig.host.secrets.is_empty(), "the key is kept");
}

/// A request in the seconds after a sign-in, before the thread has looked: it is taken.
#[test]
fn a_request_before_the_new_sign_in_was_looked_at_is_not_lost() {
    let rig = Rig::new("early-request");
    let data = rig.root.join("data");
    crate::cache::mark_signed_out(&data, "42");
    crate::cache::signed_in(&data, "42");
    rig.backups.request(Request::Folder {
        path: rig.folder.to_str().unwrap().to_owned(),
        name: "out".into(),
    });
    rig.settle(|v| v.folder.is_some());
}

/// Signed out between the backup's last check and its getting a name: it goes again.
#[test]
fn a_backup_named_as_the_account_signs_out_goes_again() {
    let rig = Rig::new("named-signout");
    rig.set_up();
    rig.settle(|v| v.schedule.enabled);
    let data = rig.root.join("data");
    *rig.host.on_rename.lock().unwrap() = Some(Box::new(move || {
        crate::cache::mark_signed_out(&data, "42");
    }));
    rig.backups.request(Request::Now);
    rig.settle(|_| true);
    assert_eq!(rig.files(), Vec::<String>::new());
}

#[test]
fn thinning_keeps_one_a_day_a_week_a_month_and_the_checked_one() {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    // Friday 25 December 2026, noon.
    let now = 1_798_200_000_000;
    // Two a day for 100 days, newest first.
    let found: Vec<files::Found> = (0..200)
        .map(|i| files::Found {
            file: i.to_string(),
            at: now - i * DAY / 2,
        })
        .collect();
    let gone: HashSet<&str> = files::surplus(&found, now, &["199"])
        .iter()
        .map(|f| f.file.as_str())
        .collect();
    let left: Vec<i64> = found
        .iter()
        .filter(|f| !gone.contains(f.file.as_str()))
        .map(|f| (now - f.at) / DAY)
        .collect();
    let within = |from, to| left.iter().filter(|a| (from..to).contains(*a)).count();
    assert!((7..=8).contains(&within(0, 7)), "{left:?}");
    assert!((3..=5).contains(&within(7, 31)), "{left:?}");
    assert!((3..=4).contains(&within(31, 99)), "{left:?}");
    // The one that is kept whatever its age.
    assert!(!gone.contains("199") && left.contains(&99));
    assert_eq!(left[0], 0, "the newest stays");
    // Thinned once, nothing more goes at the same moment.
    let again: Vec<files::Found> = found
        .iter()
        .filter(|f| !gone.contains(f.file.as_str()))
        .cloned()
        .collect();
    assert!(files::surplus(&again, now, &["199"]).is_empty());
}

#[test]
fn nothing_is_removed_until_the_user_has_said_so() {
    let rig = Rig::new("thin");
    rig.set_up();
    for _ in 0..3 {
        assert_eq!(rig.run(Request::Now), Outcome::Saved);
    }
    // Two may be of the day before, around midnight.
    let view = rig.backups.view().unwrap();
    assert_eq!(view.thinning, None);
    assert!(view.to_remove >= 1);
    assert_eq!(rig.files().len(), 3);
    rig.backups.request(Request::Thin(true));
    rig.settle(|v| v.to_remove == 0);
    assert!(rig.files().len() < 3);
    rig.backups.request(Request::Thin(false));
    rig.settle(|v| v.thinning == Some(false));
    let before = rig.files().len();
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    assert_eq!(rig.files().len(), before + 1);
    assert_eq!(rig.backups.view().unwrap().to_remove, 0);
}

/// A chat cache of account 42 with a chat and a hidden one.
fn write_cache(rig: &Rig) {
    use zalor_model::{Account, Conversation, ConversationKind, UserId};
    let mut state = zalor_model::State::default();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("42"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let chats = ["u:1", "u:2", "u:secret"].map(|id| {
        let peer = UserId::new(id);
        Conversation::new(ConvId::new(id), ConversationKind::Direct { peer }, id)
    });
    state.apply(ClientEvent::ConversationsLoaded(chats.into()));
    let folder = crate::cache::path_for(&rig.root.join("data"), "42").unwrap();
    crate::cache::save(&folder, &state.snapshot(10).unwrap()).unwrap();
}

#[test]
fn a_backup_is_looked_into_and_only_the_chosen_chats_come_back() {
    let rig = Rig::new("look");
    write_cache(&rig);
    rig.set_up();
    assert_eq!(rig.run(Request::Now), Outcome::Saved);
    let view = rig.backups.view().unwrap();
    assert_eq!(view.checked.unwrap().messages, Some(0));
    assert_eq!(rig.run(test_request()), Outcome::Tested);
    let look = rig.backups.view().unwrap().look.unwrap();
    let mut listed: Vec<&str> = look.chats.iter().map(|c| c.conv.as_str()).collect();
    listed.sort_unstable();
    assert_eq!(listed, ["u:1", "u:2"], "nothing of the hidden chat");
    assert!(look.chats.iter().any(|c| c.conv == "u:1" && c.draft));
    assert!(rig.restored.lock().unwrap().is_empty(), "nothing changed");
    // A chat that was not listed cannot be asked for.
    let picked = vec!["u:2".to_owned(), "u:secret".to_owned()];
    assert_eq!(rig.run(Request::RestoreChats(picked)), Outcome::Restored);
    assert!(
        rig.restored.lock().unwrap().is_empty(),
        "u:1's draft stays out"
    );
    assert!(rig.backups.view().unwrap().look.is_none());
}

#[test]
fn no_room_and_a_folder_that_went_are_said_once() {
    let rig = Rig::new("room");
    rig.set_up();
    rig.host.full.store(true, Ordering::SeqCst);
    assert_eq!(rig.run(Request::Now), Outcome::NoRoom);
    rig.host.full.store(false, Ordering::SeqCst);
    fs::remove_dir_all(&rig.folder).unwrap();
    assert_eq!(rig.run(Request::Now), Outcome::Folder);
    let now = chrono::Utc::now().timestamp_millis() + 2 * RETRY_MS;
    rig.backups.check(now);
    rig.settle(|v| !v.busy);
    rig.backups.check(now + 2 * RETRY_MS);
    rig.settle(|v| !v.busy);
    assert!(rig.host.failures.load(Ordering::SeqCst) <= 1);
}
