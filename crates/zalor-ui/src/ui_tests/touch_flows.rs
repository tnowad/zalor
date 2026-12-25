//! Real touch events (land, move, lift, several fingers) played through the main screens: what
//! each gesture does, and that none does anything by accident.

use egui::{Event, Pos2, Rect, TouchPhase, Vec2, pos2, vec2};
use zalor_model::Command;

use crate::i18n::t;
use crate::input_mode::{self, InputMode};
use crate::perf_tests::Bench;
use crate::test_support::{LONG, chats, texts};

const PHONE: Vec2 = vec2(360.0, 800.0);

fn touch(id: u64, phase: TouchPhase, pos: Pos2) -> Event {
    Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(id),
        phase,
        pos,
        force: None,
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The first finger, as `egui-winit` reports it: the touch, and the pointer with it.
fn down(pos: Pos2) -> Vec<Event> {
    vec![
        touch(1, TouchPhase::Start, pos),
        Event::PointerMoved(pos),
        button(pos, true),
    ]
}

fn moved(pos: Pos2) -> Vec<Event> {
    vec![touch(1, TouchPhase::Move, pos), Event::PointerMoved(pos)]
}

fn up(pos: Pos2) -> Vec<Event> {
    vec![
        touch(1, TouchPhase::End, pos),
        button(pos, false),
        Event::PointerGone,
    ]
}

fn idle(bench: &mut Bench, n: usize) -> egui::FullOutput {
    for _ in 1..n {
        bench.run(Vec::new());
    }
    bench.run(Vec::new()).0
}

fn tap(bench: &mut Bench, pos: Pos2) -> egui::FullOutput {
    bench.run(down(pos));
    bench.run(up(pos));
    idle(bench, 3)
}

/// A finger resting well past a long press.
fn hold(bench: &mut Bench, pos: Pos2) -> egui::FullOutput {
    bench.run(down(pos));
    idle(bench, 45);
    bench.run(up(pos));
    idle(bench, 3)
}

fn drag(bench: &mut Bench, from: Pos2, by: Vec2) -> egui::FullOutput {
    bench.run(down(from));
    for step in [0.25, 0.5, 0.75, 1.0] {
        bench.run(moved(from + by * step));
    }
    bench.run(up(from + by));
    idle(bench, 3)
}

/// Two fingers land on and beside `pos` and lift, the first of them last.
fn two_fingers(bench: &mut Bench, pos: Pos2) -> egui::FullOutput {
    let other = pos + vec2(-60.0, 60.0);
    bench.run(down(pos));
    bench.run(vec![touch(2, TouchPhase::Start, other)]);
    bench.run(vec![touch(2, TouchPhase::End, other)]);
    bench.run(up(pos));
    idle(bench, 3)
}

fn middle(r: egui::accesskit::Rect) -> Pos2 {
    #[expect(clippy::cast_possible_truncation, reason = "screen points")]
    let at = pos2((r.x0 + r.x1) as f32 / 2.0, (r.y0 + r.y1) as f32 / 2.0);
    at
}

/// The chat list of a phone, and the middle of its first row.
fn chat_list() -> (Bench, Pos2) {
    let (model, _commands) = chats();
    let mut bench = Bench::new(model, PHONE);
    input_mode::set(&bench.ctx, InputMode::Touch);
    bench.settle(20);
    let at = first_row(&mut bench);
    (bench, at)
}

fn first_row(bench: &mut Bench) -> Pos2 {
    let output = idle(bench, 2);
    crate::test_support::painted(&output)
        .into_iter()
        .find(|(words, _)| LONG.starts_with(words.trim_end_matches('…')) && words.len() > 8)
        .map(|(_, at)| at)
        .unwrap_or_else(|| panic!("no chat row: {:?}", texts(&output)))
}

fn open_chat(bench: &Bench) -> bool {
    bench.app.model().lock().state().active().is_some()
}

fn menu_open(bench: &Bench) -> bool {
    egui::Popup::is_any_open(&bench.ctx)
}

#[test]
fn a_tap_on_a_chat_row_opens_it() {
    let (mut bench, row) = chat_list();
    tap(&mut bench, row);
    assert!(open_chat(&bench));
    assert!(!menu_open(&bench));
}

#[test]
fn a_long_press_on_a_chat_row_opens_its_menu_and_presses_nothing() {
    let (mut bench, row) = chat_list();
    let output = hold(&mut bench, row);
    assert!(menu_open(&bench), "{:?}", texts(&output));
    assert!(!open_chat(&bench));
}

#[test]
fn a_swipe_to_the_left_on_a_chat_row_opens_its_menu() {
    let (mut bench, row) = chat_list();
    let output = drag(&mut bench, row + vec2(60.0, 0.0), vec2(-140.0, 4.0));
    assert!(menu_open(&bench), "{:?}", texts(&output));
    assert!(!open_chat(&bench));
}

#[test]
fn a_scroll_or_two_fingers_on_a_chat_row_do_nothing() {
    for by in [vec2(0.0, -120.0), vec2(-40.0, -120.0), vec2(140.0, 0.0)] {
        let (mut bench, row) = chat_list();
        drag(&mut bench, row, by);
        assert!(!menu_open(&bench), "{by}");
        assert!(!open_chat(&bench), "{by}");
    }
    let (mut bench, row) = chat_list();
    two_fingers(&mut bench, row);
    assert!(!open_chat(&bench));
    assert!(!menu_open(&bench));
    // And the next single tap works again.
    tap(&mut bench, row);
    assert!(open_chat(&bench));
}

/// The send button of an open chat with a draft, and what the client was asked to do.
#[test]
fn two_fingers_do_not_send_and_one_does() {
    let (model, commands) = chats();
    let mut bench = Bench::new(model, PHONE);
    input_mode::set(&bench.ctx, InputMode::Touch);
    bench.ctx.enable_accesskit();
    let conv = zalor_model::ConvId::new("u:2");
    bench
        .app
        .model()
        .lock()
        .state_mut()
        .open_conversation(&conv);
    bench.settle(20);
    let update = idle(&mut bench, 2).platform_output.accesskit_update;
    let field = update
        .expect("a tree")
        .nodes
        .iter()
        .find(|(_, node)| node.role() == egui::accesskit::Role::MultilineTextInput)
        .and_then(|(_, node)| node.bounds())
        .map(middle)
        .expect("the message box");
    tap(&mut bench, field);
    bench.run(vec![Event::Text("xin chào".into())]);
    let update = idle(&mut bench, 3).platform_output.accesskit_update;
    let send = crate::responsive_tests::pressables(&update.expect("a tree"))
        .find(|(_, node, _)| node.label() == Some(t("composer.send_tip")))
        .map(|(_, _, r)| middle(r))
        .unwrap_or_else(|| {
            let update = idle(&mut bench, 1).platform_output.accesskit_update;
            let labels: Vec<_> = crate::responsive_tests::pressables(&update.expect("a tree"))
                .filter_map(|(_, node, _)| node.label().map(str::to_owned))
                .collect();
            panic!("no send button: {labels:?}")
        });
    let sent = || {
        std::iter::from_fn(|| commands.try_recv().ok())
            .any(|c| matches!(c, Command::SendText { .. } | Command::SendRich { .. }))
    };
    two_fingers(&mut bench, send);
    assert!(!sent(), "two fingers sent");
    hold(&mut bench, send);
    assert!(!sent(), "a long press sent");
    // Whatever the long press opened goes first, as with a tap outside.
    egui::Popup::close_all(&bench.ctx);
    idle(&mut bench, 3);
    drag(&mut bench, send, vec2(0.0, -100.0));
    assert!(!sent(), "a drag from the button sent");
    tap(&mut bench, send);
    assert!(sent(), "a tap did not send");
}

#[test]
fn switching_between_finger_and_mouse_in_one_session() {
    let (mut bench, row) = chat_list();
    let timing = |bench: &Bench| bench.ctx.options(|o| o.input_options.max_click_duration);
    let grab = |bench: &Bench| bench.ctx.global_style().interaction.resize_grab_radius_side;
    assert_eq!((timing(&bench), grab(&bench)), (0.5, 22.0));
    bench.run(vec![Event::PointerMoved(row)]);
    idle(&mut bench, 2);
    assert_eq!(input_mode::mode(&bench.ctx), InputMode::Mouse);
    assert!(timing(&bench) > 0.5);
    assert!(grab(&bench) < 22.0);
    // The rows are smaller for a mouse.
    let row = first_row(&mut bench);
    bench.run(vec![Event::PointerMoved(row)]);
    // The right button opens the menu a long press does.
    let right = |pressed| Event::PointerButton {
        pos: row,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![right(true)]);
    bench.run(vec![right(false)]);
    idle(&mut bench, 3);
    assert!(menu_open(&bench));
    egui::Popup::close_all(&bench.ctx);
    idle(&mut bench, 2);
    hold(&mut bench, row);
    assert_eq!(input_mode::mode(&bench.ctx), InputMode::Touch);
    assert_eq!((timing(&bench), grab(&bench)), (0.5, 22.0));
    assert!(menu_open(&bench));
}

#[test]
fn a_finger_drags_a_folder_row_by_its_grip() {
    let (model, _commands) = chats();
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    input_mode::set(&ctx, InputMode::Touch);
    ctx.enable_accesskit();
    let mut dialog = crate::folder_dialog::FolderDialog::default();
    dialog.open();
    let mut time = 0.0;
    let mut run = |events: Vec<Event>| {
        time += 1.0 / 60.0;
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, PHONE)),
            time: Some(time),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| dialog.show(ui.ctx(), &mut model.lock()));
        output.textures_delta.clear();
        output
    };
    let slots = || model.lock().state().arrangement().slots();
    for _ in 0..3 {
        run(Vec::new());
    }
    let update = run(Vec::new()).platform_output.accesskit_update;
    let grips: Vec<Pos2> = crate::responsive_tests::pressables(&update.expect("a tree"))
        .filter(|(_, node, _)| {
            let prefix = t("folders.drag").split("{name}").next().unwrap_or_default();
            node.label().is_some_and(|l| l.starts_with(prefix))
        })
        .map(|(_, _, r)| middle(r))
        .collect();
    assert!(grips.len() >= 2, "{grips:?}");
    let before = slots();
    let (from, to) = (grips[0], grips[1]);
    run(down(from));
    for step in 1..=8 {
        #[expect(clippy::cast_precision_loss, reason = "eight steps")]
        let at = from + (to - from) * (step as f32 / 8.0);
        run(moved(at));
    }
    run(up(to));
    run(Vec::new());
    let after = slots();
    assert_eq!((after[0], after[1]), (before[1], before[0]), "{after:?}");
}
