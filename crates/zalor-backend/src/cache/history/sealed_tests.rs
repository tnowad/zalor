//! The history sealed with a key: changing over, interruptions, damage, a missing or wrong key.
//! Keys are made up here; no secret store is used.

use zalo_client::at_rest::{self, DataKey};
use zalor_model::Timestamp;

use super::archive::export;
use super::tests::{all, conv, files, id, msg, on_disk, open, put, put_in};
use super::*;

const NOW: i64 = 0;

fn lock_with(dir: &Path, key: Option<u8>) {
    at_rest::set_key(dir, "me", key.map(|k| DataKey::new([k; 32])));
}

fn filled(dir: &Path, count: u32) -> Vec<String> {
    let ops: Vec<_> = (1000..1000 + count)
        .map(|n| put(n, &format!("secret {n}")))
        .collect();
    open(dir).apply(&ops).unwrap();
    all(&open(dir))
}

fn extensions(dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = files(dir)
        .iter()
        .filter_map(|f| f.extension().map(|x| x.to_string_lossy().into_owned()))
        .filter(|x| x != "tmp")
        .collect();
    found.sort();
    found.dedup();
    found
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all: Vec<_> = files(dir)
        .into_iter()
        .filter(|f| {
            f.extension()
                .is_some_and(|x| x == "sseg" || x == "s" || x == "sidx")
        })
        .map(|f| {
            let bytes = fs::read(&f).unwrap();
            (f, bytes)
        })
        .collect();
    all.sort();
    all
}

#[test]
fn changing_over_keeps_every_message_and_leaves_no_text() {
    let d = tempfile::tempdir().unwrap();
    let before = filled(d.path(), 1200);
    open(d.path())
        .apply(&[HistoryOp::Delete {
            conv: conv(),
            msg: id(1000),
        }])
        .unwrap();
    open(d.path()).build_index(&mut no_pause).unwrap();
    assert!(on_disk(d.path(), "secret 1001"));

    lock_with(d.path(), Some(1));
    let history = open(d.path());
    history.encrypt_all(&mut no_pause).unwrap();
    assert!(!on_disk(d.path(), "secret"));
    assert!(
        !extensions(d.path())
            .iter()
            .any(|x| x == "seg" || x == "idx")
    );
    assert_eq!(all(&history), before[1..]);
    history.build_index(&mut no_pause).unwrap();
    assert!(extensions(d.path()).iter().any(|x| x == "sidx"));
    assert!(!on_disk(d.path(), "secret"));

    // What was deleted stays deleted, and writing goes on.
    history
        .apply(&[put(1000, "secret again"), put(5000, "secret new")])
        .unwrap();
    let got = all(&history);
    assert_eq!(got.len(), before.len());
    assert_eq!(got.last().unwrap(), "secret new");
    assert!(!on_disk(d.path(), "secret"));
    lock_with(d.path(), None);
}

#[test]
fn an_interruption_at_any_step_loses_nothing() {
    let d = tempfile::tempdir().unwrap();
    let before = filled(d.path(), 1100);
    let plain: Vec<_> = files(d.path())
        .into_iter()
        .map(|f| {
            let bytes = fs::read(&f).unwrap();
            (f, bytes)
        })
        .collect();
    for steps in 0.. {
        assert!(steps < 500, "it never finishes");
        // The history as it was before the change.
        let d2 = tempfile::tempdir().unwrap();
        for (path, bytes) in &plain {
            let to = d2.path().join(path.strip_prefix(d.path()).unwrap());
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::write(to, bytes).unwrap();
        }
        lock_with(d2.path(), Some(1));
        let history = open(d2.path());
        fault::after(Some(steps));
        let done = history.encrypt_all(&mut no_pause);
        // A full disk: reading still shows everything.
        fault::after(Some(0));
        assert_eq!(all(&history), before, "read while full, step {steps}");
        fault::after(None);
        assert_eq!(all(&history), before, "read after, step {steps}");
        history.encrypt_all(&mut no_pause).unwrap();
        assert_eq!(all(&history), before, "finished, step {steps}");
        assert!(!on_disk(d2.path(), "secret"), "step {steps}");
        lock_with(d2.path(), None);
        if done.is_ok() {
            break;
        }
    }
}

#[test]
fn without_the_key_and_with_a_wrong_one_the_sealed_files_are_left_alone() {
    let d = tempfile::tempdir().unwrap();
    lock_with(d.path(), Some(1));
    let before = filled(d.path(), 700);
    let kept = snapshot(d.path());
    assert!(!kept.is_empty());

    lock_with(d.path(), Some(2));
    let history = open(d.path());
    assert!(
        history
            .page(&conv(), None, 10, NOW)
            .unwrap()
            .messages
            .is_empty()
    );
    // Kept beside the sealed files, never over them.
    history.apply(&[put(9000, "other")]).unwrap();
    let _ = history.enforce(Limits::default(), NOW);
    let _ = history.encrypt_all(&mut no_pause);
    assert_eq!(snapshot(d.path()), kept);

    lock_with(d.path(), None);
    let history = open(d.path());
    let _ = history.page(&conv(), None, 10, NOW).unwrap();
    let _ = history.enforce(Limits::default(), NOW);
    let _ = history.build_index(&mut no_pause);
    assert_eq!(snapshot(d.path()), kept);

    lock_with(d.path(), Some(1));
    let got = all(&open(d.path()));
    assert_eq!(got[..before.len()], before);
    assert_eq!(got[before.len()..], ["other"]);
    lock_with(d.path(), None);
}

