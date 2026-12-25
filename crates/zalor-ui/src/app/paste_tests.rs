//! Pasting never sends, and nothing pasted or dropped reaches a chat that something covers.

use std::path::PathBuf;
use std::sync::Arc;

use zalor_model::app_lock::{LockEntry, LockStore};
use zalor_model::{ClientEvent, Command, ConvId, Conversation, ConversationKind, UserId};

use super::a11y_walk_round4_tests::SURFACES;
use super::a11y_walk_tests::mixed;
use super::back::tests::{CONV, Screen};
use crate::dialogs::{Dialog, Page};

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
}

/// A file that is there, as a file manager's copy or a drop names it.
fn file() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
}

fn picture() -> egui::Event {
    egui::Event::PasteImage(Arc::new(egui::ColorImage::filled(
        [4, 4],
        egui::Color32::RED,
    )))
}

fn copied_files() -> egui::Event {
    egui::Event::Paste(crate::files::uri::uri_from_path(&file()))
}

/// What left that carries content.
pub(super) fn sends(s: &Screen) -> Vec<String> {
    s.rig
        .commands
        .try_iter()
        .filter(|c| {
            matches!(
                c,
                Command::Attach(_)
                    | Command::SendText { .. }
                    | Command::SendRich { .. }
                    | Command::SendUrgent { .. }
                    | Command::SendSticker { .. }
            )
        })
        .map(|c| format!("{c:?}"))
        .collect()
}

/// Pastes a picture, pastes copied files and drops a file, each on its own; returns what they
/// left behind: the pictures in the box, and whether a question is up.
fn gestures(s: &mut Screen) -> (usize, bool) {
    let conv = ConvId::new(CONV);
    s.frame(vec![picture()]);
    s.settle();
    s.frame(vec![copied_files()]);
    s.settle();
    s.frame_dropping(Vec::new(), vec![Arc::new(Dropped(file()))]);
    s.settle();
    (
        s.rig.app.conversation.composer().pictures(&conv),
        s.rig.app.attach.asking_to_send(),
    )
}

pub(super) type Open = Box<dyn Fn(&mut Screen)>;

/// Everything that lies over an open chat or takes the keyboard from its box.
pub(super) fn covers() -> Vec<(String, Open)> {
    let mut covers: Vec<(String, Open)> = Vec::new();
    let mut add = |name: &str, open: Open| covers.push((name.to_owned(), open));
    for page in [
        Page::General,
        Page::Notifications,
        Page::Privacy,
        Page::Shortcuts,
        Page::Calls,
        Page::Storage,
        Page::Sync,
        Page::Help,
        Page::About,
    ] {
        add(
            &format!("settings {page:?}"),
            Box::new(move |s| s.rig.app.dialog = Some(Dialog::Settings(page))),
        );
    }
    for dialog in [Dialog::Shortcuts, Dialog::Account] {
        add(
            &format!("{dialog:?}"),
            Box::new(move |s| s.rig.app.dialog = Some(dialog)),
        );
    }
    add("palette", Box::new(|s| s.rig.app.toggle_palette()));
    add(
        "forward",
        Box::new(|s| {
            let uid = s.message();
            s.rig.app.conversation.open_forward(ConvId::new(CONV), uid);
        }),
    );
    add(
        "picture viewer",
        Box::new(|s| {
            let item = crate::image_viewer::ViewerItem {
                url: "https://p.test/a.png".into(),
                name: "a.png".into(),
                thumb_url: String::new(),
                origin: None,
            };
            crate::image_viewer::open(&s.ctx, vec![item], 0);
        }),
    );
    add("emoji panel", Box::new(|s| s.click(crate::icons::SMILEY)));
    add(
        "sticker panel",
        Box::new(|s| s.click(crate::icons::STICKER)),
    );
    add("more menu", Box::new(|s| s.click(crate::icons::DOTS_THREE)));
    add(
        "search in the chat",
        Box::new(|s| s.rig.app.conversation.toggle_search()),
    );
    add(
        "app lock",
        Box::new(|s| {
            let mut store = LockStore::default();
            store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
            s.rig.app.app_prefs.app_lock = Arc::new(store.clone());
            assert!(s.rig.app.lock.lock_now("me", &store));
        }),
    );
    // These of the walk's surfaces lie beside the chat, in the list's column.
    let beside = ["folders", "archive", "snoozed", "selection bar"];
    for (name, _, open) in SURFACES {
        if !beside.contains(&name) {
            add(name, Box::new(open));
        }
    }
    covers
}

