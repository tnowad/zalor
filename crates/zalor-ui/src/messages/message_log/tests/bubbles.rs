//! Sizing and painting each kind of body.

use super::*;

#[test]
fn sizes() {
    assert_eq!(human_size(512), "512 B");
    assert_eq!(human_size(36_490), "36.49 KB");
    assert_eq!(human_size(3_190_000), "3.19 MB");
    assert_eq!(human_size(30_000_000), "30.00 MB");
    assert_eq!(human_size(2_500_000_000), "2.50 GB");
}

/// A created poll the group board has is drawn live (`poll_widget`) and sized to it; the
/// board changing (a new option) re-sizes the row. Without the board it is the static card.
#[test]
fn poll_bubble_is_live_when_the_board_has_it() {
    use zalor_model::group_tools::{Poll as BoardPoll, PollOption, ToolEvent};
    let conv = ConvId::new("g");
    let mut m = msg(1, "lan", 1, false);
    m.body = MessageBody::Poll(zalor_model::Poll {
        question: "Ăn gì?".into(),
        event: None,
        poll_id: Some(7),
    });
    let spec = specs(std::slice::from_ref(&m), true)[0];
    let option = |id: i64| PollOption {
        id,
        content: format!("Món {id}"),
        ..PollOption::default()
    };
    let board = |options: Vec<PollOption>| {
        zalor_model::ClientEvent::GroupTools(ToolEvent::Loaded {
            conv: conv.clone(),
            polls: Some(vec![BoardPoll {
                id: 7,
                conv: conv.clone(),
                question: "Ăn gì?".into(),
                options,
                ..BoardPoll::default()
            }]),
            reminders: None,
            notes: None,
        })
    };
    let mut state = State::new();
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    let mut heights = Vec::new();
    for step in 0..3 {
        match step {
            1 => drop(state.apply(board(vec![option(1), option(2)]))),
            2 => drop(state.apply(board(vec![option(1), option(2), option(3)]))),
            _ => {}
        }
        let key = spec.key(&m, 600.0, state.group_tools().rev());
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let layout = layout_row(ui, &state, &m, spec, 600.0);
            assert_eq!(layout.live_poll.is_some(), step > 0);
            assert_eq!(
                layout.card.is_some(),
                step == 0,
                "the static card without a board"
            );
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, layout.height()));
            assert!(
                paint_row(
                    ui,
                    &state,
                    &conv,
                    &[&m],
                    spec,
                    &layout,
                    rect,
                    &mut Vec::new()
                )
                .is_empty()
            );
            heights.push((key, layout.height()));
        });
        out.textures_delta.clear();
    }
    // One more option is one more row; each board revision has its own height key.
    assert!(heights[2].1 > heights[1].1);
    assert_ne!(heights[1].0, heights[2].0);
}

