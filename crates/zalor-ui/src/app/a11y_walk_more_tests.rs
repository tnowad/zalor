//! The walk of `a11y_walk_tests` over what is not a main screen: signing in, the lock screen,
//! calls, and the dialogs.

use std::collections::BTreeSet;

use zalor_model::app_lock::{LockEntry, LockStore};
use zalor_model::{ClientEvent, ConvId, QrImage, UserId};

use super::a11y_walk_tests::{SIZES, check, mixed};
use super::back::tests::{CONV, Screen};

fn report(found: BTreeSet<String>) {
    assert!(
        found.is_empty(),
        "{} unnamed:\n{}",
        found.len(),
        found.into_iter().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn signing_in() {
    let mut found = BTreeSet::new();
    for size in SIZES {
        let mut s = mixed(size);
        let at = |what: &str| format!("{}x{} {what}", size.0, size.1);
        s.rig
            .events
            .send(ClientEvent::SessionUnavailable { reason: None });
        check(&mut s, &at("sign in"), &mut found);
        s.rig.events.send(ClientEvent::QrReady {
            image: QrImage::Modules {
                size: 21,
                dark: vec![false; 21 * 21],
            },
            expires_at: None,
        });
        check(&mut s, &at("code"), &mut found);
        s.rig.events.send(ClientEvent::QrScanned {
            display_name: "Lan".into(),
            avatar_url: None,
        });
        check(&mut s, &at("scanned"), &mut found);
        s.rig.events.send(ClientEvent::QrExpired);
        check(&mut s, &at("expired"), &mut found);
        s.rig
            .events
            .send(ClientEvent::LoginFailed { reason: "x".into() });
        check(&mut s, &at("failed"), &mut found);
    }
    report(found);
}

#[test]
fn the_lock_screen_and_what_it_covers() {
    let mut found = BTreeSet::new();
    for size in SIZES {
        let mut s = mixed(size);
        let at = |what: &str| format!("{}x{} {what}", size.0, size.1);
        s.open_chat();
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        s.rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
        assert!(s.rig.app.lock.lock_now("me", &store));
        check(&mut s, &at("locked"), &mut found);
        let said = super::a11y_walk_tests::exposed(&s.tree());
        assert!(
            !said.iter().any(|l| l.contains("example.test")
                || l.contains("Nhóm")
                || l.contains("Xin chào")),
            "{said:#?}"
        );
    }
    report(found);
}

#[test]
fn calls() {
    let mut found = BTreeSet::new();
    for size in SIZES {
        let at = |what: &str| format!("{}x{} {what}", size.0, size.1);
        for video in [false, true] {
            let mut s = mixed(size);
            s.open_chat();
            s.rig.events.send(ClientEvent::CallIncoming {
                call_id: 9,
                conv: ConvId::new(CONV),
                peer: UserId::new("lan"),
                peer_name: "Lan".into(),
                video,
            });
            check(&mut s, &at(&format!("ringing {video}")), &mut found);
            let mut s = mixed(size);
            s.open_chat();
            s.rig.events.send(ClientEvent::CallStarted {
                call_id: 5,
                conv: ConvId::new(CONV),
                peer: UserId::new("lan"),
                video,
            });
            check(&mut s, &at(&format!("calling {video}")), &mut found);
            s.back();
            check(&mut s, &at(&format!("call left {video}")), &mut found);
        }
    }
    report(found);
}

type Open = fn(&mut Screen);

fn tool(s: &mut Screen, kind: crate::group_tools::ToolKind) {
    let model = s.rig.app.model().clone();
    let core = model.lock();
    s.rig.app.tools.open(&core, kind, &ConvId::new(CONV));
}

fn admin(s: &mut Screen, request: crate::group_admin::Request) {
    let model = s.rig.app.model().clone();
    let mut core = model.lock();
    s.rig.app.admin.open(&mut core, request);
}

#[test]
fn dialogs() {
    use crate::group_admin::Request;
    use crate::group_tools::ToolKind;
    let table: [(&str, Open); 20] = [
        ("poll", |s| tool(s, ToolKind::Poll)),
        ("reminder", |s| tool(s, ToolKind::Reminder)),
        ("note", |s| tool(s, ToolKind::Note)),
        ("task", |s| {
            s.rig.app.todo.open_editor(Some(ConvId::new(CONV)));
        }),
        ("profile", |s| {
            s.rig.app.contacts.open_profile(UserId::new("lan"));
        }),
        ("new group", |s| s.rig.app.chat_list.open_new_group()),
        ("labels", |s| s.rig.app.chat_list.open_labels()),
        ("collections", |s| s.rig.app.collections.open()),
        ("members", |s| admin(s, Request::Members(ConvId::new(CONV)))),
        ("group settings", |s| {
            admin(s, Request::Settings(ConvId::new(CONV)));
        }),
        ("group link", |s| admin(s, Request::Link(ConvId::new(CONV)))),
        ("join by link", |s| admin(s, Request::JoinLink(None))),
        ("leave group", |s| {
            admin(s, Request::Leave(ConvId::new(CONV)));
        }),
        ("add members", |s| {
            s.rig.app.conversation.open_add_members(&ConvId::new(CONV));
        }),
        ("encryption set up", |s| {
            let model = s.rig.app.model().clone();
            crate::e2ee_setup_ui::open(&s.ctx, model.lock().state());
        }),
        ("app lock passcode", |s| {
            let store = LockStore::default();
            s.rig.app.lock.open_dialog("me", &store);
        }),
        ("quick messages", |s| {
            let model = s.rig.app.model().clone();
            s.rig.app.tools_ui.open_quick_messages(&mut model.lock());
        }),
        ("auto reply", |s| crate::autoreply_ui::request(&s.ctx)),
        ("call history", |s| s.rig.app.call_history.open()),
        ("forward several", |s| {
            let uid = s.message();
            s.rig
                .app
                .conversation
                .open_forward_many(ConvId::new(CONV), vec![uid]);
        }),
    ];
    let mut found = BTreeSet::new();
    let mut not_shown = Vec::new();
    for size in SIZES {
        for (what, open) in table {
            let mut s = mixed(size);
            // Two are drawn with the chat list, which an open chat covers on a phone.
            if !matches!(what, "new group" | "labels") {
                s.open_chat();
            }
            open(&mut s);
            check(&mut s, &format!("{}x{} {what}", size.0, size.1), &mut found);
            if crate::modal::drawn(&s.ctx).is_empty() {
                not_shown.push(what);
            }
        }
    }
    assert!(not_shown.is_empty(), "no dialog opened: {not_shown:?}");
    report(found);
}

/// The contacts pages, finding a friend by phone among them.
#[test]
fn contacts() {
    let mut found = BTreeSet::new();
    for size in SIZES {
        let mut s = mixed(size);
        s.rig.app.section = crate::rail::Section::Contacts;
        s.rig.app.contacts.open_find();
        check(&mut s, &format!("{}x{} find", size.0, size.1), &mut found);
    }
    report(found);
}
