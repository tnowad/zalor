//! The chat list, the rail and the list pages in every window size, with a mouse and under a
//! finger: nothing is wider than the window, touch targets are finger-sized, and a drag that
//! starts on a row scrolls.

use egui::{Event, Pos2, Vec2, accesskit, pos2, vec2};
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody,
    MsgId, Preview, Reactions, Timestamp, UserId,
};

use crate::i18n::t;
use crate::input_mode::{self, InputMode};
use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;

const SIZES: [(f32, f32); 5] = [
    (320.0, 568.0),
    (360.0, 800.0),
    (800.0, 360.0),
    (768.0, 1024.0),
    (1280.0, 800.0),
];
/// Past this the window shows the conversation, which is another screen's.
const LIST_EDGE: f64 = 330.0;

fn model() -> SharedModel {
    let (tx, commands) = std::sync::mpsc::channel();
    // Nothing answers: the commands are dropped with the receiver.
    drop(commands);
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let mut chats = Vec::new();
        for i in 0..30 {
            let mut c = Conversation::new(
                ConvId::new(format!("g:{i}")),
                ConversationKind::Group { member_count: 7 },
                format!("Nhóm {i} có một cái tên rất dài để phải cắt bớt"),
            );
            c.unread = i;
            c.last_activity = Timestamp(1_700_000_000_000 - i64::from(i));
            c.last_message = Some(Preview {
                sender: UserId::new("me"),
                text: "xin chào".into(),
                ts: c.last_activity,
            });
            chats.push(c);
        }
        core.apply(ClientEvent::ConversationsLoaded(chats));
        let conv = ConvId::new("g:0");
        core.apply(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: vec![IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("me"),
                ts: Timestamp(1_700_000_000_000),
                body: MessageBody::Text("tin nhắn đánh dấu sao".into()),
                reactions: Reactions::default(),
            }],
            has_older: false,
        });
        let state = core.state_mut();
        let uid = state
            .messages(&conv)
            .and_then(|w| w.by_server_id(&MsgId::new("m1")))
            .map(|m| m.uid)
            .expect("the message");
        assert!(state.set_starred(&conv, uid, true, Timestamp(1_700_000_000_000)));
    }
    model
}

fn bench(size: Vec2, mode: InputMode) -> Bench {
    let mut bench = Bench::new(model(), size);
    bench.ctx.enable_accesskit();
    input_mode::set(&bench.ctx, mode);
    bench.settle(20);
    bench
}

struct Node {
    role: accesskit::Role,
    name: String,
    rect: accesskit::Rect,
}

fn nodes(bench: &mut Bench) -> Vec<Node> {
    // The tree is rebuilt each pass; two of them so scroll areas have their sizes.
    bench.frame(Vec::new());
    let (output, _) = bench.run(Vec::new());
    output
        .platform_output
        .accesskit_update
        .expect("accesskit is on")
        .nodes
        .iter()
        .filter_map(|(_, n)| {
            Some(Node {
                role: n.role(),
                name: n.label().unwrap_or_default().to_owned(),
                rect: n.bounds()?,
            })
        })
        .collect()
}

fn find<'a>(nodes: &'a [Node], name: &str) -> Option<&'a Node> {
    nodes.iter().find(|n| n.name == name)
}

fn centre(n: &Node) -> Pos2 {
    #[allow(clippy::cast_possible_truncation, reason = "window coordinates")]
    pos2(
        f64::midpoint(n.rect.x0, n.rect.x1) as f32,
        f64::midpoint(n.rect.y0, n.rect.y1) as f32,
    )
}

/// The two orders a finger's events arrive in: `egui-winit` sends the touch before the emulated
/// mouse, the web build after it.
#[derive(Clone, Copy, Debug)]
enum Order {
    Winit,
    Web,
}

const ORDERS: [Order; 2] = [Order::Winit, Order::Web];

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn touch(phase: egui::TouchPhase, pos: Pos2) -> Event {
    Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    }
}

