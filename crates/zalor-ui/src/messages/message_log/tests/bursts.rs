//! Which reactions animate in the log, how, and for how long.

use super::*;
use crate::input_mode::{self, InputMode};
use zalor_model::ClientEvent;

/// One frame of chat `a` or `b` at `time` seconds; whether it asked for another one.
fn at(ctx: &egui::Context, log: &mut MessageLog, state: &State, conv: &str, time: f64) -> bool {
    drawn(ctx, log, state, conv, window(time))
}

fn window(time: f64) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        time: Some(time),
        ..Default::default()
    }
}

fn drawn(
    ctx: &egui::Context,
    log: &mut MessageLog,
    state: &State,
    conv: &str,
    raw: egui::RawInput,
) -> bool {
    let mut out = ctx.run_ui(raw, |ui| {
        log.show(ui, state, &ConvId::new(conv));
    });
    out.textures_delta.clear();
    out.viewport_output[&egui::ViewportId::ROOT]
        .repaint_delay
        .is_zero()
}

/// The log of chat `a`, shown and settled; the time reached.
fn settled(mode: InputMode, state: &State) -> (egui::Context, MessageLog, f64) {
    let ctx = harness();
    input_mode::set(&ctx, mode);
    let mut log = MessageLog::default();
    let mut time = 0.0;
    for _ in 0..30 {
        time += 0.5;
        at(&ctx, &mut log, state, "a", time);
    }
    (ctx, log, time)
}

fn react(state: &mut State, msg: i64, user: &str, emoji: Option<&str>) {
    state.apply(ClientEvent::ReactionChanged {
        conv: ConvId::new("a"),
        msg: zalor_model::MsgId::new(format!("m{msg}")),
        user: UserId::new(user),
        emoji: emoji.map(str::to_owned),
        action: None,
    });
}

fn uid(state: &State, index: usize) -> u64 {
    let window = state.messages(&ConvId::new("a")).unwrap();
    window.iter().nth(index).unwrap().uid
}

#[test]
fn a_new_reaction_on_screen_bursts_for_three_quarters_of_a_second() {
    let mut state = chat_state(0..60);
    let (ctx, mut log, t) = settled(InputMode::Mouse, &state);
    react(&mut state, 59, "lan", Some("❤"));
    assert!(at(&ctx, &mut log, &state, "a", t + 0.1), "animating");
    assert_eq!(log.bursts.running(), (1, None));
    assert!(at(&ctx, &mut log, &state, "a", t + 0.5));
    assert_eq!(log.bursts.running(), (1, None));
    at(&ctx, &mut log, &state, "a", t + 0.9);
    assert_eq!(log.bursts.running(), (0, None));
}

#[test]
fn history_off_screen_messages_and_a_switch_of_chat_never_burst() {
    // Loaded with the history.
    let mut state = chat_state(0..60);
    react(&mut state, 59, "lan", Some("❤"));
    let (ctx, mut log, mut t) = settled(InputMode::Mouse, &state);
    assert_eq!(log.bursts.running(), (0, None));
    // To a message far above the screen; and it is not queued for when it comes into view.
    react(&mut state, 0, "lan", Some("❤"));
    t += 0.1;
    at(&ctx, &mut log, &state, "a", t);
    assert_eq!(log.bursts.running(), (0, None));
    log.jump_to(uid(&state, 0));
    for _ in 0..30 {
        t += 0.1;
        at(&ctx, &mut log, &state, "a", t);
        assert_eq!(log.bursts.running(), (0, None));
    }
    // While another chat is open, then back: past.
    at(&ctx, &mut log, &state, "b", t + 0.1);
    react(&mut state, 1, "lan", Some("😮"));
    at(&ctx, &mut log, &state, "b", t + 0.2);
    at(&ctx, &mut log, &state, "a", t + 0.3);
    assert_eq!(log.bursts.running(), (0, None));
}

#[test]
fn what_arrived_while_the_window_was_hidden_does_not_burst() {
    let mut state = chat_state(0..10);
    let (ctx, mut log, t) = settled(InputMode::Mouse, &state);
    // It arrived long before it is first drawn: the window was away.
    let past = crate::time_fmt::now().millis() - 60_000;
    react(&mut state, 9, "lan", Some("❤"));
    state.stamp_reaction_bursts(Timestamp(past));
    at(&ctx, &mut log, &state, "a", t + 0.1);
    assert_eq!(log.bursts.running(), (0, None));
    // Drawn as it arrives, in a window that is visible but not focused.
    react(&mut state, 8, "lan", Some("❤"));
    state.stamp_reaction_bursts(crate::time_fmt::now());
    let mut raw = window(t + 0.2);
    raw.focused = false;
    let viewport = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
    viewport.focused = Some(false);
    viewport.occluded = Some(false);
    drawn(&ctx, &mut log, &state, "a", raw);
    assert_eq!(log.bursts.running(), (1, None));
}

#[test]
fn a_hidden_window_that_still_draws_takes_no_burst() {
    let mut state = chat_state(0..10);
    let (ctx, mut log, t) = settled(InputMode::Mouse, &state);
    react(&mut state, 9, "lan", Some("❤"));
    let mut raw = window(t + 0.1);
    let viewport = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
    viewport.minimized = Some(true);
    drawn(&ctx, &mut log, &state, "a", raw);
    assert_eq!(log.bursts.running(), (0, None));
}

#[test]
fn one_message_keeps_two_bursts_and_reduced_motion_none() {
    let mut state = chat_state(0..10);
    let (ctx, mut log, mut t) = settled(InputMode::Mouse, &state);
    for emoji in ["❤", "👍", "😮"] {
        react(&mut state, 9, "lan", Some(emoji));
        t += 0.1;
        at(&ctx, &mut log, &state, "a", t);
    }
    assert_eq!(log.bursts.running(), (2, None));
    crate::look::set_access(&ctx, false, true);
    at(&ctx, &mut log, &state, "a", t + 0.1);
    assert_eq!(log.bursts.running(), (0, None));
    react(&mut state, 9, "lan", Some("❤"));
    at(&ctx, &mut log, &state, "a", t + 0.2);
    assert_eq!(log.bursts.running(), (0, None));
}

#[test]
fn under_a_finger_others_explode_and_the_react_button_counts() {
    let mut state = chat_state(0..10);
    let (ctx, mut log, mut t) = settled(InputMode::Touch, &state);
    // Somebody else's: an explosion. The account's own from another device: nothing.
    react(&mut state, 9, "lan", Some("❤"));
    react(&mut state, 8, "me", Some("❤"));
    t += 0.1;
    at(&ctx, &mut log, &state, "a", t);
    assert_eq!(log.bursts.running(), (1, None));
    // Two taps on the react button: one bubble counting up, no further explosion.
    let target = uid(&state, 9);
    for count in [1, 2] {
        crate::reaction_burst::note_quick(&ctx, target);
        state.react(&ConvId::new("a"), target, Some("👍"));
        t += 0.2;
        assert!(at(&ctx, &mut log, &state, "a", t));
        assert_eq!(log.bursts.running(), (1, Some(count)));
    }
    // Picked from the palette: an explosion.
    state.react(&ConvId::new("a"), target, Some("😮"));
    at(&ctx, &mut log, &state, "a", t + 0.1);
    assert_eq!(log.bursts.running(), (2, Some(2)));
    // All of it ends, the floating icons last.
    for _ in 0..80 {
        t += 0.25;
        at(&ctx, &mut log, &state, "a", t);
    }
    assert_eq!(log.bursts.running(), (0, None));
}
