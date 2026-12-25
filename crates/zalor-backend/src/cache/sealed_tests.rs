//! The sealed chat cache ([`super::sealed`]).

use std::fs;
use std::path::Path;

use zalor_model::{ClientEvent, ConvId, Profile, UserId};

use super::sealed::{seal_folder, step_aside};
use super::store::{self, beside};
use super::tests::{apply, populated, quiet_model, save_model};
use super::{load, path_for, restore_with, save, waiting};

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
