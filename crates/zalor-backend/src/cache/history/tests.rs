use std::fs;
use std::path::{Path, PathBuf};

use zalor_model::storage::HistoryKeep;
use zalor_model::{Reactions, Timestamp, UserId};

use super::codec::META;
use super::*;

pub(super) fn conv() -> ConvId {
    ConvId::new("u:1")
}

pub(super) fn msg(id: u32, ts: i64, text: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(id.to_string()),
        local_id: None,
        sender: UserId::new("1"),
        ts: Timestamp(ts),
        body: MessageBody::Text(text.to_owned()),
        reactions: Reactions::default(),
    }
}

pub(super) fn put_in(conv: &ConvId, m: IncomingMessage) -> HistoryOp {
    HistoryOp::Put {
        conv: conv.clone(),
        message: Box::new(m),
        ttl: 0,
        plain: false,
    }
}

pub(super) fn put(id: u32, text: &str) -> HistoryOp {
    put_in(&conv(), msg(id, i64::from(id) * 10, text))
}

pub(super) fn id(n: u32) -> MsgId {
    MsgId::new(n.to_string())
}

pub(super) fn open(dir: &Path) -> History {
    History::open(dir, "me").unwrap()
}

fn texts(page: &Page) -> Vec<String> {
    page.messages
        .iter()
        .map(|m| m.body.preview_text())
        .collect()
}

pub(super) fn all(history: &History) -> Vec<String> {
    texts(&history.page(&conv(), None, 100_000, 0).unwrap())
}

/// Every file of the history.
pub(super) fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().unwrap().is_dir() {
            out.extend(files(&entry.path()));
        } else {
            out.push(entry.path());
        }
    }
    out
}

pub(super) fn on_disk(dir: &Path, needle: &str) -> bool {
    files(dir)
        .iter()
        .any(|f| String::from_utf8_lossy(&fs::read(f).unwrap()).contains(needle))
}

fn segments(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = files(dir)
        .into_iter()
        .filter(|f| f.extension().is_some_and(|x| x == "seg"))
        .collect();
    found.sort();
    found
}

#[test]
fn pages_back_through_many_segments_and_applying_twice_changes_nothing() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    let ops: Vec<_> = (1000..2600).map(|n| put(n, &format!("t{n}"))).collect();
    history.apply(&ops).unwrap();
    assert!(segments(d.path()).len() > 2);
    let sizes = |d: &Path| {
        files(d)
            .iter()
            .map(|f| f.metadata().unwrap().len())
            .sum::<u64>()
    };
    let before = sizes(d.path());
    history.apply(&ops).unwrap();
    assert_eq!(sizes(d.path()), before);

    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page = history.page(&conv(), cursor.as_ref(), 70, 0).unwrap();
        cursor = page.messages.first().map(|m| m.server_id.clone());
        let mut got = texts(&page);
        got.append(&mut seen);
        seen = got;
        if !page.has_older {
            break;
        }
    }
    let want: Vec<String> = (1000..2600).map(|n| format!("t{n}")).collect();
    assert_eq!(seen, want);
}

#[test]
fn older_messages_appended_later_still_page_in_time_order() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    let newest: Vec<_> = (600..1200).map(|n| put(n, &format!("t{n}"))).collect();
    let older: Vec<_> = (100..600).rev().map(|n| put(n, &format!("t{n}"))).collect();
    history.apply(&newest).unwrap();
    history.apply(&older).unwrap();
    let page = history.page(&conv(), Some(&id(602)), 4, 0).unwrap();
    assert_eq!(texts(&page), ["t598", "t599", "t600", "t601"]);
    assert!(page.has_older);

    let until = history.until(&conv(), &id(598), Some(&id(602)), 2, 0);
    let until = until.unwrap().unwrap();
    assert_eq!(
        texts(&until),
        ["t596", "t597", "t598", "t599", "t600", "t601", "t602"]
    );
    assert!(until.has_older);
    assert!(
        history
            .until(&conv(), &id(9), None, 2, 0)
            .unwrap()
            .is_none()
    );
}

