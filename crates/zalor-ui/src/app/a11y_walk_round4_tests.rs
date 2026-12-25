//! The names-and-roles walk of [`super::a11y_walk_tests`] over what is opened from a chat or
//! the list, and what the lock and hidden chats leave of it for a screen reader.

use std::collections::BTreeSet;

use zalor_model::app_lock::{LockEntry, LockStore};
use zalor_model::{ClientEvent, ConvId, ListEvent, MessageBody, Timestamp, UserId};

use super::a11y_walk_tests::{SIZES, check, exposed, mixed};
use super::back::tests::{CONV, Screen};
use crate::group_admin::{Request, StorageTab};
use crate::my_profile_ui;
use crate::snooze;

pub(super) type Open = fn(&mut Screen);

const LATER: Timestamp = Timestamp(4_000_000_000_000);

fn conv() -> ConvId {
    ConvId::new(CONV)
}

fn storage(s: &mut Screen, tab: StorageTab) {
    let model = s.rig.app.model().clone();
    let mut core = model.lock();
    s.rig
        .app
        .admin
        .open(&mut core, Request::Storage(conv(), tab));
}

fn translate(s: &mut Screen) {
    let uid = s.message();
    let model = s.rig.app.model().clone();
    let mut core = model.lock();
    let prefs = s.rig.app.app_prefs.clone();
    s.rig.app.translate_ui.open(&mut core, &conv(), uid, &prefs);
}

/// The dialog of the location among the messages.
fn place(s: &mut Screen) {
    let model = s.rig.app.model().clone();
    let core = model.lock();
    let window = core.state().messages(&conv()).expect("loaded");
    let uid = window
        .iter()
        .find(|m| matches!(m.body, MessageBody::Location(_)))
        .map(|m| m.uid)
        .expect("a location");
    crate::place_ui::request(&s.ctx, uid);
}

fn archive(s: &mut Screen) {
    let model = s.rig.app.model().clone();
    model.lock().state_mut().set_archived(&conv(), true);
}

fn snooze(s: &mut Screen) {
    let model = s.rig.app.model().clone();
    model.lock().state_mut().snooze_chat(&conv(), LATER);
}

/// Each with whether it wants a chat open beside it.
pub(super) const SURFACES: [(&str, bool, Open); 17] = [
    ("group storage media", true, |s| {
        storage(s, StorageTab::Media);
    }),
    ("group storage files", true, |s| {
        storage(s, StorageTab::Files);
    }),
    ("group storage links", true, |s| {
        storage(s, StorageTab::Links);
    }),
    ("export", true, |s| s.rig.app.export.open(Some(conv()))),
    ("photo editor", true, |s| {
        s.rig.app.attach.open_doodle(&conv());
    }),
    ("video editor", true, |s| {
        s.rig.app.attach.open_video_editor(&conv());
    }),
    ("sticker store", true, |s| {
        crate::sticker_store_dialog::request_open(&s.ctx);
    }),
    ("sticker maker", true, |s| {
        let path = std::env::temp_dir().join("zalor-a11y-walk-no-such-picture.png");
        crate::sticker_store_dialog::request_make_from(&s.ctx, UserId::new("me"), path);
    }),
    ("profile editor", false, |s| {
        my_profile_ui::request(&s.ctx, my_profile_ui::Request::EditProfile);
    }),
    ("translation", true, translate),
    ("folders", false, |s| s.rig.app.chat_list.open_folders()),
    ("snooze", true, |s| snooze::request(&s.ctx, conv(), None)),
    ("archive", false, |s| {
        archive(s);
        s.rig.app.chat_list.open_archive();
    }),
    ("snoozed", false, |s| {
        snooze(s);
        s.rig.app.chat_list.open_snoozed();
    }),
    ("selection bar", false, |s| {
        s.rig.app.chat_list.start_selection(conv());
    }),
    ("a place", true, place),
    ("privacy page", false, |s| {
        s.rig.app.dialog = Some(crate::dialogs::Dialog::Settings(
            crate::dialogs::Page::Privacy,
        ));
    }),
];

pub(super) fn shown(size: (f32, f32), with_chat: bool, open: Open) -> Screen {
    let mut s = mixed(size);
    if with_chat {
        s.open_chat();
    }
    open(&mut s);
    s.settle();
    s.settle();
    s
}

#[test]
fn every_stop_of_what_opens_has_a_name_and_a_role() {
    let mut found = BTreeSet::new();
    for size in SIZES {
        for (what, with_chat, open) in SURFACES {
            let mut s = shown(size, with_chat, open);
            check(&mut s, &format!("{}x{} {what}", size.0, size.1), &mut found);
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// What names a chat or says what is in it.
fn telling(s: &Screen) -> Vec<String> {
    exposed(&s.tree())
        .into_iter()
        .filter(|l| {
            [
                "Nhóm",
                "Xin chào",
                "Chợ Bến Thành",
                "example.test",
                "báo cáo",
            ]
            .iter()
            .any(|w| l.contains(w))
        })
        .collect()
}

/// [`telling`], of the views `TalkBack` is given (`a11y_bridge`).
fn handed_to_android(s: &Screen) -> Vec<String> {
    let change = crate::a11y_bridge::Bridge::default().update(&s.tree());
    let views = change.snapshot.expect("a first tree").nodes;
    assert!(!views.is_empty());
    let words = views.into_iter().flat_map(|n| [n.name, n.text, n.hint]);
    words
        .filter(|w| {
            [
                "Nhóm",
                "Xin chào",
                "Chợ Bến Thành",
                "example.test",
                "báo cáo",
            ]
            .iter()
            .any(|t| w.contains(t))
        })
        .collect()
}

#[test]
fn the_app_lock_leaves_nothing_of_them_in_the_tree() {
    for (what, with_chat, open) in SURFACES {
        let mut s = shown((1280.0, 800.0), with_chat, open);
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        s.rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
        assert!(s.rig.app.lock.lock_now("me", &store), "{what}");
        s.settle();
        s.settle();
        assert_eq!(telling(&s), Vec::<String>::new(), "{what}");
        assert_eq!(handed_to_android(&s), Vec::<String>::new(), "{what}");
    }
}

#[test]
fn a_chat_hidden_meanwhile_leaves_the_tree() {
    let mut left = Vec::new();
    for (what, with_chat, open) in SURFACES {
        let mut s = shown((1280.0, 800.0), with_chat, open);
        s.rig
            .events
            .send(ClientEvent::List(ListEvent::HiddenSet(vec![conv()])));
        s.settle();
        s.settle();
        s.settle();
        let mut told = telling(&s);
        told.extend(handed_to_android(&s));
        if !told.is_empty() {
            left.push((what, told));
        }
    }
    assert!(left.is_empty(), "{left:#?}");
}

/// The checks above are of something: each of these does change what is on screen.
#[test]
fn each_of_them_opens() {
    let mut not_shown = Vec::new();
    for (what, with_chat, open) in SURFACES {
        let before = shown((1280.0, 800.0), with_chat, |_| {});
        let after = shown((1280.0, 800.0), with_chat, open);
        if exposed(&before.tree()) == exposed(&after.tree()) {
            not_shown.push(what);
        }
    }
    assert_eq!(not_shown, Vec::<&str>::new());
}
