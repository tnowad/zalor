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
    let drafts = draft_store::load(d.path(), "7").map;
    assert_eq!(drafts.len(), 1);
    draft_store::save(d.path(), "7", &drafts, false);
    assert!(!path.exists());
    assert!(!text_on_disk(d.path(), "secret"));
    assert_eq!(draft_store::load(d.path(), "7").map, drafts);
    let sealed = fs::read(sealed_path(&path)).unwrap();

    for key in [None, Some(2)] {
        lock_with(d.path(), key);
        assert!(draft_store::load(d.path(), "7").map.is_empty());
        assert_eq!(fs::read(sealed_path(&path)).unwrap(), sealed);
    }
    // Written without the key, then with it again: both are there.
    lock_with(d.path(), None);
    fs::write(&path, draft("u:2", "plain two")).unwrap();
    lock_with(d.path(), Some(1));
    assert_eq!(draft_store::load(d.path(), "7").map.len(), 2);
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

    // Locked: what waits sealed is not seen; what is queued meanwhile survives a restart.
    let sealed = fs::read(sealed_path(&path)).unwrap();
    lock_with(d.path(), None);
    assert!(outbox_store::unread(d.path(), "7"));
    assert!(outbox_store::read(d.path(), "7").unwrap().is_empty());
    let mut later = items.clone();
    later[0].ids = vec![99];
    outbox_store::save_ok(d.path(), "7", &later);
    assert_eq!(outbox_store::read(d.path(), "7").unwrap()[0].ids, [99]);
    // Emptying it does not touch the sealed queue.
    outbox_store::save_ok(d.path(), "7", &[]);
    assert_eq!(fs::read(sealed_path(&path)).unwrap(), sealed);
    outbox_store::save_ok(d.path(), "7", &later);

    // With the key they are one, and what waited is for the user to send.
    lock_with(d.path(), Some(1));
    let both = outbox_store::read(d.path(), "7").unwrap();
    assert_eq!(both.len(), 2);
    assert_eq!(both[1].state, outbox_store::Saved::Held);

    // Emptied with the key: nothing of it is left to be sent again.
    lock_with(d.path(), Some(1));
    outbox_store::save_ok(d.path(), "7", &[]);
    assert!(!path.exists() && !sealed_path(&path).exists());
    lock_with(d.path(), None);
}

/// The key arrives while the app runs, after the queue was read without it: what is written
/// from then on has not seen the sealed queue, and must not replace or remove it.
#[test]
fn a_late_key_does_not_write_the_queue_over_what_was_not_read() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let path = outbox_store::path(root, "7").unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    lock_with(root, Some(1));
    fs::write(&path, QUEUE).unwrap();
    let items = outbox_store::read(root, "7").unwrap();
    outbox_store::save_ok(root, "7", &items);
    let chosen = std::collections::HashMap::from([(zalor_model::ConvId::new("u:1"), (60_000, 1))]);
    outbox_store::save_choices(root, "7", &chosen);
    let times = outbox_store::choices_path(root, "7").unwrap();
    let sealed = [sealed_path(&path), sealed_path(&times)].map(|p| fs::read(p).unwrap());

    lock_with(root, None);
    assert!(outbox_store::read(root, "7").unwrap().is_empty());
    assert!(outbox_store::read_choices(root, "7").is_empty());
    assert!(outbox_store::behind(root, "7").is_none());

    lock_with(root, Some(1));
    let mut newer = items.clone();
    newer[0].ids = vec![99];
    outbox_store::save_ok(root, "7", &newer);
    outbox_store::save_ok(root, "7", &[]);
    outbox_store::save_choices(root, "7", &outbox_store::Choices::new());
    assert_eq!(
        [sealed_path(&path), sealed_path(&times)].map(|p| fs::read(p).unwrap()),
        sealed
    );

    // Taken in, then written whole.
    let late = outbox_store::behind(root, "7").unwrap();
    assert_eq!(late[0].ids, [1]);
    assert_eq!(outbox_store::choices_behind(root, "7").unwrap(), chosen);
    outbox_store::seen(root, "7");
    outbox_store::save_ok(root, "7", &late);
    assert_eq!(outbox_store::read(root, "7").unwrap()[0].ids, [1]);
    assert!(!path.exists());
    lock_with(root, None);
}

fn typed(text: &str) -> zalor_model::StoredDraft {
    let json = draft("x", text);
    serde_json::from_str::<std::collections::BTreeMap<String, _>>(&json)
        .unwrap()
        .remove("x")
        .unwrap()
}

fn with_picture(text: &str) -> zalor_model::StoredDraft {
    let mut d = typed(text);
    d.images.push(zalor_model::DraftImage::new(
        1,
        1,
        vec![9, 8, 7, 255].into(),
    ));
    d
}

