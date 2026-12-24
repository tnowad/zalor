//! Selecting, double clicks and the react button.

use super::*;

#[test]
fn dragging_across_text_selects_it_and_a_link_click_opens() {
    let state = text_state("see https://example.com/x now");
    let ctx = harness();
    let mut log = MessageLog::default();
    for _ in 0..4 {
        frame_with(&ctx, &mut log, &state, vec![]);
    }
    // Drag along the bubble at the bottom of the log.
    let mut selected = None;
    for y in (270_u16..330).step_by(4) {
        let y = f32::from(y);
        let at = |x: f32| Pos2::new(x, y);
        frame_with(
            &ctx,
            &mut log,
            &state,
            vec![egui::Event::PointerMoved(at(90.0))],
        );
        frame_with(&ctx, &mut log, &state, vec![pointer(at(90.0), true)]);
        frame_with(
            &ctx,
            &mut log,
            &state,
            vec![egui::Event::PointerMoved(at(150.0))],
        );
        frame_with(
            &ctx,
            &mut log,
            &state,
            vec![egui::Event::PointerMoved(at(200.0))],
        );
        frame_with(&ctx, &mut log, &state, vec![pointer(at(200.0), false)]);
        if let Some(text) = msg_select::selected_text(&ctx) {
            selected = Some(text);
            break;
        }
    }
    let selected = selected.expect("a drag over the text selects it");
    assert!(
        "see https://example.com/x now".contains(&selected),
        "{selected}"
    );
    // A click on the link opens it.
    let mut opened = false;
    for y in (270_u16..330).step_by(3) {
        let at = Pos2::new(135.0, f32::from(y));
        frame_with(&ctx, &mut log, &state, vec![egui::Event::PointerMoved(at)]);
        frame_with(&ctx, &mut log, &state, vec![pointer(at, true)]);
        let cmds = frame_with(&ctx, &mut log, &state, vec![pointer(at, false)]);
        if cmds
            .iter()
            .any(|c| matches!(c, egui::output::OutputCommand::OpenUrl(u) if u.url == "https://example.com/x"))
        {
            opened = true;
            break;
        }
    }
    assert!(opened, "clicking the link opens it");
}

#[test]
fn a_double_click_beside_a_message_replies_unless_turned_off() {
    let state = text_state("hello there");
    let replies = |on: bool| {
        let ctx = harness();
        crate::msg_menu::set_double_click_reply(&ctx, on);
        let mut log = MessageLog::default();
        for _ in 0..4 {
            frame_with(&ctx, &mut log, &state, vec![]);
        }
        let mut replied = false;
        for y in (270_u16..350).step_by(6) {
            // Far to the right of the incoming bubble.
            let at = Pos2::new(600.0, f32::from(y));
            for events in [
                vec![egui::Event::PointerMoved(at)],
                vec![pointer(at, true)],
                vec![pointer(at, false)],
                vec![pointer(at, true)],
                vec![pointer(at, false)],
            ] {
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| {
                    replied |= log
                        .show(ui, &state, &ConvId::new("a"))
                        .iter()
                        .any(|a| matches!(a, LogAction::Reply(_)));
                });
                out.textures_delta.clear();
            }
            if replied {
                break;
            }
        }
        replied
    };
    assert!(replies(true));
    assert!(!replies(false));
}

#[test]
fn selection_mode_copies_the_ticked_messages_as_lines() {
    let state = text_state("hello there");
    let ctx = harness();
    let mut log = MessageLog::default();
    let uid = state
        .messages(&ConvId::new("a"))
        .and_then(|w| w.iter().next().map(|m| m.uid))
        .expect("one message");
    frame_with(&ctx, &mut log, &state, vec![]);
    msg_select::begin(&ctx, "a", uid);
    frame_with(&ctx, &mut log, &state, vec![]);
    let cmds = frame_with(&ctx, &mut log, &state, vec![egui::Event::Copy]);
    let copied: Vec<&str> = cmds
        .iter()
        .filter_map(|c| match c {
            egui::output::OutputCommand::CopyText(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(copied.len(), 1);
    assert!(
        copied[0].starts_with('[') && copied[0].ends_with("lan: hello there"),
        "{copied:?}"
    );
    // Esc leaves the mode.
    frame_with(
        &ctx,
        &mut log,
        &state,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(!msg_select::multi_active(&ctx));
}

/// The react button hangs below its bubble: the next row must not cover it.
#[test]
fn the_react_button_is_painted_over_the_next_bubble() {
    let ctx = harness();
    let state = chat_state(1..3);
    let mut log = MessageLog::default();
    let fill = theme::palette_of(ctx.theme() == egui::Theme::Dark).bubble_other;
    let mut shapes = |events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            log.show(ui, &state, &ConvId::new("a"));
        });
        out.textures_delta.clear();
        out.shapes
    };
    let bubbles = |shapes: &[egui::epaint::ClippedShape]| -> Vec<(usize, Rect)> {
        shapes
            .iter()
            .enumerate()
            .filter_map(|(i, s)| match &s.shape {
                egui::Shape::Rect(r) if r.fill == fill => Some((i, r.rect)),
                _ => None,
            })
            .collect()
    };
    shapes(Vec::new());
    let first = bubbles(&shapes(Vec::new()))[0].1;
    let over = egui::Event::PointerMoved(first.center());
    shapes(vec![over.clone()]);
    let painted = shapes(vec![over]);
    let next = bubbles(&painted)[1];
    let like = react_rect(first);
    assert!(like.intersects(next.1), "{like:?} {next:?}");
    let button = painted
        .iter()
        .position(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.center == like.center()))
        .expect("the hovered bubble shows its react button");
    assert!(button > next.0);
}
