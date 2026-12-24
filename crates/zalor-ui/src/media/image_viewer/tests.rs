use super::*;

fn items(n: usize) -> Vec<ViewerItem> {
    (0..n)
        .map(|i| ViewerItem {
            url: format!("https://p.test/{i}.jpg"),
            name: format!("{i}.jpg"),
            thumb_url: format!("https://p.test/{i}-t.jpg"),
            origin: Some(Origin {
                conv: ConvId::new("a"),
                uid: i as u64 + 10,
                msg: Some(MsgId::new(format!("m{i}"))),
                sender: "Alice".into(),
                time: "14:05 17/12/2026".into(),
            }),
        })
        .collect()
}

fn viewer_of(n: usize) -> Viewer {
    Viewer {
        turns: vec![0; n],
        items: items(n),
        index: 0,
        zoom: 1.0,
        pan: Vec2::ZERO,
        menu: false,
        touch: Gesture::default(),
    }
}

#[test]
fn fit_keeps_the_ratio_and_does_not_enlarge() {
    assert_eq!(
        fitted(vec2(2000.0, 1000.0), vec2(1000.0, 1000.0), 1.0),
        vec2(1000.0, 500.0)
    );
    assert_eq!(
        fitted(vec2(200.0, 100.0), vec2(1000.0, 1000.0), 1.0),
        vec2(200.0, 100.0)
    );
    assert_eq!(
        fitted(vec2(200.0, 100.0), vec2(1000.0, 1000.0), 2.0),
        vec2(400.0, 200.0)
    );
    assert_eq!(fitted(Vec2::ZERO, vec2(10.0, 10.0), 1.0), Vec2::ZERO);
}

#[test]
fn steps_wrap_and_reset_the_zoom() {
    let mut v = viewer_of(3);
    v.zoom = 3.0;
    v.pan = vec2(5.0, 5.0);
    v.step(-1);
    assert_eq!((v.index, v.zoom, v.pan), (2, 1.0, Vec2::ZERO));
    v.step(1);
    assert_eq!(v.index, 0);
    v.zoom_by(100.0);
    assert!((v.zoom - MAX_ZOOM).abs() < f32::EPSILON);
}

#[test]
fn quarter_turns_cycle_and_swap_the_sides() {
    assert_eq!(turn(0, true), 1);
    assert_eq!(turn(3, true), 0);
    assert_eq!(turn(0, false), 3);
    assert_eq!(turn(1, false), 0);
    // Four turns one way come back; left undoes right.
    assert_eq!((0..4).fold(0, |t, _| turn(t, true)), 0);
    assert_eq!(turn(turn(2, true), false), 2);
    let size = vec2(300.0, 100.0);
    assert_eq!(turned(size, 0), size);
    assert_eq!(turned(size, 1), vec2(100.0, 300.0));
    assert_eq!(turned(size, 2), size);
    assert_eq!(turned(size, 3), vec2(100.0, 300.0));
}

#[test]
fn rotating_keeps_each_pictures_turns_and_resets_the_view() {
    let mut v = viewer_of(3);
    v.zoom = 2.0;
    v.rotate(true);
    assert_eq!((v.turns.clone(), v.zoom), (vec![1, 0, 0], 1.0));
    v.step(1);
    v.rotate(false);
    assert_eq!(v.turns, vec![1, 3, 0]);
    // Going back finds the first picture as it was left.
    v.step(-1);
    assert_eq!(v.turns[v.index], 1);
}

#[test]
fn a_rotated_picture_fits_by_its_turned_size() {
    // A wide picture turned a quarter fits the tall window by its height.
    let tex = vec2(400.0, 100.0);
    let area = vec2(200.0, 1000.0);
    let bbox = fitted(turned(tex, 1), area, 1.0);
    assert_eq!(bbox, vec2(100.0, 400.0));
    // The unrotated rect that egui rotates is the box turned back.
    assert_eq!(turned(bbox, 1), vec2(400.0, 100.0));
}

#[test]
fn the_strip_shows_a_window_around_the_picture() {
    assert_eq!(strip_range(5, 2, 10), 0..5);
    assert_eq!(strip_range(20, 0, 7), 0..7);
    assert_eq!(strip_range(20, 10, 7), 7..14);
    assert_eq!(strip_range(20, 19, 7), 13..20);
    assert_eq!(strip_range(0, 0, 7), 0..0);
    assert_eq!(
        strip_range(3, 1, 0),
        1..2,
        "room for at least the shown one"
    );
    // The shown picture is always inside.
    for index in 0..20 {
        assert!(strip_range(20, index, 6).contains(&index));
    }
}

#[test]
fn the_strip_capacity_follows_the_window_width() {
    assert_eq!(strip_capacity(1000.0), 13);
    assert_eq!(strip_capacity(100.0), 1, "always at least one");
}

