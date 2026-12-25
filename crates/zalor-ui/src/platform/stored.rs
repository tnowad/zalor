//! Reading and writing the files of preferences (the app's settings, each account's, the app
//! lock) so that damage costs as little as possible:
//!
//! - a value that cannot be read costs only itself, not the whole file;
//! - a file that was not read in full is moved aside (`.bad`, `.bad2`) before anything is
//!   written over it;
//! - the app lock has a file of its own, and fails closed: when a lock was set and cannot be
//!   read, the app stays locked and signing out is the way out.

use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use zalor_model::app_lock::{LockEntry, LockStore, UNKNOWN_OWNER};

use crate::private_file::{keep_aside, write};

/// The app lock's file, beside the settings. It stays, empty, when no passcode is set, so that
/// damaged settings are not taken for a lock that was.
pub const LOCK_FILE: &str = "app_lock.json";
/// The settings' name for the lock, which they still carry a copy of.
const LOCK_FIELD: &str = "app_lock";

/// Reads `path`: the default when there is none, and as much as can be read of a damaged one,
/// which is then moved aside and replaced by what was read.
pub fn load<T: Serialize + DeserializeOwned + Default>(path: &Path) -> T {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            log::warn!("cannot read {}: {e}", zalo_redact::file_label(path));
            return replace(path, T::default());
        }
    };
    if let Ok(value) = serde_json::from_slice(&bytes) {
        return value;
    }
    let Ok(file) = serde_json::from_slice::<Map<String, Value>>(&bytes) else {
        log::warn!(
            "{} is damaged: using the defaults",
            zalo_redact::file_label(path)
        );
        return replace(path, T::default());
    };
    let (value, lost) = readable(file);
    log::warn!(
        "{}: these cannot be read and take their defaults: {}",
        zalo_redact::file_label(path),
        lost.join(", ")
    );
    replace(path, value)
}

fn replace<T: Serialize + DeserializeOwned>(path: &Path, value: T) -> T {
    if let Err(e) = save(path, &value) {
        log::warn!("cannot replace {}: {e}", zalo_redact::file_label(path));
    }
    value
}

/// What of `file` can be read over the default, field by field, and the names of what cannot.
fn readable<T: Serialize + DeserializeOwned + Default>(
    file: Map<String, Value>,
) -> (T, Vec<String>) {
    fn fits<T: DeserializeOwned>(value: &Value) -> bool {
        serde_json::from_value::<T>(value.clone()).is_ok()
    }
    /// Puts `value` at `at` in `have` if the whole still reads; else, for an object, its parts.
    fn put<T: DeserializeOwned>(
        have: &mut Value,
        at: &mut Vec<String>,
        value: Value,
        lost: &mut Vec<String>,
    ) {
        let mut tried = have.clone();
        let mut slot = &mut tried;
        for key in at.iter() {
            slot = &mut slot[key.as_str()];
        }
        let had_object = slot.is_object();
        *slot = value.clone();
        if fits::<T>(&tried) {
            *have = tried;
            return;
        }
        match value {
            Value::Object(parts) if had_object => {
                for (key, part) in parts {
                    at.push(key);
                    put::<T>(have, at, part, lost);
                    at.pop();
                }
            }
            _ => lost.push(at.join(".")),
        }
    }
    let mut have = serde_json::to_value(T::default()).unwrap_or_default();
    let mut lost = Vec::new();
    for (key, value) in file {
        put::<T>(&mut have, &mut vec![key], value, &mut lost);
    }
    (serde_json::from_value(have).unwrap_or_default(), lost)
}

/// Writes `value` to `path`, private and atomically. A file there that does not read as a `T`
/// is moved aside first, and left alone when it cannot be.
///
/// # Errors
///
/// When the file cannot be moved aside or written.
pub fn save<T: Serialize + DeserializeOwned>(path: &Path, value: &T) -> io::Result<()> {
    match fs::read(path) {
        Ok(bytes) if serde_json::from_slice::<T>(&bytes).is_ok() => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => keep_aside(path)?,
    }
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    write(path, &bytes)
}

/// The lock an object of passcodes by account holds: an entry that cannot be read stays a lock.
fn entries(value: &Map<String, Value>, other: Option<&LockStore>) -> LockStore {
    LockStore(
        value
            .iter()
            .map(|(uid, entry)| {
                let entry = serde_json::from_value(entry.clone()).ok();
                let entry = entry
                    .or_else(|| other.and_then(|o| o.0.get(uid).cloned()))
                    .unwrap_or_else(LockEntry::unreadable);
                (uid.clone(), entry)
            })
            .collect(),
    )
}