#[test]
fn edits_reach_old_segments_and_the_text_leaves_the_disk() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    let ops: Vec<_> = (1000..2000)
        .map(|n| put(n, &format!("text-{n}.")))
        .collect();
    history.apply(&ops).unwrap();
    let react = HistoryOp::React {
        conv: conv(),
        msg: id(1002),
        user: UserId::new("9"),
        icon: Some("/-heart".into()),
        action: Some("a1".into()),
    };
    history
        .apply(&[
            HistoryOp::Recall {
                conv: conv(),
                msg: id(1000),
            },
            HistoryOp::Delete {
                conv: conv(),
                msg: id(1001),
            },
            react.clone(),
            react,
        ])
        .unwrap();
    assert!(!on_disk(d.path(), "text-1000."));
    assert!(!on_disk(d.path(), "text-1001."));
    let first = history.page(&conv(), Some(&id(1003)), 10, 0).unwrap();
    assert_eq!(first.messages.len(), 2);
    assert_eq!(first.messages[0].body, MessageBody::Recalled);
    let mut wanted = Reactions::default();
    wanted.add("/-heart", &UserId::new("9"), 1);
    wanted.note_applied("a1");
    assert_eq!(first.messages[1].reactions, wanted, "counted once");

    // A copy from elsewhere neither brings back what was removed nor takes the reaction.
    history
        .apply(&[
            put(1000, "text-1000."),
            put(1001, "text-1001."),
            put(1002, "text-1002."),
        ])
        .unwrap();
    assert!(!on_disk(d.path(), "text-1000."));
    assert!(!on_disk(d.path(), "text-1001."));
    let again = history.page(&conv(), Some(&id(1003)), 10, 0).unwrap();
    assert_eq!(again.messages[1].reactions, wanted);
    assert_eq!(
        history.removed(&conv()).unwrap().0,
        // The recalled one too: a copy elsewhere may still have its words.
        [id(1000), id(1001)].into_iter().collect()
    );
}

#[test]
fn a_recall_or_delete_of_a_message_not_stored_yet_holds() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history
        .apply(&[
            HistoryOp::Delete {
                conv: conv(),
                msg: id(5),
            },
            HistoryOp::Recall {
                conv: conv(),
                msg: id(6),
            },
            put(5, "deleted"),
            put(6, "recalled"),
        ])
        .unwrap();
    assert!(all(&history).is_empty());
    let mut recalled = msg(6, 60, "");
    recalled.body = MessageBody::Recalled;
    history.apply(&[put_in(&conv(), recalled)]).unwrap();
    assert_eq!(
        history.page(&conv(), None, 10, 0).unwrap().messages.len(),
        1
    );
}

#[test]
fn a_deleted_chat_goes_and_does_not_come_back_from_a_copy() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history.apply(&[put(1, "one-"), put(2, "two-")]).unwrap();
    history
        .apply(&[HistoryOp::DropChat {
            conv: conv(),
            up_to: Timestamp(20),
        }])
        .unwrap();
    assert!(!on_disk(d.path(), "one-") && !on_disk(d.path(), "two-"));
    history.apply(&[put(2, "two-"), put(3, "three")]).unwrap();
    assert_eq!(all(&history), ["three"]);
}

