use std::fs;

use zalo_client::sync2::{SyncResult, SyncedConversation, SyncedMessage};
use zalor_model::search::Query;
use zalor_model::{HistoryOp, IncomingMessage, MessageBody, MsgId, Reactions, Timestamp, UserId};

use super::*;
use crate::real::stores::synced_search;

fn synced(id: u64, ts: u64, text: &str, ttl: i64) -> SyncedMessage {
    SyncedMessage {
        msg_id: id.to_string(),
        cli_msg_id: id.to_string(),
        uid_from: Some("u9".into()),
        sender_gid: String::new(),
        ts,
        msg_type: 1,
        status: 4,
        content: text.into(),
        meta: (ttl > 0).then(|| serde_json::json!({ "ttl": ttl })),
    }
}

fn sync(root: &Path, uid: &str, messages: Vec<SyncedMessage>) {
    let conv = SyncedConversation {
        partition: "oneone/G".into(),
        global_id: "G".into(),
        group: false,
        thread_id: Some("u9".into()),
        last_ts: messages.iter().map(|m| m.ts).max().unwrap_or(0),
        last_msg_id: "0".into(),
        responded_by_me: true,
        messages,
    };
    let result = SyncResult {
        conversations: vec![conv],
        ..SyncResult::default()
    };
    HistoryStore::open(HistoryStore::dir_in(root, uid))
        .save(&result, 1)
        .unwrap();
}

/// The signatures beside the synced copy.
fn index(root: &Path, uid: &str) {
    let files = crate::cache::files(root);
    let (made, _) = files.with_pauses(|pause| synced_search::build(root, uid, pause));
    assert!(made.unwrap() > 0);
}

/// How many synced messages a search for `words` finds.
fn found(root: &Path, uid: &str, words: &str) -> usize {
    let query = Query::new(words).unwrap();
    let filter = zalor_model::search_filter::Filter::default();
    let wanted = crate::cache::history::Wanted {
        query: &query,
        filter: &filter,
        limit: 10,
        now: 1,
        phrase: None,
        all: false,
    };
    let files = crate::cache::files(root);
    let (found, _) = files.with_pauses(|pause| synced_search::search(root, uid, &wanted, pause));
    found.unwrap().hits.len()
}

/// Whether `needle` is in any file below `dir`.
fn on_disk(dir: &Path, needle: &str) -> bool {
    fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let path = e.path();
        if path.is_dir() {
            on_disk(&path, needle)
        } else {
            String::from_utf8_lossy(&fs::read(path).unwrap()).contains(needle)
        }
    })
}

fn put(id: u64, ts: i64, text: &str, ttl: i64) -> HistoryOp {
    HistoryOp::Put {
        conv: ConvId::new("u:u9"),
        message: Box::new(IncomingMessage {
            server_id: MsgId::new(id.to_string()),
            local_id: None,
            sender: UserId::new("u9"),
            ts: Timestamp(ts),
            body: MessageBody::Text(text.into()),
            reactions: Reactions::default(),
        }),
        ttl,
        plain: false,
    }
}

#[test]
fn recalled_and_deleted_text_leaves_the_synced_copy_and_the_search_index() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let uid = "scrubbed";
    let rows = || {
        vec![
            synced(1, 10, "recalled-text", 0),
            synced(2, 20, "deleted-text", 0),
            synced(3, 30, "kept-text", 0),
        ]
    };
    sync(root, uid, rows());
    index(root, uid);
    let history = History::open(root, uid).unwrap();
    let conv = ConvId::new("u:u9");
    history
        .apply(&[
            HistoryOp::Recall {
                conv: conv.clone(),
                msg: MsgId::new("1"),
            },
            HistoryOp::Delete {
                conv: conv.clone(),
                msg: MsgId::new("2"),
            },
        ])
        .unwrap();
    assert!(removed(root, uid, std::slice::from_ref(&conv)));
    for gone in ["recalled-text", "deleted-text"] {
        assert!(!on_disk(root, gone), "{gone}");
    }
    assert!(on_disk(root, "kept-text"));
    assert_eq!(found(root, uid, "text"), 1);
    assert_eq!(found(root, uid, "recalled"), 0);

    // The phone still has them.
    sync(root, uid, rows());
    assert!(on_disk(root, "deleted-text"));
    assert!(removed(root, uid, std::slice::from_ref(&conv)));
    assert!(!on_disk(root, "deleted-text") && !on_disk(root, "recalled-text"));

    history
        .apply(&[HistoryOp::DropChat {
            conv: conv.clone(),
            up_to: Timestamp(30),
        }])
        .unwrap();
    assert!(removed(root, uid, std::slice::from_ref(&conv)));
    assert!(!on_disk(root, "kept-text"));
}

#[test]
fn a_start_removes_what_expired_and_what_an_earlier_run_left() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let uid = "started";
    sync(
        root,
        uid,
        vec![
            synced(1, 10, "expired-synced", 1),
            synced(2, 20, "deleted-before", 0),
            synced(3, 30, "kept-text", 0),
        ],
    );
    index(root, uid);
    // The old index held every synced text.
    let old = synced_search::legacy_path(root, uid).unwrap();
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, "expired-synced kept-text").unwrap();
    let history = History::open(root, uid).unwrap();
    history
        .apply(&[
            put(4, 40, "expired-here", 1),
            HistoryOp::Delete {
                conv: ConvId::new("u:u9"),
                msg: MsgId::new("2"),
            },
        ])
        .unwrap();
    assert!(on_disk(root, "expired-here"));
    at_start(root, uid);
    for gone in ["expired-synced", "expired-here", "deleted-before"] {
        assert!(!on_disk(root, gone), "{gone}");
    }
    assert!(on_disk(root, "kept-text"));
    assert!(!old.exists());
}