impl Order {
    fn down(self, p: Pos2) -> Vec<Event> {
        let start = touch(egui::TouchPhase::Start, p);
        match self {
            Self::Winit => vec![start, Event::PointerMoved(p), button(p, true)],
            Self::Web => vec![button(p, true), start],
        }
    }

    fn moved(self, p: Pos2) -> Vec<Event> {
        let moved = touch(egui::TouchPhase::Move, p);
        match self {
            Self::Winit => vec![moved, Event::PointerMoved(p)],
            Self::Web => vec![Event::PointerMoved(p), moved],
        }
    }

    fn up(self, p: Pos2) -> Vec<Event> {
        let end = touch(egui::TouchPhase::End, p);
        match self {
            Self::Winit => vec![end, button(p, false), Event::PointerGone],
            Self::Web => vec![button(p, false), Event::PointerGone, end],
        }
    }
}

fn tap(bench: &mut Bench, order: Order, at: Pos2) {
    bench.frame(order.down(at));
    bench.frame(order.up(at));
    bench.settle(20);
}

fn swipe(bench: &mut Bench, order: Order, from: Pos2, dy: f32) {
    bench.frame(order.down(from));
    let mut at = from;
    for _ in 0..8 {
        at.y += dy / 8.0;
        bench.frame(order.moved(at));
    }
    bench.frame(order.up(at));
    bench.settle(200);
}

/// A click with the pointer in use.
fn click(bench: &mut Bench, at: Pos2) {
    if input_mode::is_touch(&bench.ctx) {
        tap(bench, Order::Winit, at);
    } else {
        bench.frame(vec![Event::PointerMoved(at), button(at, true)]);
        bench.frame(vec![button(at, false)]);
        bench.frame(vec![Event::PointerGone]);
        bench.settle(20);
    }
}

/// The controls of the list column: inside the window, and finger-sized under a finger.
fn check(bench: &mut Bench, mode: InputMode, what: &str) {
    use accesskit::Role;
    let width = f64::from(bench.size().x);
    let single = bench.app.mode().single_pane();
    let all = nodes(bench);
    let mut seen = 0;
    for n in &all {
        let control = matches!(
            n.role,
            Role::Button | Role::Tab | Role::CheckBox | Role::ComboBox | Role::TextInput
        );
        if !control || (!single && n.rect.x0 >= LIST_EDGE) {
            continue;
        }
        seen += 1;
        let at = format!("{what}: {:?} {:?} {:?}", n.role, n.name, n.rect);
        assert!(n.rect.x0 >= -0.5 && n.rect.x1 <= width + 0.5, "{at}");
        if mode == InputMode::Touch {
            assert!(n.rect.height() >= 43.5 && n.rect.width() >= 43.5, "{at}");
        }
    }
    assert!(seen > 3, "{what}: only {seen} controls");
    // Whatever is on screen, a menu or dialog included, is readable.
    let (output, _) = bench.run(Vec::new());
    let faint = crate::painted_checks::faint(&output.shapes);
    assert!(faint.is_empty(), "{what}: {faint:#?}");
}

#[test]
fn the_lists_fit_every_window_with_a_mouse_and_a_finger() {
    for (width, height) in SIZES {
        for mode in [InputMode::Mouse, InputMode::Touch] {
            let mut bench = bench(vec2(width, height), mode);
            let what = format!("{width}x{height} {mode:?}");
            check(&mut bench, mode, &format!("{what} chats"));
            for page in [
                t("rail.starred"),
                t("rail.todo"),
                t("rail.storage"),
                t("rail.messages"),
            ] {
                let all = nodes(&mut bench);
                // A short window's rail scrolls; its upper tiles are in sight at the top.
                if let Some(tile) = find(&all, page) {
                    let at = centre(tile);
                    click(&mut bench, at);
                    check(&mut bench, mode, &format!("{what} {page}"));
                }
            }
        }
    }
}