#[test]
fn selecting_a_thumbnail_moves_to_it_once() {
    let mut v = viewer_of(4);
    v.zoom = 2.0;
    v.select(2);
    assert_eq!((v.index, v.zoom), (2, 1.0));
    v.zoom = 2.0;
    v.select(2);
    assert_eq!(v.zoom, 2.0, "the same picture keeps its view");
    v.select(9);
    assert_eq!(v.index, 2, "out of range is ignored");
}

#[test]
fn the_original_size_zoom_undoes_the_fit() {
    // 2000x1000 fits 1000x1000 at half size: 2x brings it back.
    let z = original_zoom(vec2(2000.0, 1000.0), vec2(1000.0, 1000.0));
    assert!((z - 2.0).abs() < 1e-4);
    // Already whole: nothing to undo.
    assert!((original_zoom(vec2(200.0, 100.0), vec2(1000.0, 1000.0)) - 1.0).abs() < 1e-4);
    assert!((original_zoom(Vec2::ZERO, vec2(10.0, 10.0)) - 1.0).abs() < 1e-4);
}

#[test]
fn the_footer_groups_follow_the_pc_and_the_list_toggle_needs_company() {
    let salts = |multi, strip, origin| -> Vec<Vec<&str>> {
        footer_groups(multi, strip, origin)
            .iter()
            .map(|g| g.iter().map(|t| t.salt).collect())
            .collect()
    };
    assert_eq!(
        salts(true, true, true),
        vec![
            vec!["forward", "download"],
            vec!["rotate-left", "rotate-right"],
            vec!["zoom-out", "zoom-in", "original"],
            vec!["strip", "more"],
        ]
    );
    // A lone picture has no list to hide, a picture without a message cannot be forwarded.
    let alone = salts(false, true, false);
    assert_eq!(alone[0], vec!["download"]);
    assert_eq!(alone[3], vec!["more"]);
    // The toggle says what it will do.
    crate::i18n::with_lang(crate::i18n::Lang::En, || {
        let hint = |strip| footer_groups(true, strip, true)[3][0].hint;
        assert_eq!(hint(true), "Hide photo list");
        assert_eq!(hint(false), "Show photo list");
    });
}

#[test]
fn the_menu_offers_jump_only_for_a_known_message() {
    let has = |entries: &[(&str, &str, &str)], salt: &str| entries.iter().any(|e| e.2 == salt);
    let known = menu_entries(true, true);
    let unknown = menu_entries(false, false);
    assert!(has(&known, "jump") && !has(&unknown, "jump"));
    assert!(has(&known, "browser") && has(&unknown, "browser"));
}

fn key(k: Key) -> egui::RawInput {
    egui::RawInput {
        events: vec![egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    }
}

fn frame(ctx: &Context, state: &State, input: egui::RawInput) -> Option<ViewerAction> {
    let mut action = None;
    ctx.run_ui(input, |ui| {
        action = show(ui.ctx(), state);
    })
    .textures_delta
    .clear();
    action
}

/// Opens, draws headless (spinner while loading; keys move, rotate and close), and closes.
#[test]
fn draws_headless_and_follows_keys() {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    let state = State::new();
    open(&ctx, items(3), 1);
    assert_eq!(frame(&ctx, &state, egui::RawInput::default()), None);
    assert_eq!(current(&ctx).map(|i| i.name).as_deref(), Some("1.jpg"));
    frame(&ctx, &state, key(Key::ArrowRight));
    assert_eq!(current(&ctx).map(|i| i.name).as_deref(), Some("2.jpg"));
    frame(&ctx, &state, key(Key::R));
    assert_eq!(viewer(&ctx).unwrap().turns, vec![0, 0, 1]);
    frame(&ctx, &state, key(Key::L));
    frame(&ctx, &state, key(Key::L));
    assert_eq!(viewer(&ctx).unwrap().turns, vec![0, 0, 3]);
    frame(&ctx, &state, key(Key::Escape));
    assert_eq!(current(&ctx), None);
}

/// The list toggle is remembered across opens, like the PC's.
#[test]
fn the_list_toggle_is_kept_for_the_session() {
    let ctx = Context::default();
    assert!(strip_shown(&ctx));
    set_strip(&ctx, false);
    open(&ctx, items(2), 0);
    assert!(!strip_shown(&ctx));
}

/// A drawn frame with the list on and a menu open does not panic and keeps the viewer open.
#[test]
fn draws_the_list_and_the_menu() {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    let state = State::new();
    open(&ctx, items(12), 5);
    let mut v = viewer(&ctx).unwrap();
    v.menu = true;
    ctx.data_mut(|d| d.insert_temp(id(), Some(v)));
    assert_eq!(frame(&ctx, &state, egui::RawInput::default()), None);
    assert!(current(&ctx).is_some());
}