/// Every body type is sized before anything loads, and lays out and paints headless in both
/// themes; album photos fold into one grid row and notices into centred lines.
#[test]
fn every_body_type_is_sized_and_drawn() {
    let messages = every_body();
    let specs = specs(&messages, true);
    // The three album photos (rows 3..6): the first draws a grid of three.
    assert_eq!(specs[3].album, 3);
    assert!(specs[4].hidden && specs[5].hidden);
    // Notices stand alone: no avatar or name, and the row after starts a new run.
    let notice = messages
        .iter()
        .position(|m| matches!(m.body, MessageBody::Notice(_)))
        .unwrap();
    assert!(!specs[notice].avatar && !specs[notice].sender);
    assert!(specs[notice + 1].new_run);
    let state = State::new();
    let conv = ConvId::new("g");
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        ctx.set_theme(theme);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let layouts: Vec<RowLayout> = messages
                .iter()
                .zip(&specs)
                .map(|(m, spec)| layout_row(ui, &state, m, *spec, 900.0))
                .collect();
            let visual = |i: usize| layouts[i].visual;
            assert_eq!(
                visual(0),
                Visual::Picture {
                    size: vec2(320.0, 240.0),
                    sticker: false
                }
            );
            // A named photo is captioned: the picture on top of a framed caption box.
            assert!(layouts[0].caption && layouts[0].framed);
            assert_eq!(
                layouts[0].bubble,
                vec2(320.0, 240.0 + CAPTION_TOP + BODY_LINE + CAPTION_BOTTOM)
            );
            // A picture without a caption (the GIF) stands without a bubble.
            assert!(!layouts[7].framed && layouts[7].pad == Vec2::ZERO);
            assert!(matches!(visual(7), Visual::Picture { size, .. } if size == layouts[7].bubble));
            assert!(
                matches!(visual(1), Visual::Picture { size, .. } if size == Vec2::splat(STICKER))
            );
            // A file card is framed, 374×48 inside 13 px of padding.
            assert!(
                (layouts[2].bubble.x
                    - (FILE_CARD_WIDTH + 2.0 * crate::look::Density::default().pad().x))
                    .abs()
                    < 0.01
            );
            assert!(layouts[2].framed);
            assert!(matches!(visual(1), Visual::Picture { sticker: true, .. }));
            assert!(matches!(visual(2), Visual::File { .. }));
            assert!(matches!(visual(3), Visual::Album { size } if size.x > size.y));
            assert_eq!((visual(4), layouts[4].height()), (Visual::Hidden, 0.0));
            // A portrait video keeps its ratio.
            assert!(matches!(visual(6), Visual::Video { size } if size.y > size.x));
            assert!(matches!(visual(7), Visual::Picture { sticker: false, .. }));
            assert!(matches!(visual(8), Visual::File { .. }));
            assert!(visual(9) == Visual::Text && layouts[9].quote);
            assert!(layouts[9].bubble.y > QUOTE_HEIGHT);
            assert_eq!(layouts[9].links.len(), 1);
            for i in 10..=13 {
                assert!(
                    matches!(visual(i), Visual::Card { size } if size.y > 0.0),
                    "row {i} is a card"
                );
            }
            assert_eq!(visual(14), Visual::Notice, "a poll vote is a notice");
            assert!(matches!(visual(15), Visual::Card { .. }));
            assert_eq!(visual(16), Visual::Notice);
            for i in 17..=19 {
                assert_eq!(visual(i), Visual::Text);
            }
            let mut y = 0.0;
            for (row, ((spec, layout), m)) in specs.iter().zip(&layouts).zip(&messages).enumerate()
            {
                let rect = Rect::from_min_size(Pos2::new(0.0, y), vec2(900.0, layout.height()));
                let album = usize::from(spec.album).max(1);
                let group: Vec<&Message> = messages[row..(row + album).min(messages.len())]
                    .iter()
                    .collect();
                assert_eq!(group[0].uid, m.uid);
                assert!(
                    paint_row(
                        ui,
                        &state,
                        &conv,
                        &group,
                        *spec,
                        layout,
                        rect,
                        &mut Vec::new()
                    )
                    .is_empty()
                );
                y += layout.height();
            }
        });
        out.textures_delta.clear();
    }
}

/// Recalled and unsupported rows read as muted lines, never as raw tags.
#[test]
fn recalled_and_unsupported_texts() {
    assert_eq!(
        body_text(&MessageBody::Recalled),
        (zalor_model::RECALLED_TEXT.to_owned(), true)
    );
    let (text, muted) = body_text(&MessageBody::Unsupported {
        msg_type: "chat.x".into(),
    });
    assert_eq!(text, "Unsupported message (type chat.x)");
    assert!(muted);
}

#[test]
fn links_are_found() {
    let text = "xem https://example.com/a?b=1, và www.zalor.io. (http://x.y) không";
    let links: Vec<&str> = find_links(text).into_iter().map(|r| &text[r]).collect();
    assert_eq!(
        links,
        ["https://example.com/a?b=1", "www.zalor.io", "http://x.y"]
    );
    assert_eq!(link_url("www.zalor.io"), "https://www.zalor.io");
    assert!(find_links("no links, just https:// and awww.x").is_empty());
}

#[test]
fn the_text_size_setting_scales_fonts_and_line_heights() {
    let (mut job, _) = body_job("hello", &theme::LIGHT, 300.0);
    scale_text(&mut job, 1.0);
    assert!((job.sections[0].format.font_id.size - BODY_SIZE).abs() < f32::EPSILON);
    scale_text(&mut job, 1.4);
    let f = &job.sections[0].format;
    assert!((f.font_id.size - BODY_SIZE * 1.4).abs() < 1e-3);
    assert!((f.line_height.unwrap_or_default() - BODY_LINE * 1.4).abs() < 1e-3);
}

