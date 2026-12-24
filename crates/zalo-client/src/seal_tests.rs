//! The sealed files, with a sealer that can lose its key, fail for a while or lie.

use std::sync::Mutex;

use super::*;
use crate::session::{FileSessionStore, Migration, SessionStore, SplitSessionStore};
use crate::testing::TempDir;

/// How the fake key store behaves.
#[derive(Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Works,
    /// Every operation fails for now.
    Away,
    /// The key was replaced: nothing sealed earlier opens.
    NewKey,
    /// Seals something that opens to other bytes.
    Lies,
}

#[derive(Default)]
struct Fake(Mutex<Mode>);

impl Fake {
    fn set(&self, mode: Mode) {
        *self.0.lock().unwrap() = mode;
    }
    fn mode(&self) -> Mode {
        *self.0.lock().unwrap()
    }
}

/// Not encryption: a tag naming the context and the key, and the bytes inverted.
fn tag(context: &str, new_key: bool) -> Vec<u8> {
    format!("{context}/{}|", u8::from(new_key)).into_bytes()
}

impl Sealer for Fake {
    fn seal(&self, context: &str, plain: &[u8]) -> std::result::Result<Vec<u8>, SealError> {
        let mode = self.mode();
        if mode == Mode::Away {
            return Err(SealError::Unavailable("away".into()));
        }
        let mut out = tag(context, mode == Mode::NewKey);
        out.extend(plain.iter().map(|b| !b));
        if mode == Mode::Lies {
            out.push(0);
        }
        Ok(out)
    }

    fn open(&self, context: &str, sealed: &[u8]) -> std::result::Result<Vec<u8>, SealError> {
        let mode = self.mode();
        if mode == Mode::Away {
            return Err(SealError::Unavailable("away".into()));
        }
        sealed
            .strip_prefix(tag(context, mode == Mode::NewKey).as_slice())
            .map(|b| b.iter().map(|b| !b).collect())
            .ok_or_else(|| SealError::Lost("wrong key".into()))
    }
}

fn aside(path: &Path) -> PathBuf {
    with_suffix(path, ".unreadable")
}

#[test]
fn replies_decode() {
    assert_eq!(decode_reply(b"\0abc"), Ok(b"abc".to_vec()));
    assert_eq!(
        decode_reply(b"\x01gone"),
        Err(SealError::Lost("gone".into()))
    );
    for unavailable in [&b"\x02busy"[..], b"\x07?", b""] {
        assert!(matches!(
            decode_reply(unavailable),
            Err(SealError::Unavailable(_))
        ));
    }
}

#[test]
fn a_plain_file_is_sealed_when_read_and_reads_the_same() {
    let dir = TempDir::new("seal-migrate");
    let path = dir.path().join("trust.json");
    let fake = Fake::default();
    fs::write(&path, b"private key").unwrap();
    // A temporary file of an earlier, interrupted write.
    fs::write(with_suffix(&path, ".tmp"), b"private key").unwrap();
    assert_eq!(
        read_private_with(&fake, &path).unwrap().as_deref(),
        Some(&b"private key"[..])
    );
    let stored = fs::read(&path).unwrap();
    assert!(stored.starts_with(MAGIC));
    assert!(!stored.windows(7).any(|w| w == b"private"));
    assert!(!with_suffix(&path, ".tmp").exists());
    assert_eq!(
        read_private_with(&fake, &path).unwrap().as_deref(),
        Some(&b"private key"[..])
    );
}

#[test]
fn a_migration_that_cannot_be_verified_leaves_the_plain_file() {
    let dir = TempDir::new("seal-verify");
    let path = dir.path().join("sync2.json");
    let fake = Fake::default();
    fs::write(&path, b"key").unwrap();
    for mode in [Mode::Lies, Mode::Away] {
        fake.set(mode);
        assert_eq!(
            read_private_with(&fake, &path).unwrap().as_deref(),
            Some(&b"key"[..])
        );
        assert_eq!(fs::read(&path).unwrap(), b"key");
    }
    // A new key still is saved, unsealed.
    write_secret_with(&fake, &path, b"newer").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"newer");
}