/// What the settings file says of the lock; `None` when it cannot. A damaged file still says it
/// where the lock itself can be read in full: no passcode (`{}`), or the passcodes.
fn lock_in_settings(bytes: &[u8]) -> Option<LockStore> {
    let Ok(file) = serde_json::from_slice::<Map<String, Value>>(bytes) else {
        let text = String::from_utf8_lossy(bytes);
        let (_, after) = text.split_once("\"app_lock\"")?;
        let after = after.trim_start().strip_prefix(':')?;
        // The first value of what follows, whatever comes after it.
        let lock = serde_json::Deserializer::from_str(after)
            .into_iter::<Value>()
            .next()?;
        return match lock {
            Ok(Value::Object(lock)) => Some(entries(&lock, None)),
            _ => None,
        };
    };
    match file.get(LOCK_FIELD) {
        None => Some(LockStore::default()),
        Some(Value::Object(lock)) => Some(entries(lock, None)),
        Some(_) => None,
    }
}

/// The passcodes an older copy of the settings still holds: a killed save's, or one set aside.
/// Such a copy does not say there is no passcode: one may have been set since.
fn older_passcodes(settings: &Path) -> LockStore {
    [".tmp", ".bad2", ".bad"]
        .into_iter()
        .filter_map(|suffix| {
            let mut copy = settings.as_os_str().to_owned();
            copy.push(suffix);
            lock_in_settings(&fs::read(copy).ok()?)
        })
        .find(|lock| !lock.is_empty())
        .unwrap_or_default()
}

/// A lock that may be there and cannot be read. The passcodes of an older copy still open
/// their own accounts.
fn unknown(settings: &Path) -> LockStore {
    log::warn!("the app lock cannot be read: zalor stays locked until you sign out");
    let mut store = older_passcodes(settings);
    store.set(UNKNOWN_OWNER, LockEntry::unreadable());
    store
}

/// The app lock of `dir`, where `settings` is the settings file of this or an earlier version.
/// Call it before [`load`]ing the settings, which replaces a damaged file.
pub fn load_lock(dir: &Path, settings: &Path) -> LockStore {
    let in_settings = fs::read(settings);
    let no_settings = matches!(&in_settings, Err(e) if e.kind() == io::ErrorKind::NotFound);
    let copy = in_settings.ok().and_then(|b| lock_in_settings(&b));
    let path = dir.join(LOCK_FILE);
    let lock = match fs::read(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Nothing kept yet: the settings of an earlier version, if there are any.
            if no_settings {
                return LockStore::default();
            }
            copy.unwrap_or_else(|| unknown(settings))
        }
        read => match read
            .ok()
            .and_then(|b| serde_json::from_slice::<Map<String, Value>>(&b).ok())
        {
            Some(file) => {
                let mut lock = entries(&file, copy.as_ref());
                // One that only the copy has was set by an earlier version since.
                for (uid, entry) in copy.map(|c| c.0).unwrap_or_default() {
                    lock.0.entry(uid).or_insert(entry);
                }
                lock
            }
            None => copy.unwrap_or_else(|| unknown(settings)),
        },
    };
    if let Err(e) = save_lock(dir, &lock) {
        log::warn!("cannot keep the app lock: {e}");
    }
    lock
}