#[test]
fn body_job_marks_link_characters() {
    let text = "Đây: https://ví.dụ ok";
    let (job, links) = body_job(text, &theme::LIGHT, 300.0);
    assert_eq!(job.text, text);
    assert_eq!(links.len(), 1);
    let chars: Vec<char> = text.chars().collect();
    let linked: String = chars[links[0].0.clone()].iter().collect();
    assert_eq!(linked, "https://ví.dụ");
}

/// Lays out and paints every row variant headless, in both themes, and checks that the
/// measured height covers what is painted.
#[test]
fn rows_draw_headless() {
    let mut messages = vec![
        msg(1, "lan", 0, false),
        msg(2, "lan", 1, false),
        msg(3, "me", 2, true),
        msg(4, "me", 70, true),
    ];
    messages[1].reactions.add("👍", &UserId::new("me"), 1);
    messages[1].reactions.add("❤", &UserId::new("an"), 2);
    messages[1].body = MessageBody::Text("see https://example.com".into());
    messages[2].status = DeliveryStatus::Failed {
        reason: "offline".into(),
    };
    let specs = specs(&messages, true);
    let state = State::new();
    let conv = ConvId::new("g");
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        ctx.set_theme(theme);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut y = 0.0;
            for (m, spec) in messages.iter().zip(&specs) {
                let layout = layout_row(ui, &state, m, *spec, 600.0);
                let height = layout.height();
                assert!(height >= layout.above() + layout.bubble.y + layout.gap);
                let rect = Rect::from_min_size(Pos2::new(0.0, y), vec2(600.0, height));
                assert!(
                    paint_row(
                        ui,
                        &state,
                        &conv,
                        &[m],
                        *spec,
                        &layout,
                        rect,
                        &mut Vec::new()
                    )
                    .is_empty()
                );
                y += height;
            }
            // The reaction chip and the status pill add room under their bubbles.
            let plain = layout_row(ui, &state, &messages[0], specs[0], 600.0);
            let reacted = layout_row(ui, &state, &messages[1], specs[1], 600.0);
            assert!(reacted.reactions.is_some() && plain.reactions.is_none());
            assert_eq!(reacted.links.len(), 1);
            let last = layout_row(ui, &state, &messages[3], specs[3], 600.0);
            assert!(last.status.is_some() && last.separator.is_some());
            // The first bubble: a name and one line of text with its time in 13 px of
            // padding (the reference's 12 px inside a 1 px border).
            assert!(plain.framed && plain.sender.is_some() && plain.meta.is_none());
            assert!(
                (plain.bubble.y
                    - (2.0 * crate::look::Density::default().pad().y
                        + NAME_LINE
                        + NAME_GAP
                        + BODY_LINE))
                    .abs()
                    <= 1.0,
                "{:?}",
                plain.bubble
            );
            // Others' rows without a time or reactions need no room under them.
            assert!(plain.below.abs() < 0.01);
            // The reacted row ends its block: time inside, room for its chip below.
            assert!(reacted.meta.is_some() && (reacted.below - REACT_SPACE).abs() < 0.01);
            // The newest own row carries the status pill instead.
            assert!(
                (last.below - (REACT_SIZE / 2.0 + STATUS_GAP / 2.0 + STATUS_HEIGHT)).abs() < 0.01
            );
            assert!((last.above() - separator()).abs() < 0.01);
        });
        out.textures_delta.clear();
    }
}

#[test]
fn a_short_notice_is_centred_on_its_pill() {
    let (pill, text, row) = painted_notice("Lan added An to the group", 600.0);
    assert!(
        (pill.center().x - text.center().x).abs() < 0.6,
        "{pill:?} {text:?}"
    );
    assert!(
        (pill.center().y - text.center().y).abs() < 0.6,
        "{pill:?} {text:?}"
    );
    assert!(pill.contains_rect(text));
    assert!((pill.center().x - row.center().x).abs() < 0.6);
}

