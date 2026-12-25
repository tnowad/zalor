//! The sealed chat cache ([`super::sealed`]).

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use zalo_client::at_rest;
use zalo_client::session::SecretBackend;
use zalo_client::testing::MemorySecrets;
use zalor_model::{ClientEvent, ConvId, Profile, UserId};
use zalor_ui::SharedModel;

use super::sealed::{seal_folder, step_aside};
use super::store::{self, beside};
use super::tests::{account, apply, populated, quiet_model, save_model, snapshot_of};
use super::writer::Writer;
use super::{CacheSaver, join, load, path_for, restore_with, save, waiting};

fn lock_with(root: &Path, key: Option<u8>) {
    let key = key.map(|k| zalo_client::at_rest::DataKey::new([k; 32]));
    zalo_client::at_rest::set_key(root, "me", key);
}

fn on_disk(folder: &Path, needle: &str) -> bool {
    fs::read_dir(folder)
        .unwrap()
        .any(|e| String::from_utf8_lossy(&fs::read(e.unwrap().path()).unwrap()).contains(needle))
}

/// A writer must not take its own sealed files for somebody else's work and read them all
/// again at every look.
#[test]
fn the_wrapping_of_a_sealed_file_has_the_length_told() {
    let d = tempfile::tempdir().unwrap();
    lock_with(d.path(), Some(1));
    let folder = path_for(d.path(), "me").unwrap();
    store::private_dir(&folder).unwrap();
    store::write_file(&folder.join("part"), b"some words").unwrap();
    let on_disk = fs::metadata(folder.join("part")).unwrap().len();
    assert_eq!(on_disk, zalo_client::at_rest::sealed_len(10));
    lock_with(d.path(), None);
}

#[test]
fn the_cache_changes_over_and_a_locked_one_waits_for_its_key() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let folder = path_for(root, "me").unwrap();
    lock_with(root, None);
    let model = populated();
    apply(
        &model,
        ClientEvent::ProfilesLoaded(vec![Profile {
            user_id: UserId::new("who"),
            display_name: "secretname".into(),
            avatar_url: None,
        }]),
    );
    drop(save_model(&model, root));
    let whole = load(&folder).unwrap();
    assert!(on_disk(&folder, "secretname"));

    lock_with(root, Some(1));
    seal_folder(&folder).unwrap();
    assert!(!on_disk(&folder, "secretname"));
    assert_eq!(load(&folder).unwrap(), whole);

    for wrong in [None, Some(2)] {
        lock_with(root, wrong);
        assert!(load(&folder).is_none());
    }
    // Out of the way of this run's writes, and all of it still there.
    lock_with(root, None);
    assert!(step_aside(&folder));
    assert!(!folder.exists() && waiting(root, "me"));
    assert!(!on_disk(&beside(&folder, ".sealed"), "secretname"));

    let mut meanwhile = whole.clone();
    meanwhile.conversations.truncate(1);
    meanwhile.messages.clear();
    drop(std::mem::take(&mut meanwhile.arrangement));
    save(&folder, &meanwhile).unwrap();
    // A second start without the key writes nothing away.
    let (model, _) = quiet_model();
    let _ = restore_with(&model, root, None);
    assert!(waiting(root, "me"));

    // What an older zalor set aside as unreadable is taken back too.
    fs::rename(beside(&folder, ".sealed"), beside(&folder, ".unreadable")).unwrap();

    lock_with(root, Some(1));
    let (model, _) = quiet_model();
    assert_eq!(restore_with(&model, root, None).as_deref(), Some("me"));
    drop(sign_in_and_save(&model, root));
    assert!(!beside(&folder, ".unreadable").exists());
    assert!(!on_disk(&folder, "secretname"));
    let joined = store::read_folder(&folder).ok().unwrap().snapshot;
    assert!(joined.profiles.iter().any(|p| p.user_id.as_str() == "who"));
    assert!(
        model
            .lock()
            .state()
            .conversation(&ConvId::new("g:1"))
            .is_some()
    );
    lock_with(root, None);
}

/// Signs "me" in, unless the model has the account already, and lets the writer do its passes:
/// the plain cache first, then what waits.
fn sign_in_and_save(model: &SharedModel, root: &Path) -> Writer {
    if model.lock().state().account().is_none() {
        apply(model, ClientEvent::LoggedIn(account("me")));
    }
    let mut writer = save_model(model, root);
    writer.tick(model, root);
    writer
}

/// A secret store that answers only when the test lets it.
struct Slow {
    open: Mutex<mpsc::Receiver<()>>,
    store: MemorySecrets,
}

impl SecretBackend for Slow {
    fn set(&self, account: &str, value: &str) -> zalo_client::Result<()> {
        self.store.set(account, value)
    }

