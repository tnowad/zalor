//! The keyboard alone: it can reach things, it is never stuck, it shows where it is, and
//! Escape takes away one thing at a time. Keys are sent as a Linux and as a Mac keyboard send
//! them.

use egui::os::OperatingSystem;
use egui::{Event, Id, Key, Modifiers};

use super::back::Layer;
use super::back::tests::{CONV, Screen};
use crate::dialogs::{Dialog, Page};

const SYSTEMS: [OperatingSystem; 2] = [OperatingSystem::Nix, OperatingSystem::Mac];

fn screen(os: OperatingSystem, width: f32) -> Screen {
    let mut s = Screen::new(width);
    s.ctx.set_os(os);
    crate::theme::apply(&s.ctx);
    s.ctx.enable_accesskit();
    s.settle();
    s
}

fn key(s: &mut Screen, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        s.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }]);
    }
    s.frame(Vec::new());
    s.frame(Vec::new());
}

fn tap(s: &mut Screen, which: Key) {
    key(s, which, Modifiers::NONE);
}

fn focused(s: &Screen) -> Option<Id> {
    s.ctx.memory(egui::Memory::focused)
}

/// What the screen reader calls what has the keyboard.
fn name(s: &Screen) -> String {
    let Some(id) = focused(s) else {
        return String::new();
    };
    let tree = s.tree();
    let node = tree.nodes.iter().find(|(n, _)| *n == id.accesskit_id());
    node.and_then(|(_, n)| n.label().or_else(|| n.placeholder()))
        .unwrap_or_default()
        .to_owned()
}

/// Tabs until the name of what has the keyboard passes `wanted`.
#[track_caller]
fn tab_to(s: &mut Screen, wanted: impl Fn(&str) -> bool) {
    let mut passed = Vec::new();
    for _ in 0..80 {
        tap(s, Key::Tab);
        let at = name(s);
        if wanted(&at) {
            return;
        }
        passed.push(at);
    }
    panic!("never reached: {passed:#?}");
}

#[test]
fn tab_reaches_the_message_box_and_leaves_it_again() {
    for os in SYSTEMS {
        for width in [360.0, 1280.0] {
            let mut s = screen(os, width);
            s.open_chat();
            let text = |s: &Screen| {
                let id = focused(s);
                s.ctx.memory(|m| {
                    m.focus_candidates()
                        .iter()
                        .any(|c| Some(c.id) == id && c.text)
                })
            };
            // Round all of it twice: every stop is left again.
            let mut seen = Vec::new();
            let mut in_box = false;
            for _ in 0..120 {
                tap(&mut s, Key::Tab);
                let now = focused(&s);
                assert_ne!(now, seen.last().copied().flatten(), "{os:?}: stuck");
                in_box |= text(&s) && name(&s).contains("Nhóm");
                seen.push(now);
            }
            assert!(in_box, "{os:?} {width}: the message box was never reached");
        }
    }
}

#[test]
fn a_dialog_keeps_the_keyboard_and_gives_it_back() {
    for os in SYSTEMS {
        let mut s = screen(os, 1000.0);
        tap(&mut s, Key::Tab);
        tap(&mut s, Key::Tab);
        let opener = focused(&s).expect("something has the keyboard");
        s.rig.app.dialog = Some(Dialog::Settings(Page::General));
        s.settle();
        for _ in 0..90 {
            tap(&mut s, Key::Tab);
            let Some(id) = focused(&s) else { continue };
            let layer = s.ctx.read_response(id).expect("on screen").layer_id;
            let top = s.ctx.memory(egui::Memory::top_modal_layer);
            assert_eq!(
                Some(layer),
                top,
                "{os:?}: out of the dialog at {}",
                name(&s)
            );
        }
        // Escape can drop the focus first; the dialog closes all the same.
        tap(&mut s, Key::Escape);
        assert_eq!(s.rig.app.dialog, None, "{os:?}");
        assert_eq!(focused(&s), Some(opener), "{os:?}");
    }
}

#[test]
fn a_chats_menu_opens_from_the_keyboard_and_gives_it_back() {
    for os in SYSTEMS {
        for which in [(Key::F10, Modifiers::SHIFT), (Key::Menu, Modifiers::NONE)] {
            let mut s = screen(os, 1000.0);
            tab_to(&mut s, |at| at.starts_with("Nhóm"));
            let row = focused(&s);
            key(&mut s, which.0, which.1);
            assert!(egui::Popup::is_any_open(&s.ctx), "{os:?} {which:?}");
            s.settle();
            let inside = focused(&s).expect("the menu has the keyboard");
            assert_ne!(Some(inside), row);
            assert!(!name(&s).is_empty());
            // Down the menu and no further than it.
            tap(&mut s, Key::ArrowDown);
            assert_ne!(focused(&s), Some(inside));
            tap(&mut s, Key::Escape);
            assert!(!egui::Popup::is_any_open(&s.ctx), "{os:?}");
            assert_eq!(focused(&s), row, "{os:?}");
        }
    }
}