#[test]
fn a_long_notice_wraps_inside_a_narrow_pane() {
    let long = "Lan, An, Binh, Chau, Dung, Em, Phuc and Giang were added to the group by Hoa";
    let width = 260.0;
    let (pill, text, row) = painted_notice(long, width);
    assert!(text.height() > 30.0, "it wraps: {text:?}");
    assert!(row.contains_rect(pill), "{pill:?} inside {row:?}");
    assert!(pill.contains_rect(text), "{pill:?} holds {text:?}");
    assert!((pill.center().x - text.center().x).abs() < 0.6);
    assert!((pill.center().x - row.center().x).abs() < 0.6);
    assert!(pill.min.y >= row.min.y && pill.max.y <= row.max.y);
}

/// PC's `getDisplayEllipsisText(question, 2, 50)`.
#[test]
fn a_poll_notice_cuts_a_long_question() {
    // The question itself, when the message has it.
    let (text, question) = poll_event_text(
        "You voted in the poll: Which seat do you want?",
        "Which seat do you want?",
    );
    assert_eq!(text, "You voted in the poll: Which seat do you want?");
    assert_eq!(&text[question.unwrap()], "Which seat do you want?");
    let long = "Which of these very different places should we all meet at for lunch?";
    let (text, question) = poll_event_text(&format!("An closed the poll: {long}."), long);
    assert_eq!(
        text,
        "An closed the poll: Which of these very different places should we ...."
    );
    assert_eq!(
        &text[question.unwrap()],
        "Which of these very different places should we ..."
    );
    // Lines beyond the second are cut.
    assert_eq!(poll_question_text("a\nb\nc"), "a\nb ...");
    // A line without the question: what follows the first ": " is it.
    let (text, question) = poll_event_text("An voted in the poll: Which seat do you want?", "");
    assert_eq!(&text[question.unwrap()], "Which seat do you want?");
    assert_eq!(
        poll_event_text("No colon here", ""),
        ("No colon here".into(), None)
    );
}

#[test]
fn a_wrapped_notice_estimate_is_close_to_its_layout() {
    let long = "Lan, An, Binh, Chau, Dung, Em, Phuc and Giang were added to the group by Hoa";
    let mut m = msg(1, "lan", 0, false);
    m.body = MessageBody::Notice(long.into());
    let spec = specs(std::slice::from_ref(&m), true)[0];
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    let state = State::new();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let laid = layout_row(ui, &state, &m, spec, 260.0).height();
        let estimate = estimate_height(&m, spec, 260.0);
        assert!((laid - estimate).abs() <= 20.0, "{laid} vs {estimate}");
        assert!(
            estimate
                > estimate_height(
                    &{
                        let mut s = m.clone();
                        s.body = MessageBody::Notice("Hi".into());
                        s
                    },
                    spec,
                    260.0
                )
        );
    });
    out.textures_delta.clear();
}

#[test]
fn an_albums_caption_is_drawn_under_the_grid() {
    let ctx = harness();
    let plain = [album_photo(1, ""), album_photo(2, ""), album_photo(3, "")];
    let captioned = [
        album_photo(1, ""),
        album_photo(2, "Chuyến đi Đà Nẵng rất vui, đi cùng cả nhà"),
        album_photo(3, ""),
    ];
    let state = State::new();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let measure = |msgs: &[Message]| {
            let refs: Vec<&Message> = msgs.iter().collect();
            let specs = row_specs(&refs, false);
            assert_eq!(specs[0].album, 3);
            assert!(specs[1].hidden && specs[2].hidden);
            let layout = layout_group(ui, &state, &refs, specs[0], 800.0);
            (specs[0], layout)
        };
        let (plain_spec, plain_layout) = measure(&plain);
        let (cap_spec, cap_layout) = measure(&captioned);
        assert_eq!(plain_spec.album_caption, 0);
        assert!(!plain_layout.caption);
        assert_eq!(cap_spec.album_caption, 41);
        assert!(cap_layout.caption);
        assert!(cap_layout.framed, "a captioned grid sits in a bubble");
        assert!(cap_layout.body.text().starts_with("Chuyến đi"));
        // The caption's lines come under the grid, which keeps its size.
        let Visual::Album { size: plain_grid } = plain_layout.visual else {
            panic!("an album");
        };
        let Visual::Album { size: cap_grid } = cap_layout.visual else {
            panic!("an album");
        };
        assert_eq!(plain_grid, cap_grid);
        assert!(
            cap_layout.bubble.y >= cap_grid.y + CAPTION_TOP + BODY_LINE + CAPTION_BOTTOM,
            "{:?} {cap_grid:?}",
            cap_layout.bubble
        );
        assert!(cap_layout.height() > plain_layout.height());
        // The estimate knows about the caption too, and the key tells the two apart.
        assert!(
            estimate_height(&captioned[0], cap_spec, 800.0)
                > estimate_height(&plain[0], plain_spec, 800.0) + BODY_LINE
        );
        assert_ne!(
            cap_spec.key(&captioned[0], 800.0, 0),
            plain_spec.key(&plain[0], 800.0, 0)
        );
    });
    out.textures_delta.clear();
}

