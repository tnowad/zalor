//! The log as a whole: anchoring, places, jumps and the pills.

use super::*;

#[test]
fn the_first_frame_shows_the_newest_message_at_the_bottom() {
    let ctx = harness();
    let state = chat_state(0..200);
    let newest = state
        .messages(&ConvId::new("a"))
        .unwrap()
        .last()
        .unwrap()
        .uid;
    let mut log = MessageLog::default();
    // No "load older" before the view has settled.
    assert!(frame(&ctx, &mut log, &state, "a").is_empty());
    let first = log.frame.clone();
    assert!(first.max_offset > 1000.0, "a long log: {first:?}");
    assert!((first.offset - first.max_offset).abs() < 0.5, "{first:?}");
    assert_eq!(
        first.painted.last(),
        Some(&newest),
        "the newest row is painted"
    );
    assert!(first.painted.len() < 40, "still virtualised");

    // Later frames replace the estimates of the rows above with measured heights, which
    // changes the content height but never what is on screen: still the same rows, still
    // at the bottom.
    for _ in 0..30 {
        frame(&ctx, &mut log, &state, "a");
        assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
        assert_eq!(log.frame.painted, first.painted);
    }
}

#[test]
fn a_new_message_keeps_a_bottom_view_at_the_bottom() {
    let ctx = harness();
    let mut state = chat_state(0..60);
    let mut log = MessageLog::default();
    frame(&ctx, &mut log, &state, "a");
    state.apply(zalor_model::ClientEvent::MessageReceived {
        conv: ConvId::new("a"),
        message: incoming(500, 1_700_000_000_000),
    });
    let newest = state
        .messages(&ConvId::new("a"))
        .unwrap()
        .last()
        .unwrap()
        .uid;
    frame(&ctx, &mut log, &state, "a");
    assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
    assert_eq!(
        log.frame.painted.last(),
        Some(&newest),
        "painted in the same frame"
    );
}

#[test]
fn the_last_message_has_room_above_the_composer() {
    let ctx = harness();
    let state = chat_state(0..60);
    let mut log = MessageLog::default();
    frame(&ctx, &mut log, &state, "a");
    // The content ends BOTTOM_PAD below the last row, and the view is scrolled to the end.
    let heights_end = {
        let window = state.messages(&ConvId::new("a")).unwrap();
        let messages: Vec<&Message> = window.iter().collect();
        let specs = row_specs(&messages, true);
        let mut total = HEADER;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for (m, spec) in messages.iter().zip(&specs) {
                total += layout_row(ui, &state, m, *spec, 800.0).height();
            }
        });
        out.textures_delta.clear();
        total
    };
    let content = log.frame.max_offset + 600.0;
    assert!(
        content >= heights_end + BOTTOM_PAD - 40.0,
        "{content} {heights_end}"
    );
}

#[test]
fn older_history_keeps_the_viewport_on_the_same_rows() {
    let ctx = harness();
    let mut state = chat_state(100..160);
    let mut log = MessageLog::default();
    frame(&ctx, &mut log, &state, "a");
    // Scroll up a little by dragging the wheel: use a raw scroll event.
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        events: vec![
            egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, 400.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let conv = ConvId::new("a");
    let mut out = ctx.run_ui(raw, |ui| {
        log.show(ui, &state, &conv);
    });
    out.textures_delta.clear();
    frame(&ctx, &mut log, &state, "a");
    assert!(
        log.frame.offset < log.frame.max_offset - 100.0,
        "scrolled up"
    );
    let top_row = log.frame.painted[0];
    let before_offset = log.frame.offset;

    state.apply(zalor_model::ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages: (40..100).map(|i| incoming(i, 1_700_000_000_000)).collect(),
        has_older: true,
    });
    frame(&ctx, &mut log, &state, "a");
    frame(&ctx, &mut log, &state, "a");
    assert!(
        log.frame.offset > before_offset + 500.0,
        "content moved down by the new rows"
    );
    assert!(
        log.frame.painted.contains(&top_row),
        "the same row is still on screen"
    );
}