#[test]
fn an_interrupted_append_is_cut_off_and_a_damaged_line_keeps_the_rest() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history.apply(&[put(1, "one"), put(2, "two")]).unwrap();
    let seg = segments(d.path()).remove(0);
    let mut bytes = fs::read(&seg).unwrap();
    bytes.extend_from_slice(b"{\"M\":{\"m\":{\"server_id");
    fs::write(&seg, &bytes).unwrap();
    assert_eq!(all(&history), ["one", "two"]);
    history.apply(&[put(3, "three")]).unwrap();
    assert_eq!(all(&history), ["one", "two", "three"]);

    let text = fs::read_to_string(&seg)
        .unwrap()
        .replace("\"two\"", "\"two");
    fs::write(&seg, text).unwrap();
    assert_eq!(all(&history), ["one", "three"]);
    let aside = |d: &Path| {
        files(d)
            .iter()
            .any(|f| f.to_string_lossy().ends_with(".unreadable"))
    };
    history.apply(&[put(4, "four")]).unwrap();
    assert!(aside(d.path()), "kept aside");
    assert_eq!(all(&history), ["one", "three", "four"]);
    // It may hold what is removed now.
    history
        .apply(&[HistoryOp::Delete {
            conv: conv(),
            msg: id(1),
        }])
        .unwrap();
    assert!(!aside(d.path()));
}

#[test]
fn a_lost_meta_is_rebuilt() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history.apply(&[put(1, "one")]).unwrap();
    for file in files(d.path()) {
        if file.file_name().is_some_and(|n| n == "meta") {
            fs::remove_file(file).unwrap();
        }
    }
    assert_eq!(all(&history), ["one"]);
    let mut found = Vec::new();
    let _ = history
        .scan(0, |c, m, _| found.push((c.clone(), m.server_id.clone())))
        .unwrap();
    assert_eq!(found, [(conv(), id(1))]);
}

#[test]
fn disappearing_messages_are_not_read_and_are_removed() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history
        .apply(&[
            put(1, "stays"),
            HistoryOp::Put {
                conv: conv(),
                message: Box::new(msg(2, 1_000, "vanishes")),
                ttl: 500,
                plain: false,
            },
        ])
        .unwrap();
    assert_eq!(
        history
            .page(&conv(), None, 10, 1_499)
            .unwrap()
            .messages
            .len(),
        2
    );
    assert_eq!(
        history
            .page(&conv(), None, 10, 1_500)
            .unwrap()
            .messages
            .len(),
        1
    );
    let _ = history.enforce(Limits::default(), 1_500).unwrap();
    assert!(!on_disk(d.path(), "vanishes"));
    assert!(on_disk(d.path(), "stays"));
}

#[test]
fn limits_remove_the_oldest_first() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    let other = ConvId::new("u:2");
    let ops: Vec<_> = (1000..2000)
        .map(|n| put(n, &format!("t{n}")))
        .chain((3000..3400).map(|n| put_in(&other, msg(n, i64::from(n) * 10, "newer"))))
        .collect();
    history.apply(&ops).unwrap();
    let whole = history.size();
    let _ = history.enforce(Limits::default(), 1_000_000).unwrap();
    assert_eq!(history.size(), whole, "keep everything");

    let _ = history
        .enforce(
            Limits {
                max_bytes: whole / 2,
                max_age_ms: 0,
            },
            1_000_000,
        )
        .unwrap();
    assert!(history.size() <= whole / 2 + 4096, "{}", history.size());
    assert_eq!(
        history.page(&other, None, 1000, 0).unwrap().messages.len(),
        400
    );
    let left = all(&history);
    assert_eq!(left.last().map(String::as_str), Some("t1999"));
    // What the limit removed is not stored again.
    history.apply(&[put(1000, "t1000")]).unwrap();
    assert_eq!(all(&history), left);

    let _ = history
        .enforce(
            Limits {
                max_bytes: 0,
                max_age_ms: 1_000,
            },
            30_000,
        )
        .unwrap();
    assert!(all(&history).is_empty());
    assert_eq!(
        history.page(&other, None, 1000, 0).unwrap().messages.len(),
        400
    );
}

#[cfg(unix)]
#[test]
fn files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    open(d.path()).apply(&[put(1, "one")]).unwrap();
    for file in files(d.path()) {
        let mode = file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{}", file.display());
        let mode = file
            .parent()
            .unwrap()
            .metadata()
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}

