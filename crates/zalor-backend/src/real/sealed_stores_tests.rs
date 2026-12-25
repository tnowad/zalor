//! Drafts and the send queue with a key: changing over, without it, and back.

use std::fs;
use std::path::Path;

use zalo_client::at_rest::kept::sealed_path;
use zalo_client::at_rest::{self, DataKey};

use super::stores::{draft_store, outbox_store};

fn lock_with(root: &Path, key: Option<u8>) {
    at_rest::set_key(root, "7", key.map(|k| DataKey::new([k; 32])));
}

fn text_on_disk(dir: &Path, needle: &str) -> bool {
    fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let path = e.path();
        if path.is_dir() {
            text_on_disk(&path, needle)
        } else {
            String::from_utf8_lossy(&fs::read(path).unwrap()).contains(needle)
        }
    })
}

const QUEUE: &str = r#"[{"conv":"u:1","ids":[1],"queued_at":1,"waiting_since":1,"encrypted":false,"backlog":false,"state":"Waiting","payload":{"Text":"secret words"}}]"#;

fn draft(conv: &str, text: &str) -> String {
    format!(
        r#"{{"{conv}":{{"text":{{"text":"{text}","styles":[],"mentions":[]}},"quote":null,"time":1}}}}"#
    )
}

#[test]
fn drafts_change_over_and_are_not_lost_without_the_key() {
    let d = tempfile::tempdir().unwrap();
    let path = draft_store::path(d.path(), "7").unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, draft("u:1", "secret one")).unwrap();

    lock_with(d.path(), Some(1));
    let drafts = draft_store::load(d.path(), "7");
    assert_eq!(drafts.len(), 1);
    draft_store::save(d.path(), "7", &drafts);
    assert!(!path.exists());
    assert!(!text_on_disk(d.path(), "secret"));
    assert_eq!(draft_store::load(d.path(), "7"), drafts);
    let sealed = fs::read(sealed_path(&path)).unwrap();

    for key in [None, Some(2)] {
        lock_with(d.path(), key);
        assert!(draft_store::load(d.path(), "7").is_empty());
        assert_eq!(fs::read(sealed_path(&path)).unwrap(), sealed);
    }
    // Written without the key, then with it again: both are there.
    lock_with(d.path(), None);
    fs::write(&path, draft("u:2", "plain two")).unwrap();
    lock_with(d.path(), Some(1));
    assert_eq!(draft_store::load(d.path(), "7").len(), 2);
    lock_with(d.path(), None);
}

#[test]
fn the_queue_changes_over_and_is_left_alone_without_the_key() {
    let d = tempfile::tempdir().unwrap();
    let path = outbox_store::path(d.path(), "7").unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, QUEUE).unwrap();

    lock_with(d.path(), Some(1));
    let items = outbox_store::read(d.path(), "7").unwrap();
    assert_eq!(items.len(), 1);
    outbox_store::save_ok(d.path(), "7", &items);
    assert!(!path.exists());
    assert!(!text_on_disk(d.path(), "secret"));
    assert_eq!(outbox_store::read(d.path(), "7").unwrap().len(), 1);

    lock_with(d.path(), None);
    assert!(outbox_store::read(d.path(), "7").is_err());
    assert!(sealed_path(&path).exists());

    // Emptied with the key: nothing of it is left to be sent again.
    lock_with(d.path(), Some(1));
    outbox_store::save_ok(d.path(), "7", &[]);
    assert!(!path.exists() && !sealed_path(&path).exists());
    lock_with(d.path(), None);
}
