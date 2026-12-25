use egui::{Context, FullOutput, RawInput, pos2, vec2};

use super::*;

fn input(events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(360.0, 640.0),
        )),
        events,
        ..Default::default()
    }
}

struct Screen {
    ctx: Context,
    text: String,
    secret: String,
    on: bool,
    pressed: u32,
    menu: u32,
    status: String,
}

impl Screen {
    fn new() -> Self {
        let ctx = Context::default();
        ctx.enable_accesskit();
        Self {
            ctx,
            text: "chào 👋".into(),
            secret: "hunter2".into(),
            on: true,
            pressed: 0,
            menu: 0,
            status: String::new(),
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        let ctx = self.ctx.clone();
        let mut out = ctx.run_ui(input(events), |ui| {
            let button = ui.button("Gửi");
            self.pressed += u32::from(button.clicked());
            self.menu += u32::from(button.secondary_clicked());
            ui.checkbox(&mut self.on, "Thông báo");
            ui.text_edit_singleline(&mut self.text);
            ui.add(egui::TextEdit::singleline(&mut self.secret).password(true));
            ui.label("Một dòng");
            if !self.status.is_empty() {
                let said = ui.label(&self.status);
                ui.ctx()
                    .accesskit_node_builder(said.id, |n| n.set_live(Live::Polite));
            }
        });
        out.textures_delta.clear();
        out
    }

    fn change(&mut self, bridge: &mut Bridge, events: Vec<Event>) -> Change {
        let out = self.frame(events);
        bridge.update(&out.platform_output.accesskit_update.expect("a tree"))
    }
}

fn find<'a>(s: &'a Snapshot, name: &str) -> &'a VNode {
    s.nodes
        .iter()
        .find(|n| n.name == name)
        .unwrap_or_else(|| panic!("no {name}: {:#?}", s.nodes))
}

fn snapshot(screen: &mut Screen, bridge: &mut Bridge) -> Snapshot {
    screen.frame(Vec::new());
    screen.change(bridge, Vec::new()).snapshot.expect("new")
}

#[test]
fn controls_become_views_in_reading_order_with_their_state() {
    let mut screen = Screen::new();
    let tree = snapshot(&mut screen, &mut Bridge::default());
    let order: Vec<i32> = tree.nodes.iter().map(|n| n.role).collect();
    assert_eq!(
        order,
        [
            role::BUTTON,
            role::CHECKBOX,
            role::EDIT,
            role::EDIT,
            role::TEXT
        ],
        "{:#?}",
        tree.nodes
    );
    let button = find(&tree, "Gửi");
    assert_ne!(button.flags & flag::CLICKABLE, 0);
    assert!(button.bounds[2] > button.bounds[0] && button.bounds[3] > button.bounds[1]);
    let check = find(&tree, "Thông báo");
    assert_eq!(
        check.flags & (flag::CHECKABLE | flag::CHECKED),
        flag::CHECKABLE | flag::CHECKED
    );
    assert_eq!(tree.nodes[2].text, "chào 👋");
}

#[test]
fn a_password_is_never_handed_over() {
    let mut screen = Screen::new();
    let tree = snapshot(&mut screen, &mut Bridge::default());
    let secret = &tree.nodes[3];
    assert_ne!(secret.flags & flag::PASSWORD, 0);
    assert!(!format!("{tree:?}").contains("hunter2"), "{tree:?}");
}

#[test]
fn what_did_not_change_is_not_sent_again_and_ids_stay() {
    let mut screen = Screen::new();
    let mut bridge = Bridge::default();
    let first = snapshot(&mut screen, &mut bridge);
    assert_eq!(screen.change(&mut bridge, Vec::new()).snapshot, None);
    screen.text.push('!');
    let second = screen
        .change(&mut bridge, Vec::new())
        .snapshot
        .expect("new");
    let ids = |s: &Snapshot| s.nodes.iter().map(|n| n.id).collect::<Vec<_>>();
    assert_eq!(ids(&first), ids(&second));
}

#[test]
fn a_double_tap_clicks_and_a_long_one_opens_the_menu() {
    let mut screen = Screen::new();
    let mut bridge = Bridge::default();
    let tree = snapshot(&mut screen, &mut bridge);
    let id = find(&tree, "Gửi").id;
    screen.frame(bridge.ask(id, Ask::Click, "", 1.0));
    assert_eq!((screen.pressed, screen.menu), (1, 0));
    screen.frame(bridge.ask(id, Ask::LongClick, "", 1.0));
    screen.frame(Vec::new());
    assert_eq!((screen.pressed, screen.menu), (1, 1));
    assert!(bridge.ask(9999, Ask::Click, "", 1.0).is_empty());
}