#[test]
fn what_was_written_without_the_key_is_taken_in_later() {
    let d = tempfile::tempdir().unwrap();
    lock_with(d.path(), Some(1));
    let other = ConvId::new("u:2");
    let history = open(d.path());
    history
        .apply(&[
            put(1, "secret one"),
            put(2, "secret two"),
            put(3, "secret three"),
            put_in(&other, msg(4, 40, "secret other")),
        ])
        .unwrap();

    // The secret store is locked: a new message, a recall, a removal and a deleted chat.
    lock_with(d.path(), None);
    open(d.path())
        .apply(&[
            put(5, "plain five"),
            HistoryOp::Recall {
                conv: conv(),
                msg: id(1),
            },
            HistoryOp::Delete {
                conv: conv(),
                msg: id(2),
            },
            HistoryOp::React {
                conv: conv(),
                msg: id(3),
                user: UserId::new("an"),
                icon: Some("/-heart".into()),
                action: None,
            },
            HistoryOp::DropChat {
                conv: other.clone(),
                up_to: Timestamp(100),
            },
        ])
        .unwrap();

    lock_with(d.path(), Some(1));
    let history = open(d.path());
    let got = history.page(&conv(), None, 100, NOW).unwrap().messages;
    let ids: Vec<_> = got.iter().map(|m| m.server_id.clone()).collect();
    // The recall and the reaction waited for the key; the removal left nothing.
    assert_eq!(ids, [id(1), id(3), id(5)]);
    assert_eq!(got[0].body, MessageBody::Recalled);
    assert_ne!(got[1].reactions, Reactions::default());
    assert!(
        history
            .page(&other, None, 100, NOW)
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(!on_disk(d.path(), "plain five"));
    assert!(!on_disk(d.path(), "secret"));
    lock_with(d.path(), None);
}

#[test]
fn a_damaged_record_costs_only_itself() {
    let d = tempfile::tempdir().unwrap();
    lock_with(d.path(), Some(1));
    let history = open(d.path());
    history.apply(&[put(1, "one")]).unwrap();
    history.apply(&[put(2, "two")]).unwrap();
    history.apply(&[put(3, "three")]).unwrap();
    let segment = files(d.path())
        .into_iter()
        .find(|f| f.extension().is_some_and(|x| x == "sseg"))
        .unwrap();
    let mut bytes = fs::read(&segment).unwrap();
    // In the last record.
    let at = bytes.len() - 3;
    bytes[at] ^= 1;
    fs::write(&segment, bytes).unwrap();
    assert_eq!(all(&history), ["one", "two"]);
    history.apply(&[put(4, "four")]).unwrap();
    assert_eq!(all(&history), ["one", "two", "four"]);
    lock_with(d.path(), None);
}

#[test]
fn writing_while_it_changes_over_loses_nothing() {
    let d = tempfile::tempdir().unwrap();
    filled(d.path(), 1500);
    lock_with(d.path(), Some(1));
    std::thread::scope(|scope| {
        scope.spawn(|| open(d.path()).encrypt_all(&mut no_pause).unwrap());
        scope.spawn(|| {
            for n in 0..40 {
                open(d.path())
                    .apply(&[put(8000 + n, &format!("secret late {n}"))])
                    .unwrap();
            }
        });
    });
    let history = open(d.path());
    history.encrypt_all(&mut no_pause).unwrap();
    assert_eq!(all(&history).len(), 1540);
    assert!(!on_disk(d.path(), "secret"));
    lock_with(d.path(), None);
}

#[test]
fn without_the_key_nothing_passes_for_done_and_delete_history_still_deletes() {
    let d = tempfile::tempdir().unwrap();
    lock_with(d.path(), Some(1));
    filled(d.path(), 20);
    for key in [None, Some(2)] {
        lock_with(d.path(), key);
        let history = open(d.path());
        assert_eq!(history.convs().unwrap().1, Unread(1));
        assert!(history.messages_size() > 0);
        assert!(export(d.path(), "me", 1 << 20).is_err());
        assert!(history.removed_from(&mut no_pause).is_err());
        assert!(history.conv_unreadable(&conv()).unwrap());
        // What comes now is kept beside, and read.
        history.apply(&[put(9000, "beside")]).unwrap();
        assert_eq!(all(&history), ["beside"]);
    }
    lock_with(d.path(), None);
    let history = open(d.path());
    history.remove_unread(i64::MAX / 2_000_000).unwrap();
    assert!(!extensions(d.path()).iter().any(|x| x == "sseg" || x == "s"));
    lock_with(d.path(), Some(1));
    assert_eq!(history.convs().unwrap().1, Unread(0));
    lock_with(d.path(), None);
}
