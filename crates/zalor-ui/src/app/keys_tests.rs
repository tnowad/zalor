//! No key reaches behind a dialog or a viewer, and Space opens no microphone there.

use egui::os::OperatingSystem;
use zalor_model::{
    CallPhase, ClientEvent, ConvId, Conversation, ConversationKind, Timestamp, UserId,
};

use super::a11y_walk_tests::mixed;
use super::back::tests::{CONV, Screen};
use super::paste_tests::{Open, covers, sends};

fn key(key: egui::Key, modifiers: egui::Modifiers, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

/// A muted call with push to talk on, and a second chat to be switched to.
fn in_a_call() -> Screen {
    let mut s = mixed((1280.0, 800.0));
    let conv = ConvId::new(CONV);
    let other = ConvId::new("u:9");
    s.rig.events.send(ClientEvent::ConversationsLoaded(vec![
        Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "Nhóm",
        ),
        Conversation::new(
            other,
            ConversationKind::Direct {
                peer: UserId::new("9"),
            },
            "Lan",
        ),
    ]));
    s.rig.events.send(ClientEvent::CallStarted {
        call_id: 5,
        conv,
        peer: UserId::new("lan"),
        video: false,
    });
    s.rig.events.send(ClientEvent::CallPhase {
        call_id: 5,
        phase: CallPhase::Connected,
        at: Timestamp(1_700_000_000_000),
    });
    s.open_chat();
    {
        let mut core = s.rig.app.model().lock();
        core.call_intent(|state| state.set_call_muted(true));
        core.state_mut().set_push_to_talk(true);
    }
    s.settle();
    s
}

/// The open chat and whether the microphone is open.
fn state(s: &Screen) -> (Option<ConvId>, bool) {
    let core = s.rig.app.model().lock();
    (
        core.state().active().cloned(),
        core.state().call_desk().talking,
    )
}

fn hold_space(s: &mut Screen) -> bool {
    s.frame(vec![key(egui::Key::Space, egui::Modifiers::NONE, true)]);
    s.frame(Vec::new());
    let talked = state(s).1;
    s.frame(vec![key(egui::Key::Space, egui::Modifiers::NONE, false)]);
    s.settle();
    talked
}

/// Every cover with the keys of each system: macOS has its own keys for some actions, and both
/// lists are pressed wherever the test runs.
fn covers_by_system() -> impl Iterator<Item = (OperatingSystem, (String, Open))> {
    [OperatingSystem::Nix, OperatingSystem::Mac]
        .into_iter()
        .flat_map(|os| covers().into_iter().map(move |cover| (os, cover)))
}

crate::test_support::shards!(no_key_reaches_behind_a_dialog_or_viewer:
    shard_0 shard_1 shard_2 shard_3 shard_4 shard_5 shard_6 shard_7);