#[test]
fn a_field_takes_the_keyboard_and_text() {
    let mut screen = Screen::new();
    let mut bridge = Bridge::default();
    let tree = snapshot(&mut screen, &mut bridge);
    let field = tree.nodes[2].id;
    screen.frame(bridge.ask(field, Ask::Focus, "", 1.0));
    let after = screen
        .change(&mut bridge, Vec::new())
        .snapshot
        .expect("the focus moved");
    assert_eq!(after.focus, field);
    assert!(after.nodes[2].selection[0] >= 0, "{:?}", after.nodes[2]);
}

#[test]
fn a_live_region_is_said_once_for_each_change_and_not_explored() {
    let mut screen = Screen::new();
    let mut bridge = Bridge::default();
    screen.status = "đang gửi".into();
    let tree = snapshot(&mut screen, &mut bridge);
    assert!(tree.nodes.iter().all(|n| n.name != "đang gửi"));
    assert!(screen.change(&mut bridge, Vec::new()).announce.is_empty());
    screen.status = "đã gửi".into();
    screen.frame(Vec::new());
    let mut said = screen.change(&mut bridge, Vec::new()).announce;
    if said.is_empty() {
        said = screen.change(&mut bridge, Vec::new()).announce;
    }
    assert_eq!(said, ["đã gửi"]);
}

#[test]
fn nothing_behind_a_modal_can_be_reached() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    crate::focus_keys::install(&ctx);
    let mut bridge = Bridge::default();
    let mut tree = None;
    for _ in 0..3 {
        let mut out = ctx.run_ui(input(Vec::new()), |ui| {
            let _ = ui.button("behind");
            egui::Modal::new(egui::Id::unique("m")).show(ui.ctx(), |ui| {
                crate::modal::name_dialog(ui, "Hỏi");
                let _ = ui.button("yes");
            });
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("a tree");
        tree = bridge.update(&update).snapshot.or(tree);
    }
    let tree = tree.expect("a tree");
    let names: Vec<&str> = tree.nodes.iter().map(|n| n.name.as_str()).collect();
    assert!(names.contains(&"yes"), "{names:?}");
    assert!(!names.contains(&"behind"), "{names:?}");
}

#[test]
fn panes_are_read_one_after_the_other_and_each_from_the_top() {
    let view = |id, [l, t, r, b]: [i32; 4]| VNode {
        id,
        parent: -1,
        bounds: [l, t, r, b],
        ..VNode::default()
    };
    // As drawn: a bar at the bottom, the list, the header, the log.
    let drawn = vec![
        view(5, [200, 90, 300, 100]),
        view(1, [0, 0, 100, 10]),
        view(2, [0, 20, 100, 100]),
        view(3, [110, 0, 300, 10]),
        view(4, [110, 20, 250, 80]),
    ];
    let mut wide = drawn;
    wide[0].bounds = [110, 90, 300, 100];
    let ids: Vec<i32> = in_reading_order(wide).iter().map(|n| n.id).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
    // What overlaps stays as drawn: the later one is on top.
    let over = vec![view(1, [0, 0, 100, 100]), view(2, [10, 10, 20, 20])];
    let ids: Vec<i32> = in_reading_order(over).iter().map(|n| n.id).collect();
    assert_eq!(ids, [1, 2]);
}

#[test]
fn what_scrolls_is_held_by_a_list_a_reader_can_ask_for_more() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut bridge = Bridge::default();
    let mut tree = None;
    for _ in 0..3 {
        let mut out = ctx.run_ui(input(Vec::new()), |ui| {
            let _ = ui.button("above");
            let shown = egui::ScrollArea::vertical()
                .max_height(100.0)
                .show(ui, |ui| {
                    for row in 0..20 {
                        let _ = ui.button(format!("row {row}"));
                    }
                });
            crate::components::scroll::finger_scroll(ui, &shown);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("a tree");
        tree = bridge.update(&update).snapshot.or(tree);
    }
    let tree = tree.expect("a tree");
    let list = tree
        .nodes
        .iter()
        .find(|n| n.role == role::LIST)
        .expect("list");
    assert_eq!(find(&tree, "above").parent, -1);
    assert_eq!(find(&tree, "row 0").parent, list.id);
    assert!(!bridge.ask(list.id, Ask::ScrollForward, "", 1.0).is_empty());
}
