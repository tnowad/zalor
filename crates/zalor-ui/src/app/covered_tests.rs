//! A screen reader neither reads nor presses what a dialog or a viewer covers.

use std::collections::HashSet;

use egui::accesskit::{Action, ActionData, ActionRequest, NodeId, TreeId, TreeUpdate};

use super::a11y_walk_tests::mixed;
use super::back::tests::Screen;
use super::paste_tests::{Open, covers, sends};

fn request(action: Action, target: NodeId) -> egui::Event {
    let data = (action == Action::SetValue).then(|| ActionData::Value("x".into()));
    egui::Event::AccessKitActionRequest(ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: target,
        data,
    })
}

const ACTIONS: [Action; 9] = [
    Action::Click,
    Action::Focus,
    Action::SetValue,
    Action::Increment,
    Action::Decrement,
    Action::Expand,
    Action::ScrollDown,
    Action::ScrollUp,
    Action::ScrollIntoView,
];

fn ids(tree: &TreeUpdate) -> HashSet<NodeId> {
    tree.nodes.iter().map(|(id, _)| *id).collect()
}

/// The dialogs and viewers, which leave nothing behind them to read or press. Menus and panels
/// do not.
fn walls() -> impl Iterator<Item = (String, Open)> {
    let not = [
        "emoji panel",
        "sticker panel",
        "more menu",
        "search in the chat",
        "app lock",
    ];
    covers()
        .into_iter()
        .filter(move |(name, _)| !not.contains(&name.as_str()))
}

/// Whether `s` comes to show what the same screen shows when nobody asked anything of it. Some
/// covers read a file or the sound devices on a thread, so what they show changes by itself;
/// a press behind them would keep the two apart.
fn same_as_untouched(s: &mut Screen, open: &Open) -> bool {
    let mut untouched = mixed((1280.0, 800.0));
    untouched.open_chat();
    untouched.settle();
    open(&mut untouched);
    for _ in 0..1000 {
        untouched.settle();
        s.settle();
        if ids(&s.tree()) == ids(&untouched.tree()) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

crate::test_support::shards!(nothing_behind_a_dialog_or_viewer_is_read_or_pressed:
    shard_0 shard_1 shard_2 shard_3 shard_4 shard_5 shard_6);

fn nothing_behind_a_dialog_or_viewer_is_read_or_pressed(shard: usize, count: usize) {
    let mut found = Vec::new();
    let mut walled = 0;
    for (name, open) in walls().skip(shard).step_by(count) {
        let mut s = mixed((1280.0, 800.0));
        s.open_chat();
        s.settle();
        let before = s.tree();
        open(&mut s);
        s.settle();
        s.settle();
        // The maker reads its picture on a thread; what it draws then would look like a change.
        if name == "sticker maker" {
            let choose = crate::i18n::t("maker.choose");
            for _ in 0..1000 {
                if find(&s, choose).is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
                s.settle();
            }
            assert!(find(&s, choose).is_some(), "{name}: still reading");
        }
        let covered =
            crate::image_viewer::is_open(&s.ctx) || s.ctx.memory(|m| m.top_modal_layer().is_some());
        if !covered {
            continue;
        }
        walled += 1;
        let after = ids(&s.tree());
        // Every node that was there and is not in front.
        let behind: Vec<NodeId> = before
            .nodes
            .iter()
            .filter(|(_, n)| n.supports_action(Action::Focus))
            .map(|(id, _)| *id)
            .collect();
        for id in behind.iter().filter(|id| after.contains(*id)) {
            found.push(format!("{name}: still read {id:?}"));
        }
        sends(&s);
        for &id in &behind {
            for action in ACTIONS {
                s.frame(vec![request(action, id)]);
                let focused = s.ctx.memory(egui::Memory::focused);
                if focused.is_some_and(|f| f.accesskit_id() == id) {
                    found.push(format!("{name}: {action:?} focused {id:?}"));
                }
            }
        }
        s.settle();
        let sent = sends(&s);
        if !sent.is_empty() {
            found.push(format!("{name}: {sent:?}"));
        }
        if ids(&s.tree()) != after && !same_as_untouched(&mut s, &open) {
            found.push(format!("{name}: the screen changed"));
        }
    }
    // More than 20 walls among all the shards.
    assert!(walled > 20 / count, "{walled}");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The node of the tree with this label.
fn find(s: &Screen, label: &str) -> Option<NodeId> {
    s.tree()
        .nodes
        .iter()
        .find(|(_, n)| n.label().is_some_and(|l| l.contains(label)))
        .map(|(id, _)| *id)
}

fn press(s: &mut Screen, label: &str) {
    let id = find(s, label).unwrap_or_else(|| panic!("no {label}"));
    s.frame(vec![request(Action::Click, id)]);
    s.settle();
    s.settle();
}

#[test]
fn what_is_in_front_still_answers() {
    // A dialog's own control.
    let mut s = mixed((1280.0, 800.0));
    s.open_chat();
    s.rig.app.dialog = Some(crate::dialogs::Dialog::Settings(
        crate::dialogs::Page::General,
    ));
    s.settle();
    press(&mut s, "Close");
    assert!(s.rig.app.dialog.is_none());
    // The viewer's own control.
    let item = crate::image_viewer::ViewerItem {
        url: "https://p.test/a.png".into(),
        name: "a.png".into(),
        thumb_url: String::new(),
        origin: None,
    };
    crate::image_viewer::open(&s.ctx, vec![item], 0);
    s.settle();
    press(&mut s, "Close");
    assert!(!crate::image_viewer::is_open(&s.ctx));
}

/// One pass of a window with a button behind a dialog, a dropdown in the dialog, and what
/// comes up after it, a toast.
fn pass(
    ctx: &egui::Context,
    later: bool,
    events: Vec<egui::Event>,
) -> (Vec<&'static str>, TreeUpdate) {
    let mut pressed = Vec::new();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )),
        events,
        ..egui::RawInput::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        if ui.button("behind").clicked() {
            pressed.push("behind");
        }
        egui::Modal::new(egui::Id::unique("dialog")).show(ui.ctx(), |ui| {
            let hidden = ui.button("hidden").id;
            ui.ctx()
                .accesskit_node_builder(hidden, egui::accesskit::Node::set_hidden);
            ui.menu_button("menu", |ui| {
                if ui.button("choice").clicked() {
                    pressed.push("choice");
                }
            });
        });
        if later {
            egui::Area::new(egui::Id::unique("toast"))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    if ui.button("toast").clicked() {
                        pressed.push("toast");
                    }
                });
        }
    });
    out.textures_delta.clear();
    let tree = out.platform_output.accesskit_update.expect("a tree");
    (pressed, tree)
}