#[test]
fn a_messages_menu_opens_from_the_keyboard() {
    let mut s = screen(OperatingSystem::Nix, 1000.0);
    s.open_chat();
    tab_to(&mut s, |at| at.contains("hello"));
    key(&mut s, Key::F10, Modifiers::SHIFT);
    assert!(egui::Popup::is_any_open(&s.ctx));
}

/// The painted focus outlines: two strokes around what has the keyboard.
fn ringed(s: &Screen) -> bool {
    let Some(response) = focused(s).and_then(|id| s.ctx.read_response(id)) else {
        return false;
    };
    let want = response.interact_rect;
    let colour = crate::theme::palette_in(&s.ctx, s.ctx.global_style().visuals.dark_mode).primary;
    s.painted().iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Rect(r)
            if r.rect == want && r.stroke.width >= 2.0 && r.stroke.color == colour)
    })
}

#[test]
fn the_ring_shows_for_the_keyboard_and_not_for_the_mouse() {
    let mut s = screen(OperatingSystem::Nix, 1000.0);
    s.open_chat();
    for _ in 0..25 {
        tap(&mut s, Key::Tab);
        assert!(ringed(&s), "no ring at {:?} {}", focused(&s), name(&s));
    }
    s.click(crate::icons::SMILEY);
    assert!(!ringed(&s));
}

#[test]
fn escape_takes_one_thing_away_at_a_time() {
    for os in SYSTEMS {
        let mut s = screen(os, 1000.0);
        s.open_chat();
        s.rig.app.conversation.toggle_search();
        let uid = s.message();
        crate::msg_select::begin(&s.ctx, CONV, uid);
        s.rig.app.info_drawer = true;
        s.settle();
        s.rig.app.dialog = Some(Dialog::Shortcuts);
        s.settle();
        let mut open = s.layers();
        assert_eq!(open.len(), 5, "{os:?}: {open:?}");
        while open.first() != Some(&Layer::Conversation) {
            tap(&mut s, Key::Escape);
            open.remove(0);
            assert_eq!(s.layers(), open, "{os:?}");
        }
        tap(&mut s, Key::Escape);
        assert!(s.chat_open(), "Escape does not leave the chat");
    }
}

#[test]
fn a_picture_open_over_the_window_keeps_the_keyboard() {
    for os in SYSTEMS {
        let mut s = screen(os, 1000.0);
        s.open_chat();
        tap(&mut s, Key::Tab);
        tap(&mut s, Key::Tab);
        let opener = focused(&s);
        let item = crate::image_viewer::ViewerItem {
            url: "https://p.test/a.png".into(),
            name: "a.png".into(),
            thumb_url: String::new(),
            origin: None,
        };
        crate::image_viewer::open(&s.ctx, vec![item.clone(), item], 0);
        s.settle();
        for n in 0..30 {
            tap(&mut s, Key::Tab);
            let Some(id) = focused(&s) else { continue };
            let layer = s.ctx.read_response(id).expect("on screen").layer_id;
            assert_eq!(
                layer.order,
                egui::Order::Foreground,
                "{os:?} {n}: out at {}",
                name(&s)
            );
        }
        tap(&mut s, Key::Escape);
        assert!(!crate::image_viewer::is_open(&s.ctx));
        assert_eq!(focused(&s), opener, "{os:?}");
    }
}

#[test]
fn arrows_go_down_the_chat_list_and_it_follows() {
    let mut s = screen(OperatingSystem::Nix, 1000.0);
    let many = (0..60)
        .map(|i| {
            zalor_model::Conversation::new(
                zalor_model::ConvId::new(format!("g{i}")),
                zalor_model::ConversationKind::Group { member_count: 3 },
                format!("Chat {i:02}"),
            )
        })
        .collect();
    s.rig
        .events
        .send(zalor_model::ClientEvent::ConversationsLoaded(many));
    s.settle();
    tab_to(&mut s, |at| at.starts_with("Chat "));
    let mut last = name(&s);
    for n in 0..40 {
        tap(&mut s, Key::ArrowDown);
        s.settle();
        let now = name(&s);
        assert!(
            now.starts_with("Chat ") && now != last,
            "{n}: {last} then {now}"
        );
        last = now;
    }
}

