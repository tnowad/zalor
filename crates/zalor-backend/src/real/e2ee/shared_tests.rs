//! Two real processes on one key store: this test binary starts itself again as the other one.

use std::io::{BufRead as _, BufReader, Lines};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use zalo_client::testing::TempDir;
use zalo_e2ee::store::Peer;

use super::super::{E2ee, Path, SecretBackend, store_path};
use super::*;

/// Set for the other process: the data directory to work in.
const ROOT: &str = "ZALOR_TEST_E2EE_ROOT";
/// Set for it too when the store is another account's and plain, as the harness's is.
const PLAIN_UID: &str = "ZALOR_TEST_E2EE_PLAIN_UID";
/// What it says, apart from what the test harness prints.
const MARK: &str = "@@";
const UID: &str = "7";

/// A keyring both processes read the same key from, so that the store is sealed.
struct FixedKey;

impl SecretBackend for FixedKey {
    fn get(&self, _: &str) -> zalo_client::Result<Option<String>> {
        Ok(Some(
            "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk=".to_owned(),
        ))
    }
    fn set(&self, _: &str, _: &str) -> zalo_client::Result<()> {
        Ok(())
    }
    fn delete(&self, _: &str) -> zalo_client::Result<()> {
        Ok(())
    }
}

fn open(root: &Path) -> E2ee {
    let e2ee = E2ee::open(Some(root), UID, Some(&FixedKey));
    assert_eq!(e2ee.blocked(), None);
    e2ee
}

fn add(e2ee: &E2ee, name: &str) {
    let mut store = e2ee.store();
    store.peers.insert(name.to_owned(), Peer::default());
    e2ee.save(&store);
}

fn has(e2ee: &E2ee, name: &str) -> bool {
    e2ee.store().is_peer(name)
}

fn say(line: &str) {
    let mut out = std::io::stdout();
    writeln!(out, "{MARK}{line}").unwrap();
    out.flush().unwrap();
}

/// The other process: does what it is told on its input.
#[test]
#[ignore = "started by the tests of this file"]
fn other_process() {
    let Some(root) = std::env::var_os(ROOT) else {
        return;
    };
    let e2ee = match std::env::var(PLAIN_UID) {
        Ok(uid) => E2ee::open(Some(Path::new(&root)), &uid, None),
        Err(_) => open(Path::new(&root)),
    };
    say("ready");
    let mut lines = std::io::stdin().lines();
    while let Some(Ok(line)) = lines.next() {
        let (what, arg) = line.split_once(' ').unwrap_or((&line, ""));
        match what {
            "add" => {
                add(&e2ee, arg);
                say(&e2ee.flush().to_string());
            }
            "has" => say(&has(&e2ee, arg).to_string()),
            "many" => {
                PATIENT.store(true, Ordering::SeqCst);
                for i in 0..100 {
                    add(&e2ee, &format!("{arg}{i}"));
                }
                // On a loaded machine the other can hold the lock for longer than a use waits.
                let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
                let mut written = e2ee.flush();
                while !written && std::time::Instant::now() < until {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    written = e2ee.flush();
                }
                say(&written.to_string());
            }
            // Writes until it is killed, naming each write that is done.
            "forever" => {
                for i in 0.. {
                    add(&e2ee, &format!("{arg}{i}"));
                    assert!(e2ee.flush());
                    say(&format!("{arg}{i}"));
                }
            }
            // Turns a chat encrypted, or off, and keeps the lock: no one else has read it.
            "encrypt-and-hold" => {
                let mut store = e2ee.store();
                store.peers.insert(arg.to_owned(), Peer::default());
                assert!(e2ee.save(&store));
                say("held");
                lines.next();
                drop(store);
                say("released");
            }
            // Stops in the middle of a write: the lock held, the stamp new, half a file.
            "hold" => {
                let store = e2ee.store();
                assert!(store.current);
                store.kept.gate.set_stamp(1).unwrap();
                let partial = store_path(Path::new(&root), UID).with_extension("tmp");
                std::fs::write(partial, "{\"sealed\":1,\"da").unwrap();
                say("held");
                lines.next();
                drop(store);
                say("released");
            }
            _ => panic!("unknown: {what}"),
        }
    }
}