#[test]
fn the_rail_scrolls_in_a_short_window_and_collapses_the_sidebar() {
    for os in [
        egui::os::OperatingSystem::Nix,
        egui::os::OperatingSystem::Mac,
    ] {
        the_short_rail_on(os);
    }
}

fn the_short_rail_on(os: egui::os::OperatingSystem) {
    let mut bench = bench(vec2(800.0, 360.0), InputMode::Touch);
    bench.ctx.set_os(os);
    bench.settle(5);
    // The toggle's words end in this system's keys.
    let keys = crate::shortcuts::keys_text(&bench.ctx, crate::shortcuts::Action::ToggleSidebar);
    let with_keys = |words: &str| words.replace("Ctrl+Shift+B", &keys);
    let hide = with_keys(t("rail.hide_sidebar"));
    let names = [
        t("rail.messages"),
        t("rail.contacts"),
        t("rail.starred"),
        t("rail.storage"),
        t("rail.tools"),
        t("info.settings"),
        hide.as_str(),
    ];
    let all = nodes(&mut bench);
    // Settings is in reach before anything is scrolled.
    let settings = find(&all, t("info.settings")).expect("Settings");
    assert!(
        settings.rect.y0 >= 0.0 && settings.rect.y1 <= 360.0,
        "{:?}",
        settings.rect
    );
    let rail: Vec<&Node> = names.iter().filter_map(|n| find(&all, n)).collect();
    assert_eq!(rail.len(), names.len());
    // The tiles that scroll may be under the fold, where Settings stays; they are apart from
    // each other.
    let scrolling: Vec<&&Node> = rail.iter().filter(|n| n.name != settings.name).collect();
    for (i, a) in scrolling.iter().enumerate() {
        for b in &scrolling[i + 1..] {
            let apart = a.rect.y1 <= b.rect.y0 || b.rect.y1 <= a.rect.y0;
            assert!(apart, "{} overlaps {}", a.name, b.name);
        }
    }
    // Scroll to the end of the rail and press the toggle.
    bench.frame(vec![
        Event::PointerMoved(pos2(30.0, 180.0)),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -2000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    bench.settle(60);
    let all = nodes(&mut bench);
    let toggle = find(&all, &hide).expect("the toggle");
    let settings = find(&all, t("info.settings")).expect("Settings");
    assert!(toggle.rect.y1 <= settings.rect.y0, "{:?}", toggle.rect);
    assert!(
        toggle.rect.y0 >= 0.0 && toggle.rect.y1 <= 360.0,
        "{:?}",
        toggle.rect
    );
    let at = centre(toggle);
    click(&mut bench, at);
    assert!(find(&nodes(&mut bench), &with_keys(t("rail.show_sidebar"))).is_some());
}

/// The top of the row of chat `n`, while it is drawn.
fn row_top(bench: &mut Bench, n: u32) -> Option<f64> {
    let name = format!("Nhóm {n} ");
    nodes(bench)
        .into_iter()
        .find(|node| node.name.starts_with(&name))
        .map(|node| node.rect.y0)
}

fn active(bench: &Bench) -> Option<ConvId> {
    bench.app.model().lock().state().active().cloned()
}

#[track_caller]
fn assert_swipe_scrolls(bench: &mut Bench, order: Order, what: &str) {
    let before = row_top(bench, 3).expect("the row");
    swipe(bench, order, pos2(180.0, 450.0), -240.0);
    let after = row_top(bench, 3);
    assert!(
        after.is_none_or(|y| y < before - 100.0),
        "{what} {order:?}: {before} {after:?}"
    );
    assert_eq!(active(bench), None, "{what} {order:?}");
}

#[test]
fn the_first_finger_drag_of_a_session_scrolls_the_chat_list() {
    for order in ORDERS {
        // No touch screen seen and no mode set: a session that starts with this finger.
        let mut bench = Bench::new(model(), vec2(360.0, 640.0));
        bench.ctx.enable_accesskit();
        bench.settle(20);
        assert_swipe_scrolls(&mut bench, order, "first touch");
    }
}

#[test]
fn a_finger_drag_scrolls_the_chat_list_right_after_the_mouse() {
    for order in ORDERS {
        let mut bench = bench(vec2(360.0, 640.0), InputMode::Mouse);
        tap(&mut bench, order, pos2(180.0, 40.0));
        bench.frame(vec![Event::PointerMoved(pos2(200.0, 300.0))]);
        bench.settle(20);
        assert_swipe_scrolls(&mut bench, order, "after the mouse");
    }
}

#[test]
fn a_tap_opens_a_row_and_a_long_press_its_menu_from_the_first_touch_on() {
    for order in ORDERS {
        let mut first = Bench::new(model(), vec2(360.0, 640.0));
        first.ctx.enable_accesskit();
        first.settle(20);
        let row = centre(
            nodes(&mut first)
                .iter()
                .find(|n| n.name.starts_with("Nhóm 1 "))
                .expect("the row"),
        );
        tap(&mut first, order, row);
        assert_eq!(active(&first), Some(ConvId::new("g:1")), "{order:?}");

        let mut held = Bench::new(model(), vec2(360.0, 640.0));
        held.ctx.enable_accesskit();
        held.settle(20);
        held.frame(order.down(row));
        // Past egui's long-press delay.
        for _ in 0..90 {
            held.frame(Vec::new());
        }
        held.frame(order.up(row));
        held.settle(20);
        let menu = nodes(&mut held);
        assert!(
            find(&menu, t("select.menu")).is_some(),
            "{order:?}: no row menu"
        );
        assert_eq!(active(&held), None, "{order:?}");
    }
}

#[test]
fn a_starred_message_can_be_unstarred_without_hover() {
    let mut bench = bench(vec2(360.0, 800.0), InputMode::Touch);
    let all = nodes(&mut bench);
    let at = centre(find(&all, t("rail.starred")).expect("the Starred tab"));
    click(&mut bench, at);
    let all = nodes(&mut bench);
    assert!(find(&all, t("msg.unstar")).is_some());
}

/// Opens the search box's recent panel, the notification center and the search results.
#[test]
fn search_and_notifications_fit_every_window() {
    use egui::accesskit::Role;
    for (width, height) in SIZES {
        for mode in [InputMode::Mouse, InputMode::Touch] {
            let what = format!("{width}x{height} {mode:?}");
            let mut bench = bench(vec2(width, height), mode);
            let field = centre(
                nodes(&mut bench)
                    .iter()
                    .find(|n| n.role == Role::TextInput)
                    .expect("the search box"),
            );
            click(&mut bench, field);
            check(&mut bench, mode, &format!("{what} recent"));
            let all = nodes(&mut bench);
            let chip = centre(find(&all, t("noti.mention")).expect("the chip"));
            click(&mut bench, chip);
            check(&mut bench, mode, &format!("{what} notifications"));
            let all = nodes(&mut bench);
            let back = centre(find(&all, t("conv.back")).expect("back"));
            click(&mut bench, back);
            let field = centre(
                nodes(&mut bench)
                    .iter()
                    .find(|n| n.role == Role::TextInput)
                    .expect("the search box"),
            );
            click(&mut bench, field);
            bench.frame(vec![Event::Text("Nh".into())]);
            bench.settle(20);
            assert!(
                nodes(&mut bench)
                    .iter()
                    .any(|n| n.name.starts_with("Nhóm 1 ")),
                "{what}: no results"
            );
            check(&mut bench, mode, &format!("{what} results"));
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Dialog {
    DeleteChat,
    Labels,
    AddToGroup,
    Nickname,
    Unfriend,
    Report,
    Pin,
    DeleteSelected,
    Forward,
    TaskEditor,
    Documents,
}

const DIALOGS: [Dialog; 11] = [
    Dialog::DeleteChat,
    Dialog::Labels,
    Dialog::AddToGroup,
    Dialog::Nickname,
    Dialog::Unfriend,
    Dialog::Report,
    Dialog::Pin,
    Dialog::DeleteSelected,
    Dialog::Forward,
    Dialog::TaskEditor,
    Dialog::Documents,
];

/// Draws `dialog` alone and returns what is in the accessibility tree.
fn dialog_nodes(dialog: Dialog, size: Vec2, mode: InputMode) -> Vec<Node> {
    use crate::row_dialogs::{Extra, RowDialogs};
    let model = model();
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    ctx.enable_accesskit();
    input_mode::set(&ctx, mode);
    // A person to be the peer of the 1-1 extras.
    let peer = ConvId::new("u:1");
    model
        .lock()
        .apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            peer.clone(),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Bạn".to_owned(),
        )]));
    let chat = ConvId::new("g:0");
    let mut pending = Some(chat.clone());
    let mut labels = crate::chat_list_menu::LabelManager::default();
    labels.open();
    let mut rows = RowDialogs::default();
    let extra = match dialog {
        Dialog::AddToGroup => Some(Extra::AddToGroup),
        Dialog::Nickname => Some(Extra::Nickname),
        Dialog::Unfriend => Some(Extra::Unfriend),
        Dialog::Report => Some(Extra::Report),
        _ => None,
    };
    if let Some(extra) = extra {
        rows.open(extra, &peer, model.lock().state());
    } else if matches!(dialog, Dialog::Pin) {
        rows.open_pin(None);
    }
    let mut selection = crate::chat_select::Selection::default();
    selection.ask_delete(vec![chat.clone()]);
    let uid = model
        .lock()
        .state()
        .messages(&chat)
        .and_then(|w| w.by_server_id(&MsgId::new("m1")))
        .map(|m| m.uid)
        .expect("the message");
    let mut forward = crate::forward_dialog::ForwardDialog::new(chat.clone(), uid);
    let mut todo = crate::todo_ui::TodoUi::default();
    todo.open_editor(Some(chat.clone()));
    let mut documents = crate::my_docs_picker::MyDocsPicker::default();
    let mut all = Vec::new();
    for frame in 0..6 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(f64::from(frame) / 60.0),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            let mut core = model.lock();
            match dialog {
                Dialog::DeleteChat => {
                    crate::chat_list_menu::delete_dialog(&ctx, core.state(), &mut pending);
                }
                Dialog::Labels => {
                    labels.show(&ctx, core.state());
                }
                Dialog::AddToGroup
                | Dialog::Nickname
                | Dialog::Unfriend
                | Dialog::Report
                | Dialog::Pin => rows.show(&ctx, &mut core),
                Dialog::DeleteSelected => {
                    selection.dialogs(&ctx, core.state());
                }
                Dialog::Forward => {
                    forward.show(&ctx, core.state());
                }
                Dialog::TaskEditor => todo.dialogs(&ctx, &mut core),
                Dialog::Documents => {
                    documents.show(&ctx, core.state());
                }
            }
        });
        output.textures_delta.clear();
        if let Some(update) = output.platform_output.accesskit_update {
            all = update
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    Some(Node {
                        role: n.role(),
                        name: n.label().unwrap_or_default().to_owned(),
                        rect: n.bounds()?,
                    })
                })
                .collect();
        }
    }
    all
}