/// Writes the app lock of `dir` when it changed.
///
/// # Errors
///
/// As [`save`].
pub fn save_lock(dir: &Path, lock: &LockStore) -> io::Result<()> {
    let path = dir.join(LOCK_FILE);
    let there = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<LockStore>(&b).ok());
    if there.as_ref() == Some(lock) {
        return Ok(());
    }
    save(&path, lock)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde::Deserialize;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zalor-stored-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Inner {
        on: bool,
        size: u32,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Outer {
        name: String,
        count: u32,
        inner: Inner,
        names: std::collections::BTreeMap<String, u32>,
    }

    impl Default for Inner {
        fn default() -> Self {
            Self { on: true, size: 1 }
        }
    }

    impl Default for Outer {
        fn default() -> Self {
            Self {
                name: "d".into(),
                count: 2,
                inner: Inner::default(),
                names: std::collections::BTreeMap::new(),
            }
        }
    }

    #[test]
    fn a_bad_value_costs_only_itself_and_the_file_is_kept() {
        let dir = temp_dir("fields");
        let path = dir.join("f.json");
        let damaged = r#"{"name":"n","count":"many","inner":{"on":false,"size":-1},
            "names":{"a":1,"b":null}}"#;
        fs::write(&path, damaged).unwrap();
        let read: Outer = load(&path);
        let mut expected = Outer {
            name: "n".into(),
            ..Outer::default()
        };
        expected.inner.on = false;
        expected.names.insert("a".into(), 1);
        assert_eq!(read, expected);
        assert_eq!(fs::read_to_string(dir.join("f.json.bad")).unwrap(), damaged);
        assert_eq!(load::<Outer>(&path), expected);
        // A second time keeps the first copy too.
        fs::write(&path, "nonsense").unwrap();
        assert_eq!(load::<Outer>(&path), Outer::default());
        assert_eq!(
            fs::read_to_string(dir.join("f.json.bad2")).unwrap(),
            "nonsense"
        );
        assert_eq!(fs::read_to_string(dir.join("f.json.bad")).unwrap(), damaged);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A directory in the file's place cannot be read on any system.
    #[test]
    fn a_file_that_cannot_be_read_is_moved_aside_not_written_over() {
        let dir = temp_dir("unreadable");
        let path = dir.join("f.json");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("kept"), "x").unwrap();
        assert_eq!(load::<Outer>(&path), Outer::default());
        assert!(dir.join("f.json.bad/kept").exists());
        assert!(path.is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    fn locked(uid: &str) -> LockStore {
        let mut store = LockStore::default();
        store.set(uid, LockEntry::with_iterations("1234", [3; 16], 2));
        store
    }

    fn opens(store: &LockStore, uid: &str) -> bool {
        store.get(uid).is_some_and(|e| e.matches("1234"))
    }

    fn stuck(store: &LockStore, uid: &str) -> bool {
        store.get(uid).is_some_and(|e| !e.matches("1234"))
    }

    #[test]
    fn the_lock_survives_damaged_settings_and_fails_closed() {
        let dir = temp_dir("lock");
        let settings = dir.join("settings.json");
        // A first start: nothing is made up, nothing is written.
        assert!(load_lock(&dir, &settings).is_empty());
        assert!(!dir.join(LOCK_FILE).exists());

        // An earlier version's settings move the lock to its own file.
        let copy = serde_json::json!({ "app_lock": locked("1"), "theme": 7 });
        fs::write(&settings, serde_json::to_vec(&copy).unwrap()).unwrap();
        assert!(opens(&load_lock(&dir, &settings), "1"));
        assert!(dir.join(LOCK_FILE).exists());
        for damage in [&b"{half"[..], br#"{"app_lock":5}"#, b""] {
            fs::write(&settings, damage).unwrap();
            let lock = load_lock(&dir, &settings);
            assert!(opens(&lock, "1") && lock.get("2").is_none());
        }
        fs::remove_file(&settings).unwrap();
        assert!(opens(&load_lock(&dir, &settings), "1"));

        // Its own file damaged: the settings' copy, when they have one.
        fs::write(&settings, serde_json::to_vec(&copy).unwrap()).unwrap();
        fs::write(dir.join(LOCK_FILE), "{half").unwrap();
        assert!(opens(&load_lock(&dir, &settings), "1"));
        // A passcode an earlier version set since, which only its settings hold.
        let both = serde_json::json!({ "app_lock": locked("9") });
        fs::write(&settings, serde_json::to_vec(&both).unwrap()).unwrap();
        let lock = load_lock(&dir, &settings);
        assert!(opens(&lock, "1") && opens(&lock, "9"));
        save_lock(&dir, &locked("1")).unwrap();
        // One bad entry is still a lock.
        fs::write(&settings, "{half").unwrap();
        fs::write(dir.join(LOCK_FILE), r#"{"1":{"salt":1}}"#).unwrap();
        let lock = load_lock(&dir, &settings);
        assert!(stuck(&lock, "1") && lock.get("2").is_none());

        // Neither can say: locked for whoever is signed in, and after a restart still.
        fs::write(dir.join(LOCK_FILE), "{half").unwrap();
        for _ in 0..2 {
            let lock = load_lock(&dir, &settings);
            assert!(stuck(&lock, "1") && stuck(&lock, "2"));
        }
        assert!(dir.join("app_lock.json.bad").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn damaged_settings_do_not_lock_an_app_that_had_no_lock() {
        let dir = temp_dir("no-lock");
        let settings = dir.join("settings.json");
        fs::write(&settings, r#"{"app_lock":{}}"#).unwrap();
        assert!(load_lock(&dir, &settings).is_empty());
        for damage in [&b"{half"[..], br#"{"app_lock":5}"#] {
            fs::write(&settings, damage).unwrap();
            assert!(load_lock(&dir, &settings).is_empty());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_can_still_be_read_of_damaged_settings_decides_the_lock() {
        let dir = temp_dir("evidence");
        let settings = dir.join("settings.json");
        let start = |damaged: &str| {
            let _ = fs::remove_file(dir.join(LOCK_FILE));
            fs::write(&settings, damaged).unwrap();
            load_lock(&dir, &settings)
        };
        let lock = serde_json::to_string(&locked("1")).unwrap();
        // The lock is whole in a file cut after it: the passcode still opens it.
        let read = start(&format!(r#"{{"theme":"dark","app_lock":{lock},"files":{{"#));
        assert!(opens(&read, "1") && read.get("2").is_none());
        assert!(start(r#"{"app_lock": {}, "files": {"#).is_empty());
        // Cut inside or before it: a passcode may have been there.
        for damaged in [
            r#"{"app_lock":{"1":{"salt":"#,
            r#"{"app_lock":"#,
            r#"{"theme":"da"#,
        ] {
            let read = start(damaged);
            assert!(stuck(&read, "1") && stuck(&read, "2"), "{damaged}");
        }
        // A copy that said there was none may be older than the passcode.
        fs::write(dir.join("settings.json.bad"), r#"{"app_lock":{}}"#).unwrap();
        assert!(stuck(&start("{half"), "1"));
        // A copy's passcode opens its account; the others stay locked.
        fs::write(
            dir.join("settings.json.bad"),
            format!(r#"{{"app_lock":{lock}}}"#),
        )
        .unwrap();
        let read = start("{half");
        assert!(opens(&read, "1") && stuck(&read, "2"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