pub(in crate::real) struct Other {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Other {
    fn start(root: &Path) -> Self {
        Self::spawn(root, None)
    }

    /// On the plain store of `uid`.
    pub(in crate::real) fn on_plain(root: &Path, uid: &str) -> Self {
        Self::spawn(root, Some(uid))
    }

    fn spawn(root: &Path, plain_uid: Option<&str>) -> Self {
        let name = format!("{}::other_process", module_path!());
        let (_, name) = name.split_once("::").unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--ignored", "--nocapture"])
            .env(ROOT, root)
            .envs(plain_uid.map(|uid| (PLAIN_UID, uid)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut other = Self {
            child,
            input,
            output,
        };
        assert_eq!(other.hear(), "ready");
        other
    }

    fn tell(&mut self, line: &str) {
        writeln!(self.input, "{line}").unwrap();
    }

    fn hear(&mut self) -> String {
        loop {
            let line = self
                .output
                .next()
                .expect("the other process ended")
                .unwrap();
            if let Some((_, said)) = line.split_once(MARK) {
                return said.to_owned();
            }
        }
    }

    pub(in crate::real) fn ask(&mut self, line: &str) -> String {
        self.tell(line);
        self.hear()
    }

    fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn two_processes_writing_in_turn_lose_nothing() {
    let dir = TempDir::new("zalor-e2ee-turns");
    let mine = open(dir.path());
    add(&mine, "start");
    let mut other = Other::start(dir.path());
    for i in 0..8 {
        assert_eq!(other.ask(&format!("add theirs{i}")), "true");
        // This copy is older than the file: it is read again, not written over it.
        add(&mine, &format!("mine{i}"));
        assert!(mine.flush());
        assert!(has(&mine, &format!("theirs{i}")));
        assert_eq!(other.ask(&format!("has mine{i}")), "true");
    }
    assert_eq!(open(dir.path()).store().peers.len(), 17);
}

#[test]
fn two_processes_writing_at_once_lose_nothing() {
    let dir = TempDir::new("zalor-e2ee-at-once");
    drop(open(dir.path()));
    let mut first = Other::start(dir.path());
    let mut second = Other::start(dir.path());
    let mine = open(dir.path());
    let held = mine.store();
    first.tell("many first");
    second.tell("many second");
    // Longer than the app waits: what a write can take on a loaded machine.
    std::thread::sleep(WAIT + Duration::from_millis(500));
    drop(held);
    assert_eq!(first.hear(), "true");
    assert_eq!(second.hear(), "true");
    assert_eq!(open(dir.path()).store().peers.len(), 200);
}

#[test]
fn a_process_killed_while_writing_leaves_the_keys_and_no_lock() {
    let dir = TempDir::new("zalor-e2ee-killed");
    let mine = open(dir.path());
    {
        // Big enough that a write takes a while.
        let mut store = mine.store();
        for i in 0..5000 {
            store.peers.insert(format!("kept{i}"), Peer::default());
        }
        mine.save(&store);
    }
    let mut other = Other::start(dir.path());
    assert_eq!(other.ask("hold"), "held");
    other.kill();
    add(&mine, "after");
    assert!(mine.flush(), "the lock went with its process");
    let partial = store_path(dir.path(), UID).with_extension("tmp");
    assert!(!partial.exists());
    assert_eq!(open(dir.path()).store().peers.len(), 5001);

    // And killed wherever it happens to be: every write it finished stays.
    for round in 0..6 {
        let mut other = Other::start(dir.path());
        other.tell(&format!("forever r{round}-"));
        let mut done = Vec::new();
        for _ in 0..=round {
            done.push(other.hear());
        }
        other.kill();
        let fresh = open(dir.path());
        assert!(done.iter().all(|name| has(&fresh, name)), "round {round}");
        assert!(has(&fresh, "kept0") && has(&fresh, "after"));
        assert!(!partial.exists());
    }
}

#[test]
fn a_process_that_keeps_the_lock_stops_writes_but_not_the_rest() {
    let dir = TempDir::new("zalor-e2ee-stuck");
    let mine = open(dir.path());
    add(&mine, "start");
    let mut other = Other::start(dir.path());
    assert_eq!(other.ask("hold"), "held");
    // Usable after a short wait, and nothing is written past the other process.
    add(&mine, "meanwhile");
    assert!(has(&mine, "start") && has(&mine, "meanwhile"));
    assert!(!mine.flush(), "nothing received may be acknowledged");
    assert_eq!(other.ask(""), "released");
    assert_eq!(other.ask("add theirs"), "true");
    // Theirs is the newer copy now: it is taken, not written over.
    assert!(has(&mine, "theirs") && has(&mine, "start"));
    assert!(!has(&mine, "meanwhile"));
    // What was dropped is never acknowledged, whatever is written afterwards.
    assert!(!mine.flush());
    add(&mine, "again");
    assert!(!mine.flush() && mine.lost());
    let fresh = open(dir.path());
    assert!(has(&fresh, "theirs") && has(&fresh, "again"));
}

#[test]
fn a_removed_lock_file_does_not_split_the_processes() {
    let dir = TempDir::new("zalor-e2ee-removed");
    let mine = open(dir.path());
    add(&mine, "start");
    std::fs::remove_file(store_path(dir.path(), UID).with_extension("lock")).unwrap();
    // Started afterwards, it makes a new lock file.
    let mut other = Other::start(dir.path());
    assert_eq!(other.ask("add theirs"), "true");
    add(&mine, "mine");
    assert!(mine.flush());
    let fresh = open(dir.path());
    assert!(has(&fresh, "start") && has(&fresh, "theirs") && has(&fresh, "mine"));
}

#[test]
fn sign_out_does_not_count_a_held_store_as_cleaned() {
    let dir = TempDir::new("zalor-e2ee-held-purge");
    let mine = open(dir.path());
    {
        let mut store = mine.store();
        store.keep_plaintext("envelope", b"text");
        mine.save(&store);
    }
    let mut other = Other::start(dir.path());
    assert_eq!(other.ask("hold"), "held");
    assert!(!super::super::purge_journal(
        dir.path(),
        UID,
        Some(&FixedKey)
    ));
    assert_eq!(other.ask(""), "released");
    assert!(super::super::purge_journal(
        dir.path(),
        UID,
        Some(&FixedKey)
    ));
    assert_eq!(open(dir.path()).store().kept_plaintext("envelope"), None);
}

/// A sealed store another process keeps at the start: the file is looked into with the
/// keyring's key, and opened once it is free, with what was learned meanwhile.
#[test]
fn a_busy_sealed_store_is_read_and_opened_once_free() {
    let dir = TempDir::new("zalor-e2ee-reopen");
    add(&open(dir.path()), "start");
    let mut other = Other::start(dir.path());
    assert_eq!(other.ask("encrypt-and-hold theirs"), "held");

    let mine = open_busy(dir.path());
    assert!(mine.busy());
    assert!(mine.file_forbids(|file| file.is_peer("theirs")));
    assert!(!mine.file_forbids(|file| file.is_peer("nobody")));
    assert!(!mine.reopen(UID, Some(&FixedKey)));
    add(&mine, "meanwhile");
    assert!(!mine.save(&mine.store()), "nothing is written while busy");

    assert_eq!(other.ask(""), "released");
    assert!(mine.reopen(UID, Some(&FixedKey)));
    assert!(!mine.busy());
    for name in ["start", "theirs", "meanwhile"] {
        assert!(has(&mine, name), "{name}");
    }
    assert_eq!(other.ask("has meanwhile"), "true");
}

fn open_busy(root: &Path) -> E2ee {
    E2ee::open(Some(root), UID, Some(&FixedKey))
}
