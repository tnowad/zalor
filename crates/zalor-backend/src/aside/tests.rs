use std::fs;

use zalo_client::at_rest::{self, account};
use zalo_client::testing::MemorySecrets;

use super::*;

#[test]
fn a_lost_key_has_its_files_set_aside_whole_and_a_new_one_is_made() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    account::turn_sealing_on(root);
    let store = MemorySecrets::default();
    account::open(root, "7", Some(&store)).unwrap();
    let sealed = at_rest::seal_blob(root, "7", "t", b"words").unwrap();
    let files = [
        "messages/7/c/meta.s",
        "drafts/7.json.s",
        "outbox/7.files/1/a",
        "chat-cache/7.sealed/index",
    ];
    for file in files {
        fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        fs::write(root.join(file), &sealed).unwrap();
    }
    fs::write(root.join("messages/7/c/000.seg"), "written meanwhile").unwrap();

    // The key is there after all: nothing moves.
    assert_eq!(start_over(root, "7", &store).unwrap(), 0);

    store.delete(&at_rest::key_account("7")).unwrap();
    at_rest::set_key(root, "7", None);
    assert!(account::open(root, "7", Some(&store)).is_err());
    assert_eq!(start_over(root, "7", &store).unwrap(), files.len());
    let kept = fs::read_dir(dir(root, "7").unwrap()).unwrap();
    let kept = kept.flatten().next().unwrap().path();
    for file in files {
        assert!(!root.join(file).exists(), "{file}");
        assert_eq!(fs::read(kept.join(file)).unwrap(), sealed, "{file}");
    }
    assert!(root.join("messages/7/c/000.seg").exists());
    assert!(!account::has_sealed(root, "7"));
    assert!(at_rest::key(root, "7").is_some());
    assert!(account::open(root, "7", Some(&store)).is_ok());
    at_rest::set_key(root, "7", None);
}

#[test]
fn a_store_that_does_not_answer_changes_nothing() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    account::turn_sealing_on(root);
    account::open(root, "7", Some(&MemorySecrets::default())).unwrap();
    let file = root.join("drafts/7.json.s");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, at_rest::seal_blob(root, "7", "t", b"words").unwrap()).unwrap();
    at_rest::set_key(root, "7", None);
    assert!(start_over(root, "7", &Silent).is_err());
    assert!(file.exists());
}

struct Silent;

impl SecretBackend for Silent {
    fn get(&self, _: &str) -> zalo_client::Result<Option<String>> {
        Err(zalo_client::Error::Io(std::io::ErrorKind::TimedOut.into()))
    }

    fn set(&self, _: &str, _: &str) -> zalo_client::Result<()> {
        unreachable!()
    }

    fn delete(&self, _: &str) -> zalo_client::Result<()> {
        unreachable!()
    }
}

#[test]
fn the_day_is_the_calendar_day() {
    assert!(stamp().as_bytes()[..2] == *b"20");
}