#[test]
fn an_exported_history_is_restored_without_what_was_removed_since() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let history = History::open(from.path(), "me").unwrap();
    history
        .apply(&[put(1, "one"), put(2, "two"), put(3, "three")])
        .unwrap();
    let all = export(from.path(), "me", usize::MAX).unwrap().unwrap();
    assert!(!all.cut);
    // Only the newest fit.
    let newest = export(from.path(), "me", all.data.len() * 2 / 3)
        .unwrap()
        .unwrap();
    assert!(newest.cut);
    let text = String::from_utf8(newest.data).unwrap();
    assert!(
        text.contains("three") && !text.contains("\"one\""),
        "{text}"
    );
    assert!(export(from.path(), "other", usize::MAX).unwrap().is_none());

    let there = History::open(to.path(), "me").unwrap();
    there
        .apply(&[HistoryOp::Delete {
            conv: conv(),
            msg: MsgId::new("2"),
        }])
        .unwrap();
    let mut data = b"not a record\n".to_vec();
    data.extend_from_slice(&all.data);
    assert_eq!(import(to.path(), "me", 0, &data).unwrap(), 3);
    let back = there.page(&conv(), None, 10, 0).unwrap().messages;
    let ids: Vec<&str> = back.iter().map(|m| m.server_id.as_str()).collect();
    assert_eq!(ids, ["1", "3"]);
}

#[test]
fn a_later_change_finds_its_message_after_another_was_appended() {
    let d = tempfile::tempdir().unwrap();
    open(d.path()).apply(&[put(5, "older words")]).unwrap();
    open(d.path())
        .apply(&[
            put(900, "newer"),
            HistoryOp::Recall {
                conv: conv(),
                msg: id(5),
            },
        ])
        .unwrap();
    assert!(!on_disk(d.path(), "older words"));
    assert_eq!(all(&open(d.path())).len(), 2);
}

#[test]
fn the_not_encrypted_mark_stays_through_changes_and_export() {
    let d = tempfile::tempdir().unwrap();
    let marked = HistoryOp::Put {
        conv: conv(),
        message: Box::new(msg(1, 10, "in the clear")),
        ttl: 0,
        plain: true,
    };
    let history = open(d.path());
    history.apply(&[marked]).unwrap();
    // Another copy without the mark, then a reaction.
    history
        .apply(&[
            put(1, "in the clear"),
            HistoryOp::React {
                conv: conv(),
                msg: id(1),
                user: UserId::new("2"),
                icon: Some("/-heart".into()),
                action: None,
            },
        ])
        .unwrap();
    assert_eq!(
        history.page(&conv(), None, 10, 0).unwrap().unencrypted,
        [id(1)]
    );
    let out = export(d.path(), "me", usize::MAX).unwrap().unwrap();
    let to = tempfile::tempdir().unwrap();
    import(to.path(), "me", 0, &out.data).unwrap();
    let back = open(to.path()).page(&conv(), None, 10, 0).unwrap();
    assert_eq!(back.unencrypted, [id(1)]);
}

/// A restore of one sign-in that is still importing after the account signed out and in again
/// brings nothing into the new one.
#[test]
fn an_import_of_an_earlier_sign_in_writes_nothing() {
    let from = tempfile::tempdir().unwrap();
    open(from.path()).apply(&[put(1, "earlier")]).unwrap();
    let data = export(from.path(), "me", usize::MAX).unwrap().unwrap().data;
    let to = tempfile::tempdir().unwrap();
    let session = crate::cache::sign_outs(to.path(), "me");
    crate::cache::mark_signed_out(to.path(), "me");
    crate::cache::signed_in(to.path(), "me");
    import(to.path(), "me", session, &data).unwrap();
    assert!(all(&open(to.path())).is_empty());
}