#[test]
fn a_menu_of_the_dialog_and_what_comes_after_it_still_answer() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::focus_keys::install(&ctx);
    let node = |tree: &TreeUpdate, label: &str| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .map(|(id, _)| *id)
    };
    let settle = |later| {
        for _ in 0..3 {
            pass(&ctx, later, Vec::new());
        }
        pass(&ctx, later, Vec::new()).1
    };
    let click = |later, id| pass(&ctx, later, vec![request(Action::Click, id)]).0;
    let tree = settle(false);
    assert!(node(&tree, "behind").is_none());
    assert!(node(&tree, "hidden").is_none(), "for every system alike");
    let menu = node(&tree, "menu").expect("the dialog's menu");
    click(false, menu);
    let tree = settle(false);
    let choice = node(&tree, "choice").expect("the menu's choice");
    assert_eq!(click(false, choice), ["choice"]);
    let tree = settle(true);
    let toast = node(&tree, "toast").expect("the toast");
    assert_eq!(click(true, toast), ["toast"]);
}

/// One pass of a window and of a second window of its own, each with a button behind a dialog
/// when asked; returns the labels each tree holds.
fn two_windows(ctx: &egui::Context, in_main: bool, in_other: bool) -> [Vec<String>; 2] {
    fn window(ui: &mut egui::Ui, dialog: bool) {
        let _ = ui.button("behind");
        if dialog {
            egui::Modal::new(egui::Id::unique("dialog")).show(ui.ctx(), |ui| {
                let _ = ui.button("front");
            });
        }
    }
    let labels = |out: &egui::FullOutput| {
        let update = out
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("a tree");
        update
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let other = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = other.clone();
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let input = egui::RawInput {
            viewport_id: viewport.ids.this,
            viewports: std::iter::once((viewport.ids.this, egui::ViewportInfo::default()))
                .collect(),
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui));
        out.textures_delta.clear();
        let update = out
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("a tree");
        *seen.borrow_mut() = update
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().map(str::to_owned))
            .collect();
    });
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        window(ui, in_main);
        ui.ctx().show_viewport_immediate(
            egui::ViewportId::from_hash_of("other"),
            egui::ViewportBuilder::default(),
            |ui, _| window(ui, in_other),
        );
    });
    out.textures_delta.clear();
    let main = labels(&out);
    let other = other.borrow().clone();
    [main, other]
}