    fn get(&self, account: &str) -> zalo_client::Result<Option<String>> {
        // However long it takes: far past the sign-in's wait, or never.
        let _ = self.open.lock().unwrap().recv();
        self.store.get(account)
    }

    fn delete(&self, account: &str) -> zalo_client::Result<()> {
        self.store.delete(account)
    }
}

/// A sealed cache of "me" with a note and a star only this device has, under the key that
/// `store` holds.
fn sealed_with_local_things(root: &Path, store: &MemorySecrets) {
    zalo_client::at_rest::account::turn_sealing_on(root);
    at_rest::account::open(root, "me", Some(store)).unwrap();
    let model = populated();
    model
        .lock()
        .state_mut()
        .organize(|o| o.set_note(&UserId::new("who"), "secretnote"));
    drop(save_model(&model, root));
    let folder = path_for(root, "me").unwrap();
    assert!(!on_disk(&folder, "secretnote"));
    at_rest::set_key(root, "me", None);
}

fn note(model: &SharedModel, who: &str) -> Option<String> {
    let core = model.lock();
    core.state()
        .organizer()
        .note(&UserId::new(who))
        .map(str::to_owned)
}

fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "never happened");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_window_does_not_wait_for_the_key_and_the_chats_follow_it() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let store = MemorySecrets::default();
    sealed_with_local_things(root, &store);
    let (answer, open) = mpsc::channel();
    let slow = Slow {
        open: Mutex::new(open),
        store,
    };
    let (model, _) = quiet_model();
    let start = Instant::now();
    assert_eq!(restore_with(&model, root, Some(Arc::new(slow))), None);
    assert!(start.elapsed() < Duration::from_secs(2), "it waited");
    // The answer may still come: the folder stays where it is.
    assert!(!waiting(root, "me"));
    let saver =
        CacheSaver::spawn_every(Duration::from_millis(20), model.clone(), root.into(), None)
            .unwrap();
    assert_eq!(note(&model, "who"), None);
    // The store opens: no restart.
    answer.send(()).unwrap();
    until(|| note(&model, "who").is_some());
    assert!(!waiting(root, "me"));
    assert_eq!(note(&model, "who").as_deref(), Some("secretnote"));
    saver.finish();
    let folder = path_for(root, "me").unwrap();
    assert!(!on_disk(&folder, "secretnote"), "written sealed");
    let written = store::read_folder(&folder).ok().unwrap().snapshot;
    assert!(written.organizer.note(&UserId::new("who")).is_some());
    at_rest::set_key(root, "me", None);
}

#[test]
fn a_key_that_never_comes_leaves_the_sealed_cache_as_it_is() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let store = MemorySecrets::default();
    sealed_with_local_things(root, &store);
    let folder = path_for(root, "me").unwrap();
    let index = fs::read(folder.join(store::INDEX)).unwrap();
    let start_up = || {
        let (never, open) = mpsc::channel::<()>();
        let slow = Slow {
            open: Mutex::new(open),
            store: MemorySecrets::default(),
        };
        let (model, _) = quiet_model();
        drop(restore_with(&model, root, Some(Arc::new(slow))));
        (model, never)
    };
    // While the answer is waited for, nothing is moved and nothing written.
    let (model, _never) = start_up();
    drop(sign_in_and_save(&model, root));
    assert_eq!(fs::read(folder.join(store::INDEX)).unwrap(), index);
    assert!(!waiting(root, "me"));
    // The wait runs out: out of the way, whole, and the run goes on plain.
    std::thread::sleep(Duration::from_millis(2100));
    for _ in 0..2 {
        drop(sign_in_and_save(&populated(), root));
        assert_eq!(
            fs::read(beside(&folder, ".sealed").join(store::INDEX)).unwrap(),
            index
        );
    }
}

/// What a run without the key filled in by itself must not push out what waited.
#[test]
fn joining_takes_each_field_and_keeps_the_folder_when_something_is_left() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let store = MemorySecrets::default();
    sealed_with_local_things(root, &store);
    let folder = path_for(root, "me").unwrap();
    // A run without the key writes a plain cache with its own note.
    let (model, _) = quiet_model();
    assert_eq!(restore_with(&model, root, None), None);
    let model = populated();
    model
        .lock()
        .state_mut()
        .organize(|o| o.set_note(&UserId::new("other"), "written meanwhile"));
    drop(sign_in_and_save(&model, root));
    assert!(waiting(root, "me"));

    at_rest::account::open(root, "me", Some(&store)).unwrap();
    let (model, _) = quiet_model();
    assert_eq!(restore_with(&model, root, None).as_deref(), Some("me"));
    drop(sign_in_and_save(&model, root));
    assert_eq!(note(&model, "who").as_deref(), Some("secretnote"));
    assert_eq!(note(&model, "other").as_deref(), Some("written meanwhile"));
    assert!(!waiting(root, "me"));
    let written = store::read_folder(&folder).ok().unwrap().snapshot;
    assert_eq!(written.organizer.notes.len(), 2);
    at_rest::set_key(root, "me", None);
}