#[test]
fn the_dialogs_fit_every_window_with_a_mouse_and_a_finger() {
    use egui::accesskit::Role;
    let mut wrong = Vec::new();
    for (width, height) in SIZES {
        for mode in [InputMode::Mouse, InputMode::Touch] {
            for dialog in DIALOGS {
                let all = dialog_nodes(dialog, vec2(width, height), mode);
                let mut seen = 0;
                for n in &all {
                    if !matches!(
                        n.role,
                        Role::Button
                            | Role::CheckBox
                            | Role::RadioButton
                            | Role::Switch
                            | Role::ComboBox
                            | Role::TextInput
                    ) {
                        continue;
                    }
                    seen += 1;
                    let at = format!("{width}x{height} {mode:?} {dialog:?}: {:?}", n.role);
                    let at = format!("{at} {:?} {:?}", n.name, n.rect);
                    let inside = n.rect.x0 >= -0.5 && n.rect.x1 <= f64::from(width) + 0.5;
                    // Text fields have the height of their text box, inside a finger-sized frame.
                    let big = mode == InputMode::Mouse
                        || n.role == Role::TextInput
                        || (n.rect.height() >= 43.5 && n.rect.width() >= 43.5);
                    if !inside || !big {
                        wrong.push(at);
                    }
                }
                assert!(seen > 0, "{width}x{height} {dialog:?}: nothing drawn");
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_unstar_button_is_reached_and_pressed_with_the_keyboard() {
    let mut bench = bench(vec2(1280.0, 800.0), InputMode::Mouse);
    let all = nodes(&mut bench);
    let at = centre(find(&all, t("rail.starred")).expect("the Starred tab"));
    click(&mut bench, at);
    let key = |key: egui::Key| {
        let press = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        [vec![press(true)], vec![press(false)]]
    };
    // Tab until the button has the focus.
    let mut reached = false;
    for _ in 0..40 {
        for events in key(egui::Key::Tab) {
            bench.frame(events);
        }
        let (output, _) = bench.run(Vec::new());
        let update = output.platform_output.accesskit_update.expect("accesskit");
        reached = update
            .nodes
            .iter()
            .any(|(id, n)| *id == update.focus && n.label() == Some(t("msg.unstar")));
        if reached {
            break;
        }
    }
    assert!(reached, "the unstar button never had the focus");
    for events in key(egui::Key::Enter) {
        bench.frame(events);
    }
    bench.settle(20);
    assert!(find(&nodes(&mut bench), t("msg.unstar")).is_none());
}

/// A row menu's submenu still opens from inside the scrolling menu body, and its item acts.
#[test]
fn a_submenu_of_the_row_menu_opens_and_acts_in_a_short_window() {
    for (size, mode) in [
        (vec2(1280.0, 800.0), InputMode::Mouse),
        (vec2(800.0, 360.0), InputMode::Mouse),
        (vec2(800.0, 360.0), InputMode::Touch),
    ] {
        let mut bench = bench(size, mode);
        let row = |bench: &mut Bench| {
            let all = nodes(bench);
            centre(
                all.iter()
                    .find(|n| n.name.starts_with("Nhóm 1 "))
                    .expect("the row"),
            )
        };
        let open_menu = |bench: &mut Bench, at: Pos2| {
            if mode == InputMode::Touch {
                bench.frame(Order::Winit.down(at));
                for _ in 0..90 {
                    bench.frame(Vec::new());
                }
                bench.frame(Order::Winit.up(at));
            } else {
                let right = |pressed| Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                bench.frame(vec![Event::PointerMoved(at), right(true)]);
                bench.frame(vec![right(false)]);
            }
            bench.settle(20);
        };
        let at = row(&mut bench);
        open_menu(&mut bench, at);
        let press = |bench: &mut Bench, start: &str| {
            let all = nodes(bench);
            let names: Vec<&str> = all.iter().map(|n| n.name.as_str()).collect();
            let item = all
                .iter()
                .find(|n| n.name.starts_with(start))
                .unwrap_or_else(|| panic!("{size:?} {mode:?}: no {start:?} in {names:?}"));
            let at = centre(item);
            click(bench, at);
        };
        press(&mut bench, t("mute.mute"));
        press(&mut bench, t("mute.forever"));
        let at = row(&mut bench);
        open_menu(&mut bench, at);
        assert!(
            find(&nodes(&mut bench), t("mute.turn_on")).is_some(),
            "{size:?} {mode:?}: not muted"
        );
    }
}