#[test]
fn a_long_text_is_folded_until_asked_for() {
    let long: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
    let mut m = msg(1, "lan", 0, false);
    m.body = MessageBody::Text(long.join("\n"));
    let mut short = msg(2, "lan", 1, false);
    short.body = MessageBody::Text(long[..COLLAPSE_OVER].join("\n"));
    let messages = [m, short];
    let state = State::new();
    let ctx = harness();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let mut spec = specs(&messages, false)[0];
        let folded = layout_row(ui, &state, &messages[0], spec, 600.0);
        assert_eq!(folded.body.rows.len(), COLLAPSED_LINES);
        assert_eq!(folded.fold.as_ref().map(|g| g.text()), Some("Show more"));
        spec.expanded = true;
        let open = layout_row(ui, &state, &messages[0], spec, 600.0);
        assert_eq!(open.body.rows.len(), 40);
        assert_eq!(open.fold.as_ref().map(|g| g.text()), Some("Show less"));
        assert!(open.bubble.y > folded.bubble.y);
        let spec = specs(&messages, false)[1];
        let short = layout_row(ui, &state, &messages[1], spec, 600.0);
        assert!(short.fold.is_none());
    });
    out.textures_delta.clear();
}

#[test]
fn a_theme_change_is_a_line_and_the_words_of_a_link_stand_above_its_card() {
    let mut theme = msg(1, "lan", 0, false);
    theme.body = MessageBody::Unsupported {
        msg_type: "chat.sync.theme".into(),
    };
    let shared = |text: &str| {
        MessageBody::Link(zalor_model::LinkPreview {
            url: "https://a.vn/".into(),
            title: "Title".into(),
            text: text.into(),
            ..zalor_model::LinkPreview::default()
        })
    };
    let mut bare = msg(2, "lan", 1, false);
    bare.body = shared("");
    let mut with = msg(3, "lan", 2, false);
    with.body = shared("look at https://a.vn/");
    let messages = [theme, bare, with];
    let state = State::new();
    let ctx = harness();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let specs = specs(&messages, false);
        let line = layout_row(ui, &state, &messages[0], specs[0], 600.0);
        assert_eq!(line.visual, Visual::Notice);
        assert!(line.body.text().ends_with("changed the chat theme"));
        let bare = layout_row(ui, &state, &messages[1], specs[1], 600.0);
        let with = layout_row(ui, &state, &messages[2], specs[2], 600.0);
        assert_eq!(with.links.len(), 1);
        assert!(with.bubble.y >= bare.bubble.y + BODY_LINE);
    });
    out.textures_delta.clear();
}

#[test]
fn the_words_of_a_link_are_counted_before_the_row_is_measured() {
    let link = |text: String| {
        let mut m = msg(1, "lan", 0, false);
        m.body = MessageBody::Link(zalor_model::LinkPreview {
            url: "https://a.vn/".into(),
            text,
            ..zalor_model::LinkPreview::default()
        });
        m
    };
    let (bare, long) = (link(String::new()), link("line\n".repeat(40)));
    let spec = specs(std::slice::from_ref(&bare), false)[0];
    let added = estimate_height(&long, spec, 600.0) - estimate_height(&bare, spec, 600.0);
    let folded = f32::from(u8::try_from(COLLAPSED_LINES + 1).unwrap_or(u8::MAX)) * BODY_LINE;
    assert!(
        (folded..folded + 2.0 * BODY_LINE).contains(&added),
        "{added}"
    );
}
