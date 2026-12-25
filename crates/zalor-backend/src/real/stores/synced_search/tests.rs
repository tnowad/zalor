use std::fs;

use zalo_client::sync2::{SyncResult, SyncedConversation, SyncedMessage};
use zalor_model::search::Query;
use zalor_model::search_filter::Filter;
use zalor_model::{ConvId, Timestamp};

use super::*;

fn sync(root: &Path, uid: &str, thread: &str, texts: &[&str]) {
    let messages: Vec<SyncedMessage> = texts
        .iter()
        .zip(1..)
        .map(|(text, n): (&&str, u64)| SyncedMessage {
            msg_id: n.to_string(),
            cli_msg_id: n.to_string(),
            uid_from: Some(thread.into()),
            sender_gid: String::new(),
            ts: n * 10,
            msg_type: 1,
            status: 4,
            content: (*text).into(),
            meta: None,
        })
        .collect();
    let result = SyncResult {
        conversations: vec![SyncedConversation {
            partition: String::new(),
            global_id: String::new(),
            group: false,
            thread_id: Some(thread.into()),
            last_ts: 100,
            last_msg_id: "0".into(),
            responded_by_me: true,
            messages,
        }],
        ..SyncResult::default()
    };
    HistoryStore::open(HistoryStore::dir_in(root, uid))
        .save(&result, 1)
        .unwrap();
}

fn found(root: &Path, uid: &str, words: &str, filter: &Filter) -> Vec<i64> {
    let query = Query::new(words).unwrap();
    let wanted = Wanted {
        query: &query,
        filter,
        limit: 10,
        now: 1,
        phrase: None,
        all: false,
    };
    let found = search(root, uid, &wanted, &mut || Ok(())).unwrap();
    found.hits.iter().map(|m| m.message.ts.millis()).collect()
}

fn signatures(root: &Path, uid: &str) -> usize {
    files(root, uid, "idx").unwrap().len()
}

#[test]
fn the_synced_copy_is_found_through_its_signatures() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    sync(root, "me", "7", &["Báo cáo một", "khác", "bao cao hai"]);
    sync(root, "me", "8", &["báo cáo ba"]);
    sync(root, "other", "7", &["không liên quan"]);
    let all = Filter::default();
    // Without signatures, then with them: the same.
    for _ in 0..2 {
        assert_eq!(found(root, "me", "bao cao", &all), [30, 10, 10]);
        assert!(found(root, "me", "khongco", &all).is_empty());
        assert_eq!(signatures(root, "me"), 2);
    }
    assert!(found(root, "other", "bao cao", &all).is_empty());
    let hidden = Filter {
        exclude: vec![ConvId::new("u:7")],
        ..Filter::default()
    };
    assert_eq!(found(root, "me", "bao cao", &hidden), [10]);
    let late = Filter {
        from: Some(Timestamp(20)),
        ..Filter::default()
    };
    assert_eq!(found(root, "me", "bao cao", &late), [30]);
}

#[test]
fn what_leaves_the_synced_copy_leaves_its_signature() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    sync(
        root,
        "me",
        "7",
        &["recalledword", "deletedword", "keptword"],
    );
    let all = Filter::default();
    let store = HistoryStore::open(HistoryStore::dir_in(root, "me"));
    assert_eq!(build(root, "me", &mut || Ok(())).unwrap(), 1);
    assert!(store.retract(false, "7", "1", true).unwrap());
    assert_eq!(signatures(root, "me"), 0);
    assert!(found(root, "me", "recalledword", &all).is_empty());
    assert_eq!(store.remove(false, "7", &["2".into()], 0).unwrap(), 1);
    assert_eq!(signatures(root, "me"), 0);
    assert!(found(root, "me", "deletedword", &all).is_empty());
    assert_eq!(found(root, "me", "keptword", &all), [30]);
    // Everything up to now: the chat was deleted.
    store.forget_until(1_000).unwrap();
    assert_eq!(signatures(root, "me"), 0);
    assert!(found(root, "me", "keptword", &all).is_empty());
}

#[test]
fn the_old_index_and_the_signatures_are_forgotten_together() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    sync(root, "me", "7", &["words"]);
    build(root, "me", &mut || Ok(())).unwrap();
    let old = legacy_path(root, "me").unwrap();
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, "words").unwrap();
    assert_eq!(legacy_path(root, "../x"), None);
    forget(root, "me").unwrap();
    assert!(!old.exists());
    assert_eq!(signatures(root, "me"), 0);
}

#[test]
fn the_old_index_goes_for_every_account_and_only_its_files() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("search-index");
    fs::create_dir_all(folder.join("9.json")).unwrap();
    for name in ["1.json", "2.json", "3.json.tmp", "notes.txt", "a.b.json"] {
        fs::write(folder.join(name), "words").unwrap();
    }
    crate::real::scrub::at_start(dir.path(), "1");
    let mut left: Vec<String> = fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["9.json", "a.b.json", "notes.txt"]);
}

fn lock_with(root: &Path, key: Option<u8>) {
    let key = key.map(|k| zalo_client::at_rest::DataKey::new([k; 32]));
    zalo_client::at_rest::set_key(root, "me", key);
}

fn on_disk(root: &Path, needle: &str) -> bool {
    let dir = HistoryStore::dir_in(root, "me");
    fs::read_dir(dir)
        .unwrap()
        .any(|e| String::from_utf8_lossy(&fs::read(e.unwrap().path()).unwrap()).contains(needle))
}

#[test]
fn the_synced_copy_is_sealed_found_and_left_alone_without_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let all = Filter::default();
    sync(root, "me", "7", &["secret mot", "secret hai"]);
    build(root, "me", &mut || Ok(())).unwrap();

    lock_with(root, Some(1));
    let store = HistoryStore::open(HistoryStore::dir_in(root, "me"));
    store.encrypt_all(|| Ok(())).unwrap();
    assert!(!on_disk(root, "secret"));
    for _ in 0..2 {
        assert_eq!(found(root, "me", "secret", &all), [20, 10]);
        assert!(!on_disk(root, "secret"));
    }
    assert_eq!(store.list().unwrap().conversations.len(), 1);

    for wrong in [None, Some(2)] {
        lock_with(root, wrong);
        let listed = store.list().unwrap();
        assert_eq!(listed.unread, 1, "{wrong:?}");
        assert!(store.load(false, "7").is_err());
        assert!(store.remove(false, "7", &["1".into()], 0).is_err());
        assert!(found(root, "me", "secret", &all).is_empty());
    }
    // A sync without the key goes beside, and the two are one with it.
    sync(root, "me", "7", &["secret mot", "secret hai", "secret ba"]);
    lock_with(root, Some(1));
    assert_eq!(found(root, "me", "secret", &all), [30, 20, 10]);
    store.encrypt_all(|| Ok(())).unwrap();
    assert!(!on_disk(root, "secret"));

    // Delete history needs no key.
    lock_with(root, None);
    store.forget_until(u64::MAX / 4_000_000).unwrap();
    assert!(!HistoryStore::dir_in(root, "me").exists());
    lock_with(root, None);
}
