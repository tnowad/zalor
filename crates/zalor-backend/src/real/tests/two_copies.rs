//! Two copies of zalor on one account: what the one that does not send stops, the one that
//! does stops too.

use std::fs;
use std::path::{Path, PathBuf};

use zalor_model::outbox::OutboxState;

use super::outbox::{acks, item, offline, online, sent, states, wait_until};
use super::*;
use crate::real::stores::outbox_store::{self as store, Saved};

fn notes(root: &Path) -> Vec<PathBuf> {
    let folder = store::path(root, UID).unwrap().with_extension("stop");
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|e| e.path()).collect()
}

fn leave(root: &Path, name: &str, note: &Value) {
    let folder = store::path(root, UID).unwrap().with_extension("stop");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(name), note.to_string()).unwrap();
}

#[test]
fn the_copy_that_does_not_send_leaves_word_of_a_deleted_chat() {
    let other = std::sync::Mutex::new(None);
    let mut h = offline(
        |root| {
            fs::create_dir_all(root.join(store::DIR)).unwrap();
            let file = fs::File::create(store::lock_path(root, UID).unwrap()).unwrap();
            file.try_lock().unwrap();
            *other.lock().unwrap() = Some(file);
        },
        |_| {},
    );
    let command = h.state.delete_conversation(&u3()).unwrap();
    h.send(command);
    wait_until("the note", || !notes(h.dir.path()).is_empty());
    let note: Value = serde_json::from_slice(&fs::read(&notes(h.dir.path())[0]).unwrap()).unwrap();
    assert_eq!(note["stop"]["Chat"]["conv"], "u:u3");
}

/// What was queued before the note stops; another chat, and what is queued after it, goes.
#[test]
fn the_sending_copy_does_what_a_note_says_before_it_sends() {
    let mut before = item("u:u3", 4, "trước", Saved::Waiting);
    before.queued_at -= 1000;
    let mut other = item("g:g1", 5, "nhóm", Saved::Waiting);
    other.queued_at = before.queued_at;
    let mut after = item("u:u3", 6, "sau", Saved::Waiting);
    after.queued_at += 1000;
    let at = before.queued_at + 500;
    let note = json!({"at": at, "stop": {"Chat": {"conv": "u:u3", "why": "x"}}});
    let mut h = offline(
        move |root| {
            store::save_ok(root, UID, &[before, other, after]);
            leave(root, "1.json", &note);
        },
        acks,
    );
    let _conn = online(&mut h);
    h.run_until("the rest goes", |s, _| {
        states(s) == [OutboxState::Failed("x".into())]
    });
    assert_eq!(sent(&h), ["nhóm", "sau"]);
    wait_until("the note goes", || notes(h.dir.path()).is_empty());
}

#[test]
fn a_note_from_a_newer_version_holds_what_waits() {
    let items = [item("u:u3", 4, "chờ", Saved::Waiting)];
    let mut h = offline(
        move |root| {
            store::save_ok(root, UID, &items);
            leave(root, "1.json", &json!({"at": 1, "stop": "Something"}));
        },
        acks,
    );
    let _conn = online(&mut h);
    h.run_until("held", |s, _| states(s) == [OutboxState::Held]);
    assert!(sent(&h).is_empty());
}