#[test]
fn arrows_go_up_the_messages_and_the_log_follows() {
    let mut s = screen(OperatingSystem::Nix, 1000.0);
    s.open_chat();
    let messages = (0..60)
        .map(|i| zalor_model::IncomingMessage {
            server_id: zalor_model::MsgId::new(format!("n{i}")),
            local_id: None,
            sender: zalor_model::UserId::new("lan"),
            ts: zalor_model::Timestamp(1_700_000_100_000 + i * 1000),
            body: zalor_model::MessageBody::Text(format!("line {i:02}")),
            reactions: zalor_model::Reactions::default(),
        })
        .collect();
    s.rig.events.send(zalor_model::ClientEvent::HistoryLoaded {
        conv: zalor_model::ConvId::new(CONV),
        messages,
        has_older: false,
    });
    s.settle();
    tab_to(&mut s, |at| at.starts_with("lan, ") && at.contains("line "));
    let number = |at: &str| {
        let after = at.split("line ").nth(1).expect("a message");
        after[..2].parse::<u32>().expect("its number")
    };
    let mut last = number(&name(&s));
    // Towards whichever end has more, further than a window holds.
    let towards = if last > 30 {
        Key::ArrowUp
    } else {
        Key::ArrowDown
    };
    for n in 0..25 {
        tap(&mut s, towards);
        s.settle();
        let now = number(&name(&s));
        assert_ne!(now, last, "stuck after {n}");
        last = now;
    }
}

fn click_at(s: &mut Screen, at: egui::Pos2) {
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    s.frame(vec![Event::PointerMoved(at), button(true)]);
    s.frame(vec![button(false)]);
    s.settle();
}

/// Whether any of the last frames of a key press asked for a site to be opened.
fn opens(s: &mut Screen, which: Key) -> bool {
    let mut opened = false;
    for pressed in [true, false, false] {
        let event = Event::Key {
            key: which,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        s.frame(if pressed { vec![event] } else { Vec::new() });
        opened |= s.opened_a_site();
    }
    opened
}

fn with_link(os: OperatingSystem) -> Screen {
    let mut s = screen(os, 1000.0);
    s.open_chat();
    s.rig.events.send(zalor_model::ClientEvent::HistoryLoaded {
        conv: zalor_model::ConvId::new(CONV),
        messages: vec![zalor_model::IncomingMessage {
            server_id: zalor_model::MsgId::new("link"),
            local_id: None,
            sender: zalor_model::UserId::new("lan"),
            ts: zalor_model::Timestamp(1_700_000_100_000),
            body: zalor_model::MessageBody::Text("xem https://example.test/b nhé".into()),
            reactions: zalor_model::Reactions::default(),
        }],
        has_older: false,
    });
    s.settle();
    s
}

/// A click on a message does not leave the keyboard on it: an Enter meant for something else
/// must not open the site the message names.
#[test]
fn enter_after_a_click_on_a_message_opens_no_site() {
    for os in SYSTEMS {
        let mut s = with_link(os);
        let tree = s.tree();
        let bubble = tree
            .nodes
            .iter()
            .find(|(_, n)| {
                n.role() == egui::accesskit::Role::ListItem
                    && n.label().is_some_and(|l| l.contains("example.test"))
            })
            .and_then(|(_, n)| n.bounds())
            .expect("the message");
        // Its right end, past the words: a click on the link itself opens it anyway.
        let at = egui::pos2(bubble.x1 as f32 - 3.0, bubble.y0 as f32 + 3.0);
        click_at(&mut s, at);
        for which in [Key::Enter, Key::Space] {
            assert!(!opens(&mut s, which), "{os:?} {which:?}");
        }
        // From the keyboard it does.
        tab_to(&mut s, |at| {
            at.starts_with("lan, ") && at.contains("example.test")
        });
        assert!(opens(&mut s, Key::Enter), "{os:?}");
        // And no longer after a click somewhere else.
        click_at(&mut s, egui::pos2(990.0, 300.0));
        assert!(!opens(&mut s, Key::Enter), "{os:?}");
    }
}

/// Tab that the message box takes for itself (a list's indent) draws no ring, and neither
/// does Alt+Tab; Tab that leaves does.
#[test]
fn no_ring_until_tab_leaves_the_message_box() {
    for os in SYSTEMS {
        let mut s = screen(os, 1000.0);
        s.open_chat();
        s.type_message("- một");
        assert!(!crate::focus_keys::in_use(&s.ctx), "{os:?}");
        key(&mut s, Key::Tab, Modifiers::ALT);
        assert!(!crate::focus_keys::in_use(&s.ctx), "{os:?}: Alt+Tab");
        s.type_message("- hai");
        let field = focused(&s);
        tap(&mut s, Key::Tab);
        if focused(&s) == field {
            assert!(!crate::focus_keys::in_use(&s.ctx), "{os:?}: an indent");
        } else {
            assert!(crate::focus_keys::in_use(&s.ctx), "{os:?}");
        }
        let mut s = screen(os, 1000.0);
        s.open_chat();
        s.type_message("hai");
        let field = focused(&s);
        tap(&mut s, Key::Tab);
        assert_ne!(focused(&s), field, "{os:?}");
        assert!(ringed(&s), "{os:?}");
    }
}