#[test]
fn nothing_reaches_a_covered_chat() {
    let mut found = Vec::new();
    for (name, open) in covers() {
        for width in [1280.0, 360.0] {
            let mut s = mixed((width, 800.0));
            s.open_chat();
            open(&mut s);
            s.settle();
            s.settle();
            sends(&s);
            let left = gestures(&mut s);
            let sent = sends(&s);
            // Only another field has the keyboard there: a drop still asks, a paste does not
            // (`a_field_keeps_what_is_pasted_and_a_drop_is_still_asked_about`).
            let asks = name == "search in the chat";
            if left != (0, asks) || !sent.is_empty() {
                found.push(format!("{width} {name}: {left:?} {sent:?}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_pasted_picture_is_a_chip_and_copied_files_are_asked_about() {
    for focused in [true, false] {
        let mut s = mixed((1280.0, 800.0));
        s.open_chat();
        let input = crate::composer::input_id();
        s.ctx.memory_mut(|m| {
            if focused {
                m.request_focus(input);
            } else {
                m.surrender_focus(input);
            }
        });
        s.settle();
        sends(&s);
        let conv = ConvId::new(CONV);
        s.frame(vec![picture()]);
        s.settle();
        assert_eq!(s.rig.app.conversation.composer().pictures(&conv), 1);
        assert!(s.ctx.memory(|m| m.has_focus(input)));
        assert_eq!(sends(&s), Vec::<String>::new(), "a paste sends nothing");
        s.frame(vec![copied_files()]);
        s.settle();
        assert!(s.rig.app.attach.asking_to_send());
        assert_eq!(sends(&s), Vec::<String>::new());
    }
}

#[test]
fn a_chip_leaves_only_with_enter_and_stays_with_its_chat() {
    let mut s = mixed((1280.0, 800.0));
    let other = ConvId::new("u:9");
    let conv = ConvId::new(CONV);
    let chat = |id: &ConvId, kind, name: &str| Conversation::new(id.clone(), kind, name);
    s.rig.events.send(ClientEvent::ConversationsLoaded(vec![
        chat(&conv, ConversationKind::Group { member_count: 3 }, "Nhóm"),
        chat(
            &other,
            ConversationKind::Direct {
                peer: UserId::new("9"),
            },
            "Lan",
        ),
    ]));
    s.open_chat();
    s.frame(vec![picture()]);
    s.settle();
    let open = |s: &mut Screen, id: &ConvId| {
        s.rig.app.model().lock().state_mut().open_conversation(id);
        s.settle();
    };
    open(&mut s, &other);
    assert_eq!(s.rig.app.conversation.composer().pictures(&other), 0);
    assert_eq!(s.rig.app.conversation.composer().pictures(&conv), 1);
    open(&mut s, &conv);
    assert_eq!(sends(&s), Vec::<String>::new());
    s.ctx
        .memory_mut(|m| m.request_focus(crate::composer::input_id()));
    s.settle();
    s.frame(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    s.settle();
    assert_eq!(sends(&s).len(), 1);
    assert_eq!(s.rig.app.conversation.composer().pictures(&conv), 0);
}

#[test]
fn a_field_keeps_what_is_pasted_and_a_drop_is_still_asked_about() {
    let mut s = mixed((1280.0, 800.0));
    s.open_chat();
    s.rig.app.conversation.toggle_search();
    s.settle();
    s.settle();
    s.frame(vec![picture()]);
    s.frame(vec![copied_files()]);
    s.settle();
    let conv = ConvId::new(CONV);
    assert_eq!(s.rig.app.conversation.composer().pictures(&conv), 0);
    assert!(!s.rig.app.attach.asking_to_send());
    s.frame_dropping(Vec::new(), vec![Arc::new(Dropped(file()))]);
    s.settle();
    assert!(s.rig.app.attach.asking_to_send());
    assert_eq!(sends(&s), Vec::<String>::new());
}

#[test]
fn with_no_chat_open_nothing_happens() {
    let mut s = mixed((1280.0, 800.0));
    sends(&s);
    assert_eq!(gestures(&mut s), (0, false));
    assert_eq!(sends(&s), Vec::<String>::new());
}