#[test]
fn each_window_is_judged_by_its_own_dialogs() {
    for (in_main, in_other) in [(true, false), (false, true)] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.set_embed_viewports(false);
        crate::focus_keys::install(&ctx);
        for _ in 0..3 {
            two_windows(&ctx, in_main, in_other);
        }
        let [main, other] = two_windows(&ctx, in_main, in_other);
        assert_eq!(main.contains(&"behind".into()), !in_main, "{main:?}");
        assert_eq!(other.contains(&"behind".into()), !in_other, "{other:?}");
        // The dialog goes: what was behind it is back, without any input.
        for _ in 0..2 {
            two_windows(&ctx, false, false);
        }
        let [main, other] = two_windows(&ctx, false, false);
        assert!(main.contains(&"behind".into()), "{main:?}");
        assert!(other.contains(&"behind".into()), "{other:?}");
    }
}

/// A viewer opened over a dialog is in front of it: the dialog's controls lose the keyboard,
/// and the window does not ask to be drawn without end.
#[test]
fn a_viewer_over_a_dialog_has_the_keyboard() {
    let mut s = mixed((1280.0, 800.0));
    s.open_chat();
    s.rig.app.dialog = Some(crate::dialogs::Dialog::Account);
    s.settle();
    s.frame(vec![tab()]);
    s.settle();
    let item = crate::image_viewer::ViewerItem {
        url: "https://p.test/a.png".into(),
        name: "a.png".into(),
        thumb_url: String::new(),
        origin: None,
    };
    crate::image_viewer::open(&s.ctx, vec![item], 0);
    for _ in 0..4 {
        s.settle();
    }
    let viewer = crate::image_viewer::id().with("area");
    let focused = s.ctx.memory(egui::Memory::focused);
    let layer = focused
        .and_then(|f| s.ctx.read_response(f))
        .map(|r| r.layer_id.id);
    assert_eq!(layer, Some(viewer), "{focused:?}");
    // Taking the keyboard away again each pass would ask for the next one without end.
    let causes = format!("{:?}", s.ctx.repaint_causes());
    assert!(!causes.contains("focus_keys"), "{causes}");
}

fn tab() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Escape closes what is in front: the viewer, not the dialog it was opened over.
#[test]
fn escape_closes_a_viewer_over_a_dialog_and_leaves_the_dialog() {
    let mut s = mixed((1280.0, 800.0));
    s.open_chat();
    s.rig.app.dialog = Some(crate::dialogs::Dialog::Account);
    s.settle();
    let item = crate::image_viewer::ViewerItem {
        url: "https://p.test/a.png".into(),
        name: "a.png".into(),
        thumb_url: String::new(),
        origin: None,
    };
    crate::image_viewer::open(&s.ctx, vec![item], 0);
    s.settle();
    s.settle();
    let escape = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    s.frame(vec![escape.clone()]);
    s.settle();
    assert!(!crate::image_viewer::is_open(&s.ctx));
    assert!(s.rig.app.dialog.is_some(), "the dialog stays");
    s.frame(vec![escape]);
    s.settle();
    assert!(s.rig.app.dialog.is_none());
}

/// Only the main window has the viewers: a popout takes drops and keys while one is open.
#[test]
fn a_viewer_covers_its_own_window_only() {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let other = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = other.clone();
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let input = egui::RawInput {
            viewport_id: viewport.ids.this,
            viewports: std::iter::once((viewport.ids.this, egui::ViewportInfo::default()))
                .collect(),
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui));
        out.textures_delta.clear();
    });
    let item = crate::image_viewer::ViewerItem {
        url: "https://p.test/a.png".into(),
        name: "a.png".into(),
        thumb_url: String::new(),
        origin: None,
    };
    crate::image_viewer::open(&ctx, vec![item], 0);
    let mut main = true;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        main = crate::front::pane_has_input(ui.ctx());
        ui.ctx().show_viewport_immediate(
            egui::ViewportId::from_hash_of("other"),
            egui::ViewportBuilder::default(),
            |ui, _| seen.set(Some(crate::front::pane_has_input(ui.ctx()))),
        );
    });
    out.textures_delta.clear();
    assert!(!main);
    assert_eq!(other.get(), Some(true));
}