/// An interruption at every write step, then the retry the writer makes: nothing is missing,
/// nothing removed is left on the disk, and the steps really were interrupted.
#[test]
fn a_write_interrupted_at_any_step_is_completed_by_the_next_try() {
    let other = ConvId::new("u:2");
    let first: Vec<_> = (1000..1600).map(|n| put(n, &format!("t{n}."))).collect();
    let mut second: Vec<_> = (1600..2200).map(|n| put(n, &format!("t{n}."))).collect();
    second.extend([
        HistoryOp::Recall {
            conv: conv(),
            msg: id(1001),
        },
        HistoryOp::Delete {
            conv: conv(),
            msg: id(1599),
        },
        put_in(&other, msg(1, 10, "elsewhere")),
    ]);
    let mut interrupted = 0;
    for steps in 0.. {
        let d = tempfile::tempdir().unwrap();
        let history = open(d.path());
        history.apply(&first).unwrap();
        fault::after(Some(steps));
        let tried = history.apply(&second);
        fault::after(None);
        // Read what a crash here would leave: no old message is missing.
        let left = all(&history);
        assert!(left.len() >= 598, "step {steps}: {}", left.len());
        if tried.is_ok() {
            break;
        }
        interrupted += 1;
        history.apply(&second).unwrap();
        let after = all(&history);
        assert_eq!(after.len(), 1199, "step {steps}");
        assert!(!on_disk(d.path(), "t1001."), "step {steps}");
        assert!(!on_disk(d.path(), "t1599."), "step {steps}");
        assert_eq!(
            texts(&history.page(&other, None, 5, 0).unwrap()),
            ["elsewhere"]
        );
    }
    assert!(interrupted > 8, "{interrupted}");
}

/// Lines that reached the file but were never synced must not pass for stored.
#[test]
fn an_append_whose_sync_fails_is_taken_back() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history.apply(&[put(1, "one")]).unwrap();
    let before = fs::read(&segments(d.path())[0]).unwrap();
    // Before the write, then before the sync.
    fault::after(Some(1));
    history.apply(&[put(2, "two")]).unwrap_err();
    fault::after(None);
    assert_eq!(fs::read(&segments(d.path())[0]).unwrap(), before);
}

#[test]
fn what_an_interrupted_rewrite_left_is_removed() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history
        .apply(&[put(1, "secret-one"), put(2, "two")])
        .unwrap();
    let segment = segments(d.path())[0].clone();
    let tmp = segment.with_extension("seg.tmp");
    fs::copy(&segment, &tmp).unwrap();
    history
        .apply(&[HistoryOp::DropChat {
            conv: conv(),
            up_to: Timestamp(100),
        }])
        .unwrap();
    assert!(!on_disk(d.path(), "secret-one"));
}

#[test]
fn a_size_limit_remembers_what_was_deleted() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history
        .apply(&[put(1, "one"), put(2, "gone for good")])
        .unwrap();
    history
        .apply(&[HistoryOp::Delete {
            conv: conv(),
            msg: id(2),
        }])
        .unwrap();
    let limits = Limits {
        max_bytes: 1,
        max_age_ms: 0,
    };
    let _ = history.enforce(limits, 0).unwrap();
    assert!(all(&history).is_empty());
    // From the phone or a backup: the deleted one is newer than all the limit removed.
    history
        .apply(&[put(1, "one"), put(2, "gone for good")])
        .unwrap();
    assert!(all(&history).is_empty(), "{:?}", all(&history));
}

#[test]
fn an_age_limit_does_not_store_again_what_it_removed_and_stored_messages_still_change() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history.apply(&[put(1, "too old"), put(5, "kept")]).unwrap();
    let limits = Limits {
        max_bytes: 0,
        max_age_ms: 60,
    };
    let _ = history.enforce(limits, 100).unwrap();
    assert_eq!(all(&history), ["kept"]);
    history.apply(&[put(1, "too old")]).unwrap();
    assert!(!on_disk(d.path(), "too old"));
    // A stored message below the floor (another segment's, or recalled early) still changes.
    let mut meta_floor = Conv::read(
        history.folder(&history.salt().unwrap(), &conv()),
        None,
        &Codec::default(),
    )
    .unwrap()
    .unwrap();
    meta_floor.meta.cleared_before = 1_000;
    meta_floor.changed = true;
    meta_floor.write().unwrap();
    history.apply(&[put(5, "kept, edited")]).unwrap();
    assert_eq!(all(&history), ["kept, edited"]);
}

