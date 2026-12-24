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
    let mut bench = bench(vec2(800.0, 360.0), InputMode::Touch);
    let names = [
        t("rail.messages"),
        t("rail.contacts"),
        t("rail.starred"),
        t("rail.storage"),
        t("rail.tools"),
        t("info.settings"),
        t("rail.hide_sidebar"),
    ];
    let all = nodes(&mut bench);
    let rail: Vec<&Node> = names.iter().filter_map(|n| find(&all, n)).collect();
    assert_eq!(rail.len(), names.len());
    for (i, a) in rail.iter().enumerate() {
        for b in &rail[i + 1..] {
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
    let toggle = find(&all, t("rail.hide_sidebar")).expect("the toggle");
    assert!(
        toggle.rect.y0 >= 0.0 && toggle.rect.y1 <= 360.0,
        "{:?}",
        toggle.rect
    );
    let at = centre(toggle);
    click(&mut bench, at);
    assert!(find(&nodes(&mut bench), t("rail.show_sidebar")).is_some());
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
