//! What one press sends goes once, and what was chosen in a file dialog waits for Send.

use zalor_model::Command;

use super::a11y_walk_tests::mixed;
use super::back::tests::Screen;
use super::paste_tests::sends;

fn at(s: &Screen, label: &str) -> egui::Pos2 {
    s.ctx.enable_accesskit();
    let tree = s.tree();
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label().is_some_and(|l| l.contains(label)))
        .unwrap_or_else(|| panic!("no {label}"));
    let b = node.bounds().expect("bounds");
    #[expect(clippy::cast_possible_truncation, reason = "points of a screen")]
    egui::pos2(
        f32::midpoint(b.x0 as f32, b.x1 as f32),
        f32::midpoint(b.y0 as f32, b.y1 as f32),
    )
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn press(s: &mut Screen, pos: egui::Pos2) {
    s.frame(vec![egui::Event::PointerMoved(pos), button(pos, true)]);
    s.frame(vec![button(pos, false)]);
}

fn texts(s: &Screen) -> usize {
    sends(s).len()
}

#[test]
fn a_double_click_on_the_like_sends_one() {
    let mut s = mixed((1280.0, 800.0));
    s.open_chat();
    s.settle();
    sends(&s);
    let like = at(&s, crate::i18n::t("composer.like"));
    press(&mut s, like);
    press(&mut s, like);
    press(&mut s, like);
    s.settle();
    assert_eq!(texts(&s), 1);
}

#[test]
fn a_long_press_or_a_drag_on_the_like_sends_nothing() {
    let mut s = mixed((1280.0, 800.0));
    s.open_chat();
    s.settle();
    sends(&s);
    let like = at(&s, crate::i18n::t("composer.like"));
    s.frame(vec![egui::Event::PointerMoved(like), button(like, true)]);
    for _ in 0..90 {
        s.frame(Vec::new());
    }
    s.frame(vec![button(like, false)]);
    s.settle();
    assert_eq!(texts(&s), 0, "a long press");
    let off = like + egui::vec2(0.0, -40.0);
    s.frame(vec![button(like, true)]);
    s.frame(vec![egui::Event::PointerMoved(off)]);
    s.frame(vec![egui::Event::PointerMoved(like)]);
    s.frame(vec![button(like, false)]);
    s.settle();
    assert_eq!(texts(&s), 0, "a drag");
}

/// Send turns into the like under the pointer: the second press of a double click must not
/// send it.
#[test]
fn a_double_click_on_send_sends_the_words_only() {
    let mut s = mixed((1280.0, 800.0));
    s.open_chat();
    s.settle();
    s.ctx
        .memory_mut(|m| m.request_focus(crate::composer::input_id()));
    s.settle();
    s.frame(vec![egui::Event::Text("xin chào".into())]);
    s.settle();
    sends(&s);
    let paper_plane = at(&s, crate::i18n::t("composer.send_tip"));
    press(&mut s, paper_plane);
    press(&mut s, paper_plane);
    s.settle();
    let sent: Vec<Command> = s.rig.commands.try_iter().collect();
    let texts = sent
        .iter()
        .filter(|c| matches!(c, Command::SendText { .. }))
        .count();
    assert_eq!(texts, 1, "{sent:?}");
}

/// A tap that stops a flicked list lands on a tile, and sends nothing; the next tap does.
#[test]
fn a_tap_that_stops_a_gliding_list_is_no_press() {
    use egui::{Event, TouchPhase, pos2};

    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::focus_keys::install(&ctx);
    let mut time = 0.0;
    let (mut sent, mut clicked) = (0, 0);
    let mut frame = |events: Vec<Event>, sent: &mut u32, clicked: &mut u32| {
        time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 400.0),
            )),
            time: Some(time),
            events,
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let list = egui::ScrollArea::vertical().show(ui, |ui| {
                for n in 0..200 {
                    let button = ui.add_sized([280.0, 40.0], egui::Button::new(n.to_string()));
                    *sent += u32::from(crate::front::one_press(&button));
                    *clicked += u32::from(button.clicked());
                }
            });
            crate::components::scroll::finger_scroll(ui, &list);
        });
        out.textures_delta.clear();
    };
    let touch = |phase, pos| Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    };
    let down = |p| {
        vec![
            touch(TouchPhase::Start, p),
            Event::PointerMoved(p),
            button(p, true),
        ]
    };
    let up = |p| {
        vec![
            touch(TouchPhase::End, p),
            button(p, false),
            Event::PointerGone,
        ]
    };
    frame(Vec::new(), &mut sent, &mut clicked);
    frame(down(pos2(100.0, 350.0)), &mut sent, &mut clicked);
    for step in 1u8..=5 {
        let p = pos2(100.0, 350.0 - 50.0 * f32::from(step));
        frame(
            vec![touch(TouchPhase::Move, p), Event::PointerMoved(p)],
            &mut sent,
            &mut clicked,
        );
    }
    frame(up(pos2(100.0, 100.0)), &mut sent, &mut clicked);
    frame(Vec::new(), &mut sent, &mut clicked);
    frame(down(pos2(100.0, 200.0)), &mut sent, &mut clicked);
    frame(up(pos2(100.0, 200.0)), &mut sent, &mut clicked);
    assert_eq!(
        (sent, clicked),
        (0, 1),
        "egui clicks the tile; it does not send"
    );
    for _ in 0..60 {
        frame(Vec::new(), &mut sent, &mut clicked);
    }
    frame(down(pos2(100.0, 200.0)), &mut sent, &mut clicked);
    frame(up(pos2(100.0, 200.0)), &mut sent, &mut clicked);
    assert_eq!(sent, 1, "a tap on a still list");
}

/// A snapshot put into the main window's box is not lost when the chat's own window hands its
/// draft back.
#[test]
fn a_draft_handed_back_keeps_what_the_other_box_got_meanwhile() {
    let conv = zalor_model::ConvId::new("g");
    let picture = || egui::ColorImage::filled([2, 2], egui::Color32::RED);
    let mut window = crate::composer::Composer::default();
    let mut main = crate::composer::Composer::default();
    window.add_picture(&conv, picture());
    main.add_picture(&conv, picture());
    window.move_draft(&mut main, &conv);
    assert_eq!(main.pictures(&conv), 2);
}