#[test]
fn a_lost_key_sets_the_file_aside_and_a_passing_failure_keeps_it() {
    let dir = TempDir::new("seal-lost");
    let path = dir.path().join("trust.json");
    let fake = Fake::default();
    write_secret_with(&fake, &path, b"one").unwrap();
    let sealed = fs::read(&path).unwrap();

    fake.set(Mode::Away);
    assert!(read_private_with(&fake, &path).is_err());
    assert_eq!(fs::read(&path).unwrap(), sealed);

    fake.set(Mode::NewKey);
    assert_eq!(read_private_with(&fake, &path).unwrap(), None);
    assert!(!path.exists());
    assert_eq!(fs::read(aside(&path)).unwrap(), sealed);

    // A second loss does not write over the first file kept.
    fake.set(Mode::Works);
    write_secret_with(&fake, &path, b"two").unwrap();
    fake.set(Mode::NewKey);
    assert_eq!(read_private_with(&fake, &path).unwrap(), None);
    assert_eq!(fs::read(aside(&path)).unwrap(), sealed);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn key_files_of_an_earlier_version_are_sealed_at_start() {
    let dir = TempDir::new("seal-start");
    fs::write(dir.path().join("trust.json"), b"links").unwrap();
    seal_key_files_with(&Fake::default(), dir.path());
    assert!(
        fs::read(dir.path().join("trust.json"))
            .unwrap()
            .starts_with(MAGIC)
    );
    // A file that is not there is not made.
    assert!(!dir.path().join("sync2.json").exists());
}

#[test]
fn entries_are_bound_to_their_names() {
    let dir = TempDir::new("seal-entries");
    let secrets = SealedSecrets::new(dir.path(), Arc::new(Fake::default()));
    assert_eq!(secrets.get("session:1").unwrap(), None);
    secrets.set("session:1", "s").unwrap();
    assert_eq!(secrets.get("session:1").unwrap().as_deref(), Some("s"));
    fs::copy(
        dir.path().join("session-1.bin"),
        dir.path().join("e2ee-1.bin"),
    )
    .unwrap();
    assert_eq!(secrets.get("e2ee:1").unwrap(), None);
    assert!(secrets.set("../x", "s").is_err());
    secrets.delete("session:1").unwrap();
    secrets.delete("session:1").unwrap();
    assert_eq!(secrets.get("session:1").unwrap(), None);
}

fn sample() -> crate::Session {
    serde_json::from_value(serde_json::json!({
        "uid": "123", "imei": "i", "zpw_enk": "c2VjcmV0", "cookies": [], "refresh_token": "KT",
        "hosts": {}, "created_at": 1
    }))
    .unwrap()
}

#[test]
fn the_session_moves_into_sealed_storage_and_survives_a_passing_failure() {
    let dir = TempDir::new("seal-session");
    let path = dir.path().join("session.json");
    let fake = Arc::new(Fake::default());
    let store = SplitSessionStore::new(
        FileSessionStore::new(&path),
        SealedSecrets::new(dir.path().join("sealed"), fake.clone()),
    );
    FileSessionStore::new(&path).save(&sample()).unwrap();

    // No key store: nothing moves, the session still loads.
    fake.set(Mode::Away);
    assert!(matches!(store.migrate().unwrap(), Migration::Skipped(_)));
    assert_eq!(store.load().unwrap(), Some(sample()));

    fake.set(Mode::Works);
    assert_eq!(store.migrate().unwrap(), Migration::ToKeyring);
    assert!(!fs::read_to_string(&path).unwrap().contains("c2VjcmV0"));
    assert_eq!(store.load().unwrap(), Some(sample()));

    let entry = dir.path().join("sealed").join("session-123.bin");
    let sealed = fs::read(&entry).unwrap();
    fake.set(Mode::Away);
    assert!(store.load().is_err());
    assert_eq!(fs::read(&entry).unwrap(), sealed);

    // The key is gone: sign in again, with the old file kept.
    fake.set(Mode::NewKey);
    let error = store.load().unwrap_err().to_string();
    assert!(error.contains("sign in again"), "{error}");
    assert_eq!(fs::read(aside(&entry)).unwrap(), sealed);
    store.save(&sample()).unwrap();
    assert_eq!(store.load().unwrap(), Some(sample()));
}

#[test]
fn files_set_aside_do_not_pile_up() {
    let dir = crate::testing::TempDir::new("aside");
    let path = dir.path().join("x.bin");
    for n in 0..5 {
        std::fs::write(&path, n.to_string()).unwrap();
        set_aside(&path).unwrap();
    }
    let mut names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["x.bin.unreadable", "x.bin.unreadable.last"]);
    let read = |n: &str| std::fs::read_to_string(dir.path().join(n)).unwrap();
    assert_eq!(read(&names[0]), "0", "the first is kept");
    assert_eq!(read(&names[1]), "4", "and the latest");
}

/// What an interrupted plain save left beside a key file is a copy of the keys.
#[test]
fn startup_removes_plain_leftovers_of_the_key_files() {
    let dir = TempDir::new("leftovers");
    for name in KEY_FILES {
        fs::write(dir.path().join(format!("{name}.tmp")), "secret").unwrap();
    }
    seal_key_files_with(&Fake::default(), dir.path());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}