#[test]
fn each_conversation_keeps_its_place() {
    let ctx = harness();
    let state = chat_state(0..120);
    let mut log = MessageLog::default();
    frame(&ctx, &mut log, &state, "a");
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        events: vec![
            egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, 700.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let conv_a = ConvId::new("a");
    let mut out = ctx.run_ui(raw, |ui| {
        log.show(ui, &state, &conv_a);
    });
    out.textures_delta.clear();
    // Let the smooth-scroll animation of the wheel finish.
    for _ in 0..60 {
        frame(&ctx, &mut log, &state, "a");
    }
    let a_offset = log.frame.offset;
    let a_top = log.frame.painted[0];
    assert!(a_offset < log.frame.max_offset - 300.0);

    // `b` opens at its bottom.
    frame(&ctx, &mut log, &state, "b");
    assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
    // Back in `a`: where it was.
    frame(&ctx, &mut log, &state, "a");
    frame(&ctx, &mut log, &state, "a");
    assert!(
        log.frame.offset < log.frame.max_offset - 300.0,
        "not at the bottom"
    );
    assert_eq!(log.frame.painted[0], a_top, "the same row is on top");
}

#[test]
fn a_place_far_up_opens_at_the_bottom_and_is_offered_again() {
    let ctx = harness();
    let state = chat_state(0..120);
    let mut log = MessageLog::default();
    frame(&ctx, &mut log, &state, "a");
    scroll_up(&ctx, &mut log, &state);
    let a_top = log.frame.painted[0];
    assert!(log.frame.max_offset - log.frame.offset > 1200.0);

    frame(&ctx, &mut log, &state, "b");
    for _ in 0..3 {
        frame(&ctx, &mut log, &state, "a");
    }
    assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
    // What the button does.
    log.to_last_pos = true;
    for _ in 0..3 {
        frame(&ctx, &mut log, &state, "a");
    }
    assert_eq!(log.frame.painted[0], a_top);
}

#[test]
fn a_chat_can_open_at_its_first_unread_message() {
    let ctx = harness();
    crate::chat_prefs::set(
        &ctx,
        crate::chat_prefs::ChatPrefs {
            open_at_last_seen: true,
            ..Default::default()
        },
    );
    let state = unread_state(0..60, 30);
    let first = state.first_unread(&ConvId::new("a")).unwrap();
    let mut log = MessageLog::default();
    for _ in 0..11 {
        frame(&ctx, &mut log, &state, "a");
    }
    assert!(log.frame.offset < log.frame.max_offset - 1.0);
    assert_eq!(log.frame.painted.first(), Some(&first));
}

#[test]
fn the_new_messages_divider_is_above_the_first_unread_row_and_the_view_stays_at_the_bottom() {
    let ctx = harness();
    let state = unread_state(0..60, 4);
    let a = ConvId::new("a");
    let first = state.first_unread(&a).expect("the divider has a place");
    let mut log = MessageLog::default();
    for _ in 0..11 {
        frame(&ctx, &mut log, &state, "a");
    }
    let rows = log.rows.as_ref().unwrap();
    assert_eq!(rows.divider, Some(first));
    let at = rows.uids.iter().position(|u| *u == first).unwrap();
    let marked: Vec<usize> = rows
        .specs
        .iter()
        .enumerate()
        .filter(|(_, s)| s.divider)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(marked, [at]);
    // Exactly four incoming messages are at or below it (the account's own do not count).
    let window = state.messages(&a).unwrap();
    let below = window
        .iter()
        .skip_while(|m| m.uid != first)
        .filter(|m| !m.outgoing)
        .count();
    assert_eq!(below, 4);
    // Still anchored at the bottom, and the divider adds its height to the row.
    assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
    let m = window.by_uid(first).unwrap();
    let with = RowSpec {
        divider: true,
        ..rows.specs[at]
    };
    let without = RowSpec {
        divider: false,
        ..rows.specs[at]
    };
    assert!(
        (estimate_height(m, with, 800.0)
            - estimate_height(m, without, 800.0)
            - extras::DIVIDER_HEIGHT)
            .abs()
            < 0.01
    );
    assert_ne!(with.key(m, 800.0, 0), without.key(m, 800.0, 0));
}

#[test]
fn the_scroll_button_counts_new_messages_while_scrolled_up_and_goes_at_the_bottom() {
    let ctx = harness();
    let mut state = chat_state(0..120);
    let mut log = MessageLog::default();
    frame(&ctx, &mut log, &state, "a");
    assert_eq!(log.frame.button, None, "at the bottom there is no button");
    scroll_up(&ctx, &mut log, &state);
    assert!(log.frame.offset < log.frame.max_offset - 300.0);
    assert_eq!(log.frame.button, Some(0), "scrolled up, nothing new yet");
    for i in [500, 501] {
        state.apply(zalor_model::ClientEvent::MessageReceived {
            conv: ConvId::new("a"),
            message: zalor_model::IncomingMessage {
                sender: UserId::new("lan"),
                ..incoming(i, 1_700_000_000_000)
            },
        });
    }
    // System lines are not counted.
    state.apply(zalor_model::ClientEvent::MessageReceived {
        conv: ConvId::new("a"),
        message: zalor_model::IncomingMessage {
            sender: UserId::new("lan"),
            body: MessageBody::Notice("joined".into()),
            ..incoming(502, 1_700_000_000_000)
        },
    });
    for _ in 0..3 {
        frame(&ctx, &mut log, &state, "a");
    }
    assert_eq!(log.frame.button, Some(2));
    // A click goes to the bottom, where the button leaves.
    log.to_bottom = true;
    for _ in 0..3 {
        frame(&ctx, &mut log, &state, "a");
    }
    assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
    assert_eq!(log.frame.button, None);
}

#[test]
fn the_sticky_day_pill_shows_once_a_pill_has_scrolled_off_the_top() {
    let ctx = harness();
    // One message every 12 hours: a new day roughly every other row.
    let mut state = chat_state(0..0);
    state.apply(zalor_model::ClientEvent::HistoryLoaded {
        conv: ConvId::new("a"),
        messages: (0..80)
            .map(|i| zalor_model::IncomingMessage {
                ts: Timestamp(1_700_000_000_000 + i * 12 * 3_600_000),
                ..incoming(i, 0)
            })
            .collect(),
        has_older: false,
    });
    let mut log = MessageLog::default();
    for _ in 0..4 {
        frame(&ctx, &mut log, &state, "a");
    }
    let rows = log.rows.as_ref().unwrap();
    let starts: Vec<NaiveDate> = rows.day_starts.iter().map(|(_, d)| *d).collect();
    assert!(starts.len() > 20, "{} days", starts.len());
    // The pill only shows while the user scrolls, so scroll before expecting it.
    scroll_up(&ctx, &mut log, &state);
    let sticky = log.frame.sticky.expect("a day sticks after scrolling");
    assert!(starts.contains(&sticky));
    scroll_up(&ctx, &mut log, &state);
    assert!(log.frame.sticky.is_some());
}

/// A search hit far down in a long message: unfolded and scrolled to the hit itself, once.
#[test]
fn a_search_hit_deep_in_a_long_message_is_scrolled_into_view() {
    let lines: Vec<String> = (0..200)
        .map(|i| {
            if i == 150 {
                "needle".to_owned()
            } else {
                format!("line {i}")
            }
        })
        .collect();
    let state = text_state(&lines.join("\n"));
    let conv = ConvId::new("a");
    let uid = state.messages(&conv).unwrap().last().unwrap().uid;
    let ctx = harness();
    let mut log = MessageLog::default();
    frame(&ctx, &mut log, &state, "a");
    log.set_highlight(Some(Highlight {
        query: "needle".into(),
        current: Some(uid),
    }));
    log.jump_to(uid);
    let visible = |log: &mut MessageLog| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                ..Default::default()
            },
            |ui| {
                log.show(ui, &state, &conv);
            },
        );
        out.textures_delta.clear();
        let fill = egui::Color32::from_rgba_unmultiplied(255, 190, 40, 150);
        out.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Rect(r)
                if r.fill == fill && r.rect.top() >= 0.0 && r.rect.bottom() <= 600.0)
        })
    };
    for _ in 0..4 {
        frame(&ctx, &mut log, &state, "a");
    }
    assert!(visible(&mut log), "the hit is off screen");
    scroll_up(&ctx, &mut log, &state);
    assert!(!visible(&mut log), "the view was pulled back to the hit");
}