/// The key comes after the drafts were loaded without it: 20 s or minutes late is the same to
/// the store. Nothing typed before or after is lost, pictures included.
#[tokio::test]
async fn a_key_that_comes_late_costs_no_draft() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().to_owned();
    lock_with(&root, Some(1));
    let old = [("u:1".to_owned(), with_picture("secret old"))].into();
    draft_store::save(&root, "7", &old, false);

    for wrong in [None, Some(2)] {
        lock_with(&root, wrong);
        draft_store::save(&root, "7", &std::collections::BTreeMap::default(), false);
        lock_with(&root, Some(1));
        draft_store::save(&root, "7", &old, false);
        lock_with(&root, wrong);
        let loaded = draft_store::load(&root, "7");
        assert!(loaded.unreadable && loaded.map.is_empty());
        // Typed, and cleared again, without the key.
        let store = draft_store::Store::with(loaded);
        let writer = store.writer();
        let conv = zalor_model::ConvId::new("u:2");
        store.set(Some(root.clone()), "7", &conv, Some(typed("meanwhile")));
        store.set(Some(root.clone()), "7", &conv, None);
        store.set(Some(root.clone()), "7", &conv, Some(typed("meanwhile")));
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        drop(writer);

        // The key arrives during the sign-in; the next change joins the two.
        lock_with(&root, Some(1));
        let third = zalor_model::ConvId::new("u:3");
        store.set(Some(root.clone()), "7", &third, Some(typed("after")));
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let all = draft_store::load(&root, "7").map;
        assert_eq!(all.len(), 3, "{wrong:?}");
        let older = all["u:1"].older.as_ref().unwrap();
        assert_eq!(older.images[0].rgba.as_ref(), [9, 8, 7, 255]);
    }
    lock_with(&root, None);
}

/// Typing into a chat whose sealed draft was never shown, and erasing it again, keeps that
/// draft beside; only dropping it removes it.
#[tokio::test]
async fn a_draft_nobody_saw_is_not_written_over() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().to_owned();
    let conv = zalor_model::ConvId::new("u:1");
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(200));
    lock_with(&root, Some(1));
    let old = [("u:1".to_owned(), typed("secret old"))].into();
    draft_store::save(&root, "7", &old, false);

    lock_with(&root, None);
    let store = draft_store::Store::with(draft_store::load(&root, "7"));
    let found = store.set(Some(root.clone()), "7", &conv, Some(typed("new")));
    assert!(found.is_empty());
    lock_with(&root, Some(1));
    assert_eq!(store.recover(&root, "7").len(), 1);
    store.set(Some(root.clone()), "7", &conv, None);
    store.set(Some(root.clone()), "7", &conv, Some(typed("newer")));
    pause().await;
    let kept = draft_store::load(&root, "7").map;
    assert_eq!(kept["u:1"].text.text, "newer");
    assert_eq!(kept["u:1"].older.as_ref().unwrap().text.text, "secret old");
    store.drop_older(Some(root.clone()), "7", &conv);
    pause().await;
    assert!(draft_store::load(&root, "7").map["u:1"].older.is_none());

    // The same when the key is there only at the next start.
    lock_with(&root, None);
    let store = draft_store::Store::with(draft_store::load(&root, "7"));
    store.set(Some(root.clone()), "7", &conv, Some(typed("unkeyed")));
    pause().await;
    lock_with(&root, Some(1));
    let kept = draft_store::load(&root, "7").map;
    assert_eq!(kept["u:1"].text.text, "unkeyed");
    assert_eq!(kept["u:1"].older.as_ref().unwrap().text.text, "newer");
    lock_with(&root, None);
}

#[test]
fn a_backup_holds_the_drafts_and_their_pictures_or_fails() {
    let d = tempfile::tempdir().unwrap();
    lock_with(d.path(), Some(1));
    let drafts = [("u:1".to_owned(), with_picture("secret words"))].into();
    draft_store::save(d.path(), "7", &drafts, false);
    let dirs = crate::backup::archive::Dirs {
        data: Some(d.path().to_owned()),
        config: None,
    };
    let files = crate::backup::archive::collect_files(&dirs, "7").unwrap();
    assert_eq!(files.len(), 2);
    assert!(String::from_utf8_lossy(&files[0].1).contains("secret words"));
    assert!(files[1].0.starts_with("drafts/7/"));
    assert!(crate::backup::archive::place_of(&files[1].0).is_some());

    lock_with(d.path(), None);
    assert!(crate::backup::archive::collect_files(&dirs, "7").is_err());
}

/// A kill at each step of the change of a draft or queue file: plain written, then sealed
/// written and read back, then plain removed, with a half-written temporary file beside.
#[test]
fn a_kill_at_any_step_of_the_change_keeps_drafts_and_queue() {
    let d = tempfile::tempdir().unwrap();
    let drafts = draft_store::path(d.path(), "7").unwrap();
    let queue = outbox_store::path(d.path(), "7").unwrap();
    fs::create_dir_all(drafts.parent().unwrap()).unwrap();
    fs::create_dir_all(queue.parent().unwrap()).unwrap();
    let plain = [
        (drafts.clone(), draft("u:1", "secret one")),
        (queue.clone(), QUEUE.to_owned()),
    ];
    let check = || {
        assert_eq!(draft_store::load(d.path(), "7").map.len(), 1);
        let items = outbox_store::read(d.path(), "7").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].state, outbox_store::Saved::Waiting);
    };
    lock_with(d.path(), Some(1));
    // Before the sealed file, and in the middle of writing it.
    for (path, words) in &plain {
        fs::write(path, words).unwrap();
        let mut half = sealed_path(path).into_os_string();
        half.push(".tmp");
        fs::write(half, b"zalor-rest-1\nhalf").unwrap();
    }
    check();
    // Both forms there, the plain one not yet removed.
    let _ = draft_store::load_and_seal(d.path(), "7");
    outbox_store::save_ok(d.path(), "7", &outbox_store::read(d.path(), "7").unwrap());
    for (path, _) in &plain {
        assert!(sealed_path(path).exists() && !path.exists());
    }
    check();
    let kept = draft_store::load(d.path(), "7").map;
    fs::write(&drafts, serde_json::to_vec(&kept).unwrap()).unwrap();
    let items = outbox_store::read(d.path(), "7").unwrap();
    fs::write(&queue, serde_json::to_vec(&items).unwrap()).unwrap();
    check();
    lock_with(d.path(), None);
}