#[test]
fn two_writers_do_not_cut_off_each_others_messages() {
    let d = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        for writer in 0..2 {
            let dir = d.path();
            scope.spawn(move || {
                let history = open(dir);
                for n in 0..100 {
                    let n = 1000 + n * 2 + writer;
                    history.apply(&[put(n, &format!("t{n}"))]).unwrap();
                }
            });
        }
    });
    assert_eq!(all(&open(d.path())).len(), 200);
}

#[test]
fn a_damaged_file_is_reported_once_and_a_page_keeps_disappearing_times() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history
        .apply(&[HistoryOp::Put {
            conv: conv(),
            message: Box::new(msg(1, 10, "brief")),
            ttl: 1_000,
            plain: false,
        }])
        .unwrap();
    let page = history.page(&conv(), None, 10, 20).unwrap();
    assert_eq!(page.ttls, [(id(1), 1_000)]);
    let until = history
        .until(&conv(), &id(1), None, 0, 20)
        .unwrap()
        .unwrap();
    assert_eq!(until.ttls, [(id(1), 1_000)]);
    assert!(!history.take_damaged());
    let segment = segments(d.path())[0].clone();
    let mut bytes = fs::read(&segment).unwrap();
    bytes.extend_from_slice(b"not a record\n");
    fs::write(&segment, bytes).unwrap();
    assert_eq!(all(&history), ["brief"]);
    assert!(history.take_damaged());
    assert!(!history.take_damaged());
}

const SMALL: HistoryKeep = HistoryKeep {
    max_mb: 0,
    max_days: 30,
};
const ALL: HistoryKeep = HistoryKeep {
    max_mb: 0,
    max_days: 0,
};

#[test]
fn limits_apply_only_when_the_history_has_the_same_ones() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history.apply(&[put(1, "one")]).unwrap();
    // No record: nothing that would remove is agreed to, keeping everything is.
    assert_eq!(history.agreed(SMALL).unwrap(), Agreed::Unknown);
    assert_eq!(history.agreed(ALL).unwrap(), Agreed::Yes);
    assert_eq!(history.agreed(SMALL).unwrap(), Agreed::Differs(ALL));
    history.set_limits(SMALL).unwrap();
    assert_eq!(history.agreed(SMALL).unwrap(), Agreed::Yes);
    // Settings lost, so that they say the default.
    assert_eq!(history.agreed(ALL).unwrap(), Agreed::Differs(SMALL));
    fs::write(d.path().join("messages/me/limits"), "{broken").unwrap();
    assert_eq!(history.agreed(SMALL).unwrap(), Agreed::Unknown);
    assert_eq!(history.agreed(ALL).unwrap(), Agreed::Unknown);
}

/// A deleted chat with one later message; then `lose` breaks something.
fn cleared_survives(lose: impl Fn(&Path)) {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history.apply(&[put(1, "one-"), put(2, "two-")]).unwrap();
    history
        .apply(&[HistoryOp::DropChat {
            conv: conv(),
            up_to: Timestamp(20),
        }])
        .unwrap();
    history.apply(&[put(3, "three")]).unwrap();
    lose(segments(d.path())[0].parent().unwrap());
    let history = open(d.path());
    history.apply(&[put(2, "two-"), put(4, "four")]).unwrap();
    assert_eq!(all(&history), ["three", "four"]);
}

#[test]
fn a_lost_or_damaged_meta_does_not_bring_a_deleted_chat_back() {
    cleared_survives(|conv| fs::remove_file(conv.join(META)).unwrap());
    cleared_survives(|conv| fs::write(conv.join(META), "{").unwrap());
    // The second copy too.
    cleared_survives(|conv| {
        fs::remove_file(conv.join(META)).unwrap();
        fs::remove_file(conv.parent().unwrap().join(CLEARED)).unwrap();
    });
    cleared_survives(|conv| fs::write(conv.parent().unwrap().join(CLEARED), "x").unwrap());
}