fn no_key_reaches_behind_a_dialog_or_viewer(shard: usize, count: usize) {
    // Without anything over the chat Space talks: the test can tell.
    let mut s = in_a_call();
    s.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    s.settle();
    assert!(hold_space(&mut s));
    let mut found = Vec::new();
    for (os, (name, open)) in covers_by_system().skip(shard).step_by(count) {
        let fresh = || {
            let mut s = in_a_call();
            s.ctx.set_os(os);
            s.settle();
            open(&mut s);
            s.settle();
            s.settle();
            sends(&s);
            s
        };
        let mut s = fresh();
        let covered = crate::front::window_covered(&s.ctx);
        if !covered && !matches!(name.as_str(), "emoji panel" | "sticker panel" | "more menu") {
            continue;
        }
        let before = state(&s);
        if hold_space(&mut s) {
            found.push(format!("{os:?} {name}: Space opened the microphone"));
        }
        if !covered {
            continue;
        }
        // A key may close what covers the window: the next one is pressed on it again,
        // or it would be a key on the open chat.
        let again = |s: &mut Screen| {
            if !crate::front::window_covered(&s.ctx) {
                *s = fresh();
            }
            assert!(crate::front::window_covered(&s.ctx), "{os:?} {name}");
        };
        let keys: Vec<_> = crate::keymap::live(&s.ctx)
            .into_iter()
            .filter(|b| b.scope == crate::shortcuts::Scope::Global)
            .map(|b| b.shortcut)
            .collect();
        for shortcut in keys {
            again(&mut s);
            s.frame(vec![key(shortcut.logical_key, shortcut.modifiers, true)]);
            s.settle();
            if state(&s).0 != before.0 {
                found.push(format!("{os:?} {name}: {shortcut:?} changed the chat"));
                break;
            }
        }
        for k in [egui::Key::Enter, egui::Key::Space] {
            again(&mut s);
            s.frame(vec![key(k, egui::Modifiers::NONE, true)]);
            s.settle();
            let sent = sends(&s);
            if !sent.is_empty() || state(&s).1 {
                found.push(format!("{os:?} {name}: {k:?}: {sent:?} {:?}", state(&s)));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_viewer_has_its_keys_unless_a_dialog_is_over_it() {
    let two = || {
        ["a", "b"]
            .map(|n| crate::image_viewer::ViewerItem {
                url: format!("https://p.test/{n}.png"),
                name: format!("{n}.png"),
                thumb_url: String::new(),
                origin: None,
            })
            .to_vec()
    };
    let shown = |s: &Screen| crate::image_viewer::view(&s.ctx).map(|v| v.0);
    let next = |s: &mut Screen| {
        s.frame(vec![key(
            egui::Key::ArrowRight,
            egui::Modifiers::NONE,
            true,
        )]);
        s.settle();
    };
    // Opened over a dialog: the arrows are the viewer's.
    let mut s = in_a_call();
    s.rig.app.dialog = Some(crate::dialogs::Dialog::Account);
    s.settle();
    crate::image_viewer::open(&s.ctx, two(), 0);
    s.settle();
    s.settle();
    next(&mut s);
    assert_eq!(shown(&s), Some(1));
    // With the palette over the viewer they are not.
    let mut s = in_a_call();
    crate::image_viewer::open(&s.ctx, two(), 0);
    s.settle();
    s.rig.app.toggle_palette();
    s.settle();
    s.settle();
    next(&mut s);
    assert_eq!(shown(&s), Some(0));
}

/// Space on the Close button of a dialog closes it: held on, it is not push to talk until it
/// is released and pressed again.
fn space_held_after_closing_a_cover_does_not_talk(shard: usize, count: usize) {
    let mut found = Vec::new();
    let mut closed = 0;
    let on_close =
        |s: &Screen| format!("{:?}", s.ctx.memory(egui::Memory::focused)).contains("close");
    for (os, (name, open)) in covers_by_system().skip(shard).step_by(count) {
        let mut s = in_a_call();
        s.ctx.set_os(os);
        s.settle();
        open(&mut s);
        s.settle();
        s.settle();
        if !crate::front::window_covered(&s.ctx) {
            continue;
        }
        for _ in 0..80 {
            if on_close(&s) {
                break;
            }
            s.frame(vec![key(egui::Key::Tab, egui::Modifiers::NONE, true)]);
            s.frame(vec![key(egui::Key::Tab, egui::Modifiers::NONE, false)]);
        }
        if !on_close(&s) {
            continue;
        }
        s.frame(vec![key(egui::Key::Space, egui::Modifiers::NONE, true)]);
        for _ in 0..8 {
            s.frame(Vec::new());
            if state(&s).1 {
                found.push(format!("{os:?} {name}: the held Space talks"));
                break;
            }
        }
        if crate::front::window_covered(&s.ctx) {
            continue;
        }
        closed += 1;
        s.frame(vec![key(egui::Key::Space, egui::Modifiers::NONE, false)]);
        s.settle();
        if !hold_space(&mut s) {
            found.push(format!("{os:?} {name}: pressed again, Space does not talk"));
        }
    }
    assert!(closed > 0, "Space closed nothing: the test cannot tell");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

crate::test_support::shards!(space_held_after_closing_a_cover_does_not_talk:
    shard_0 shard_1 shard_2 shard_3);