/// Killed at any step: before the model has it, before it is written, with the joined folder
/// written and the old one still there, and half-way through removing the old one.
#[test]
fn a_kill_at_any_step_of_the_joining_loses_nothing() {
    for step in 0..4 {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let store = MemorySecrets::default();
        sealed_with_local_things(root, &store);
        let folder = path_for(root, "me").unwrap();
        let waited = beside(&folder, ".sealed");
        assert!(step_aside(&folder));
        at_rest::account::open(root, "me", Some(&store)).unwrap();
        let (model, _) = quiet_model();
        match step {
            // Nothing happened yet.
            0 => {}
            // In the model, not on the disk.
            1 => drop(join::take_in(&model, root, "me")),
            // Written, not settled.
            2 => {
                let joining = join::take_in(&model, root, "me");
                assert_eq!(joining.len(), 1);
                save(&folder, &snapshot_of(&model)).unwrap();
                drop(joining);
            }
            // Renamed away, half removed.
            _ => {
                let joining = join::take_in(&model, root, "me");
                save(&folder, &snapshot_of(&model)).unwrap();
                drop(joining);
                fs::rename(&waited, beside(&folder, ".joined")).unwrap();
                fs::remove_file(beside(&folder, ".joined").join(store::INDEX)).unwrap();
            }
        }
        // The next start.
        let (model, _) = quiet_model();
        drop(restore_with(&model, root, None));
        drop(sign_in_and_save(&model, root));
        assert_eq!(
            note(&model, "who").as_deref(),
            Some("secretnote"),
            "step {step}"
        );
        assert!(!waiting(root, "me"), "step {step}");
        assert!(!beside(&folder, ".joined").exists(), "step {step}");
        at_rest::set_key(root, "me", None);
    }
}

/// What could not be applied is a message too.
#[test]
fn a_set_aside_message_is_sealed_like_the_rest() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    lock_with(root, Some(1));
    let folder = path_for(root, "me").unwrap();
    store::private_dir(&folder).unwrap();
    let rejected = zalor_model::Rejected::Unparsed {
        conv: ConvId::new("u:1"),
        msg: zalor_model::MsgId::new("1"),
        raw: "secretraw".into(),
    };
    store::keep_aside(&folder, &rejected).unwrap();
    let file = folder.join(store::ASIDE).join("0.json");
    assert!(at_rest::is_sealed(&fs::read(&file).unwrap()));
    assert!(String::from_utf8_lossy(&store::read_file(&file).unwrap()).contains("secretraw"));
    // One written before there was a key changes over with the folder.
    fs::write(&file, "secretraw").unwrap();
    seal_folder(&folder).unwrap();
    assert!(at_rest::is_sealed(&fs::read(&file).unwrap()));
    lock_with(root, None);
}

/// A store that takes a moment, as a real one does.
struct Moment(MemorySecrets);

impl SecretBackend for Moment {
    fn set(&self, account: &str, value: &str) -> zalo_client::Result<()> {
        self.0.set(account, value)
    }

    fn get(&self, account: &str) -> zalo_client::Result<Option<String>> {
        std::thread::sleep(Duration::from_millis(50));
        self.0.get(account)
    }

    fn delete(&self, account: &str) -> zalo_client::Result<()> {
        self.0.delete(account)
    }
}

/// The ordinary start with a sealed cache: the folder is never moved and nothing is set aside,
/// whether the sign-in comes before the writer has read it or not at all.
#[test]
fn an_ordinary_start_leaves_the_sealed_cache_where_it_is() {
    for sign_in in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let store = MemorySecrets::default();
        sealed_with_local_things(root, &store);
        let folder = path_for(root, "me").unwrap();
        let untouched = || {
            assert!(folder.is_dir(), "{sign_in}");
            assert!(!waiting(root, "me"), "{sign_in}");
            assert!(!beside(&folder, ".sealed").exists(), "{sign_in}");
            assert!(!root.join("kept").exists(), "{sign_in}");
        };
        let (model, _) = quiet_model();
        assert_eq!(
            restore_with(&model, root, Some(Arc::new(Moment(store)))),
            None
        );
        untouched();
        let every = Duration::from_millis(20);
        let saver = CacheSaver::spawn_every(every, model.clone(), root.into(), None).unwrap();
        if sign_in {
            apply(&model, ClientEvent::LoggedIn(account("me")));
        }
        until(|| {
            untouched();
            note(&model, "who").is_some()
        });
        saver.finish();
        untouched();
        assert!(!on_disk(&folder, "secretnote"));
        at_rest::set_key(root, "me", None);
    }
}