#[test]
fn a_deleted_chat_whose_folder_is_gone_stays_deleted() {
    let d = tempfile::tempdir().unwrap();
    let history = open(d.path());
    history.apply(&[put(1, "one-")]).unwrap();
    history
        .apply(&[HistoryOp::DropChat {
            conv: conv(),
            up_to: Timestamp(20),
        }])
        .unwrap();
    for entry in fs::read_dir(d.path().join("messages/me"))
        .unwrap()
        .flatten()
    {
        if entry.path().is_dir() {
            fs::remove_dir_all(entry.path()).unwrap();
        }
    }
    assert_eq!(history.removed(&conv()).unwrap().1, 20);
    history.apply(&[put(2, "two-")]).unwrap();
    assert_eq!(all(&history), Vec::<String>::new());
}

#[test]
fn a_search_of_one_chat_lets_others_in_between_segments() {
    let dir = tempfile::tempdir().unwrap();
    let history = open(dir.path());
    history
        .apply(&(1..=1200).map(|n| put(n, "text")).collect::<Vec<_>>())
        .unwrap();
    assert_eq!(segments(dir.path()).len(), 3);
    let (mut pauses, mut read) = (0, 0);
    history
        .scan_conv_pausing(
            &conv(),
            0,
            &mut || {
                pauses += 1;
                Ok(())
            },
            |_, _, _| read += 1,
        )
        .unwrap();
    assert_eq!((pauses, read), (2, 1200));
}

/// An error of the history, or of the synced copy, may name a conversation's file: the log
/// says at most its kind.
#[test]
fn history_log_lines_carry_no_names() {
    for source in [
        include_str!("mod.rs"),
        include_str!("segment.rs"),
        include_str!("archive.rs"),
        include_str!("../../real/scrub.rs"),
        include_str!("../../real/chat/local_history.rs"),
        include_str!("../../real/export_data.rs"),
    ] {
        for call in source.split("log::").skip(1) {
            // The format string, and what follows it.
            let mut parts = call.splitn(3, '"').skip(1);
            let format = parts.next().unwrap_or_default();
            let after = parts.next().unwrap_or_default();
            assert!(
                !format.contains('{') || after.starts_with(", e.kind())"),
                "a log line with a value: {format}"
            );
        }
    }
}

/// The history's own files after a bad disk or a hand in them: whatever they hold, reading and
/// writing go on. Seeded; `ZALOR_FUZZ_ROUNDS` runs it longer.
#[test]
fn damaged_history_files_do_not_panic() {
    let seed = tempfile::tempdir().unwrap();
    {
        let history = open(seed.path());
        let mut ops: Vec<_> = (1000..1040).map(|n| put(n, &format!("t{n}"))).collect();
        ops.push(HistoryOp::Put {
            conv: conv(),
            message: Box::new(msg(2000, 50_000, "gone soon")),
            ttl: 1000,
            plain: false,
        });
        ops.push(HistoryOp::Recall {
            conv: conv(),
            msg: id(1001),
        });
        ops.push(put_in(&ConvId::new("g:2"), msg(5, 5, "other")));
        ops.push(HistoryOp::DropChat {
            conv: ConvId::new("g:2"),
            up_to: Timestamp(1),
        });
        history.apply(&ops).unwrap();
    }
    let originals: Vec<(PathBuf, Vec<u8>)> = files(seed.path())
        .into_iter()
        .map(|f| {
            let bytes = fs::read(&f).unwrap();
            (f.strip_prefix(seed.path()).unwrap().to_owned(), bytes)
        })
        .collect();
    assert!(originals.len() >= 3);
    let rounds = std::env::var("ZALOR_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        usize::try_from(x % n.max(1) as u64).unwrap()
    };
    let numbers = [
        "18446744073709551615",
        "9223372036854775807",
        "-9223372036854775808",
        "0",
        "-1",
        "1e308",
    ];
    for _ in 0..rounds {
        let dir = tempfile::tempdir().unwrap();
        let victim = next(originals.len());
        for (i, (name, bytes)) in originals.iter().enumerate() {
            let mut bytes = bytes.clone();
            if i == victim || next(5) == 0 {
                for _ in 0..=next(3) {
                    if bytes.is_empty() {
                        break;
                    }
                    let at = next(bytes.len());
                    match next(4) {
                        // A number of the file becomes an edge value.
                        0 | 1 => {
                            if let Some(from) =
                                (at..bytes.len()).find(|&i| bytes[i].is_ascii_digit())
                            {
                                let to = (from..bytes.len())
                                    .find(|&i| !bytes[i].is_ascii_digit())
                                    .unwrap_or(bytes.len());
                                let value = numbers[next(numbers.len())];
                                bytes.splice(from..to, value.bytes());
                            }
                        }
                        2 => bytes[at] = u8::try_from(next(256)).unwrap(),
                        _ => bytes.truncate(at),
                    }
                }
            }
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        let history = open(dir.path());
        let now = 60_000;
        let _ = history.size();
        let _ = history.convs();
        let _ = history.limits();
        let _ = history.synced_at(&conv());
        let _ = history.removal(&conv());
        let _ = history.page(&conv(), None, 100, now);
        let _ = history.page(&conv(), Some(&id(1020)), 5, now);
        let _ = history.first_since(&conv(), 0, now);
        let _ = history.scan(now, |_, _, _| {});
        let _ = history.apply(&[put(3000, "more"), put(1005, "again")]);
        let _ = history.set_limits(HistoryKeep::default());
        let _ = history.page(&conv(), None, 100, i64::MAX);
    }
}

/// The end of a live location reaches the stored message, and an older copy does not undo it.
#[test]
fn a_live_location_that_ended_stays_ended() {
    use zalor_model::{Live, Location};

    let dir = zalo_client::testing::TempDir::new("zalor-history-live");
    let history = open(dir.path());
    let place = |live: Live, id_: u32| {
        let mut m = msg(id_, 10, "");
        m.body = MessageBody::Location(Location {
            lat: "21".into(),
            lng: "105.8".into(),
            live: Some(live),
            ..Location::default()
        });
        m
    };
    let start = place(Live::default(), 1);
    history.apply(&[put_in(&conv(), start.clone())]).unwrap();
    // The end, as the model makes it of an update whose message it does not have loaded.
    let mut state = zalor_model::State::new();
    state.keep_history();
    let mut update = place(
        Live {
            ended_at: None,
            update_of: Some(start.server_id.clone()),
        },
        2,
    );
    update.sender = start.sender.clone();
    state.apply(zalor_model::ClientEvent::MessageReceived {
        conv: conv(),
        message: update,
    });
    let ops = state.take_history_ops();
    history.apply(&ops).unwrap();
    history.apply(&[put_in(&conv(), start)]).unwrap();
    let page = history.page(&conv(), None, 10, 2_000).unwrap();
    let MessageBody::Location(kept) = &page.messages[0].body else {
        panic!("a location");
    };
    assert!(kept.live.as_ref().unwrap().ended_at.is_some());
}

#[test]
fn every_message_is_read_with_its_disappearing_time() {
    let dir = tempfile::tempdir().unwrap();
    let history = open(dir.path());
    history
        .apply(&[
            put(1, "stays"),
            HistoryOp::Put {
                conv: conv(),
                message: Box::new(msg(2, 1_000, "for a minute")),
                ttl: 60_000,
                plain: false,
            },
        ])
        .unwrap();
    let read = |now| {
        let mut seen = Vec::new();
        let _ = history
            .scan_ttl_pausing(now, &mut || Ok(()), |_, m, ttl| {
                seen.push((m.server_id.clone(), ttl));
            })
            .unwrap();
        seen
    };
    assert_eq!(read(2_000), [(id(1), 0), (id(2), 60_000)]);
    assert_eq!(read(70_000), [(id(1), 0)]);
}
