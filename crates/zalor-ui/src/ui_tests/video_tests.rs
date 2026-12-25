//! Headless tests of the video call UI: the header's video call button, the incoming video call
//! prompt (accept, voice only), the stage with both pictures as textures, the camera button, the
//! minimized corner window, the peer's camera turning off, and a narrow window. Group calls: the
//! header's group call button, the grid with names, pictures, the speaking ring and members
//! leaving, the incoming group prompt with the camera preview, the "join" banner of a call we
//! declined; the screen share picker and the "you are sharing" line.

use crate::test_support::{click, click_at, frames, text_at, texts};
use std::sync::mpsc;

use egui::{Event, Pos2, vec2};
use zalor_model::{
    Account, CallCommand, CallMember, CallMemberOutcome, CallMemberState, CallPhase, CallUpdate,
    ClientEvent, Command, ConvId, Conversation, ConversationKind, OngoingGroupCall, ScreenSource,
    Timestamp, UserId, VideoFeed, VideoImage, VideoSource,
};

use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::{icons, time_fmt};

/// Rectangles of the meshes painted with a user texture (the video pictures).
fn textured(output: &egui::FullOutput) -> Vec<egui::Rect> {
    fn walk(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                out.push(m.calc_bounds());
            }
            egui::Shape::Rect(r) if r.fill_texture_id() != egui::TextureId::default() => {
                out.push(r.rect);
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in &output.shapes {
        walk(&s.shape, &mut out);
    }
    out
}

/// Signed in, the 1-1 chat with Lan open.
fn setup(size: egui::Vec2) -> (Bench, mpsc::Receiver<Command>, VideoFeed) {
    let (tx, commands) = mpsc::channel();
    let feed = VideoFeed::new();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            video: feed.clone(),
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
        core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("u:lan"),
            ConversationKind::Direct {
                peer: UserId::new("lan"),
            },
            "Lan",
        )]));
        let follow = core.state_mut().open_conversation(&ConvId::new("u:lan"));
        core.dispatch_all(follow);
    }
    let bench = Bench::new(model, size);
    commands.try_iter().for_each(drop);
    (bench, commands, feed)
}

/// The commands sent since the last call, without the open chat's background loading (group
/// tools, the peer's last-online time).
fn sent(commands: &mpsc::Receiver<Command>) -> Vec<Command> {
    commands
        .try_iter()
        .filter(|c| {
            !matches!(
                c,
                Command::GroupTools(_)
                    | Command::Privacy(_)
                    | Command::LoadLastOnline { .. }
                    | Command::LoadGroupMembers { .. }
                    | Command::Call(CallCommand::TileWidths(_))
            )
        })
        .collect()
}

fn apply(bench: &Bench, event: ClientEvent) {
    bench.app.model().lock().apply(event);
}

fn connected_video_call(bench: &Bench) {
    apply(
        bench,
        ClientEvent::CallStarted {
            call_id: 5,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            video: true,
        },
    );
    apply(
        bench,
        ClientEvent::CallPhase {
            call_id: 5,
            phase: CallPhase::Connected,
            at: Timestamp(time_fmt::now().millis() - 3_000),
        },
    );
}

fn picture(width: u32, height: u32, rgb: [u8; 3]) -> VideoImage {
    let px = [rgb[0], rgb[1], rgb[2], 255];
    VideoImage::new(width, height, px.repeat((width * height) as usize)).unwrap()
}

#[test]
fn header_button_starts_a_video_call_on_the_stage() {
    let (mut bench, commands, _feed) = setup(vec2(1280.0, 800.0));
    frames(&mut bench, 2);
    click(&mut bench, icons::VIDEO_CAMERA);
    assert_eq!(
        sent(&commands),
        [Command::StartCall {
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            video: true
        }]
    );
    let out = frames(&mut bench, 2);
    let t = texts(&out);
    // The stage replaced the chats: no picture yet, the peer's name and state, the controls.
    assert!(t.iter().any(|x| x == "Calling…"), "{t:?}");
    for label in ["Camera off", "Mute", "Hang up", "Chats", "Full screen"] {
        assert!(t.iter().any(|x| x == label), "{label}: {t:?}");
    }
    assert!(textured(&out).is_empty());
}

#[test]
fn stage_shows_both_pictures_and_the_camera_button_works() {
    let size = vec2(1280.0, 800.0);
    let (mut bench, commands, feed) = setup(size);
    connected_video_call(&bench);
    feed.publish(VideoSource::Remote, picture(64, 36, [200, 30, 30]));
    feed.publish(VideoSource::Local, picture(32, 24, [30, 200, 30]));
    let out = frames(&mut bench, 2);
    assert_eq!(
        bench.app.video_view().texture_sizes(),
        (Some(vec2(64.0, 36.0)), Some(vec2(32.0, 24.0)))
    );
    let rects = textured(&out);
    assert_eq!(rects.len(), 2, "{rects:?}");
    let screen = egui::Rect::from_min_size(Pos2::ZERO, size);
    let (big, small) = if rects[0].area() > rects[1].area() {
        (rects[0], rects[1])
    } else {
        (rects[1], rects[0])
    };
    assert!(screen.contains_rect(big) && screen.contains_rect(small));
    // The peer fills the width (16:9 in a wide stage would fill the height instead).
    assert!(
        big.width() > 0.6 * size.x || big.height() > 0.6 * size.y,
        "{big:?}"
    );
    // Ours sits in the bottom-right corner.
    assert!(
        small.center().x > size.x * 0.6 && small.center().y > size.y * 0.5,
        "{small:?}"
    );
    assert!((small.width() / small.height() - 4.0 / 3.0).abs() < 0.05);

    // A new picture replaces the texture in place.
    feed.publish(VideoSource::Remote, picture(64, 36, [10, 10, 200]));
    frames(&mut bench, 1);
    assert_eq!(
        bench.app.video_view().texture_sizes().0,
        Some(vec2(64.0, 36.0))
    );

    click(&mut bench, "Camera off");
    assert_eq!(sent(&commands), [Command::SetCallCamera { on: false }]);
    let out = frames(&mut bench, 1);
    assert!(texts(&out).iter().any(|t| t == "Camera on"));
    assert_eq!(bench.app.video_view().texture_sizes().1, None, "no preview");
    click(&mut bench, "Mute");
    assert_eq!(sent(&commands), [Command::SetCallMuted { muted: true }]);

    // The peer turns its camera off: its avatar and "camera off" instead of a frozen picture.
    apply(
        &bench,
        ClientEvent::CallPeerCamera {
            call_id: 5,
            on: false,
        },
    );
    let out = frames(&mut bench, 2);
    assert!(textured(&out).is_empty());
    assert!(
        texts(&out).iter().any(|t| t.ends_with("· camera off")),
        "{:?}",
        texts(&out)
    );
    apply(
        &bench,
        ClientEvent::CallPeerCamera {
            call_id: 5,
            on: true,
        },
    );
    feed.publish(VideoSource::Remote, picture(64, 36, [10, 200, 10]));

    // Back to the chats: the conversation shows, the peer's picture floats in the corner, and
    // a click on it opens the stage again.
    let out = click(&mut bench, "Chats");
    assert!(texts(&out).iter().any(|t| t == "Lan"));
    assert!(!texts(&out).iter().any(|t| t == "Full screen"));
    let mini = textured(&out);
    assert_eq!(mini.len(), 1, "{mini:?}");
    assert!(mini[0].width() <= 240.0);
    let out = click_at(&mut bench, mini[0].center());
    assert!(texts(&out).iter().any(|t| t == "Full screen"));

    click(&mut bench, "Hang up");
    assert_eq!(sent(&commands), [Command::HangUpCall]);
}

#[test]
fn incoming_video_call_can_be_answered_without_the_camera() {
    let (mut bench, commands, _feed) = setup(vec2(1000.0, 700.0));
    apply(
        &bench,
        ClientEvent::CallIncoming {
            call_id: 9,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            peer_name: "Lan".into(),
            video: true,
        },
    );
    let out = frames(&mut bench, 3);
    let t = texts(&out);
    assert!(t.iter().any(|x| x == "Incoming video call"), "{t:?}");
    for label in ["Decline", "Voice only", "Accept"] {
        assert!(t.iter().any(|x| x == label), "{label}: {t:?}");
    }
    click(&mut bench, "Voice only");
    assert_eq!(
        sent(&commands),
        [Command::SetCallCamera { on: false }, Command::AnswerCall]
    );
    let call = bench.app.model().lock().state().call().cloned().unwrap();
    assert!(call.video && !call.camera_on);
    // Answered: the stage, with the camera button offering to turn it on.
    let out = frames(&mut bench, 2);
    assert!(texts(&out).iter().any(|x| x == "Camera on"));
}

#[test]
fn narrow_window_keeps_the_stage_inside() {
    let size = vec2(360.0, 640.0);
    let (mut bench, _commands, feed) = setup(size);
    connected_video_call(&bench);
    feed.publish(VideoSource::Remote, picture(640, 360, [200, 30, 30]));
    feed.publish(VideoSource::Local, picture(360, 640, [30, 200, 30]));
    let out = frames(&mut bench, 3);
    let screen = egui::Rect::from_min_size(Pos2::ZERO, size);
    let rects = textured(&out);
    assert_eq!(rects.len(), 2);
    for r in &rects {
        assert!(screen.expand(0.5).contains_rect(*r), "{r:?}");
    }
    let t = texts(&out);
    assert!(!t.iter().any(|x| x == "Full screen"), "no room: {t:?}");
    for label in ["Camera off", "Mute", "Hang up", "Chats"] {
        let pos = text_at(&out, label).unwrap_or_else(|| panic!("{label}: {t:?}"));
        assert!(screen.contains(pos), "{label} at {pos:?}");
    }
}

// ---- group calls, screen sharing --------------------------------------------------------------

fn member(uid: u32, name: &str, state: CallMemberState) -> CallMember {
    CallMember {
        uid,
        user: Some(UserId::new(format!("z{uid}"))),
        name: name.into(),
        avatar_url: None,
        state,
        muted: false,
        camera_on: false,
        speaking: false,
    }
}

/// Signed in, the group "Team" open (members known).
fn setup_group(size: egui::Vec2) -> (Bench, mpsc::Receiver<Command>, VideoFeed) {
    let (bench, commands, feed) = setup(size);
    {
        let mut core = bench.app.model().lock();
        core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("g:team"),
            ConversationKind::Group { member_count: 3 },
            "Team",
        )]));
        let follow = core.state_mut().open_conversation(&ConvId::new("g:team"));
        core.dispatch_all(follow);
    }
    commands.try_iter().for_each(drop);
    (bench, commands, feed)
}

#[test]
fn group_header_starts_a_group_call_and_the_grid_shows_members() {
    let size = vec2(1280.0, 800.0);
    let (mut bench, commands, feed) = setup_group(size);
    frames(&mut bench, 2);
    click(&mut bench, icons::VIDEO_CAMERA);
    let sent = sent(&commands);
    assert!(
        matches!(
            &sent[..],
            [Command::Call(CallCommand::StartGroupCall { conv, video: true, .. })] if conv.as_str() == "g:team"
        ),
        "{sent:?}"
    );
    // The client starts it; members are rung, one joins and talks with the camera on.
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::GroupStarted {
            call_id: 70,
            conv: ConvId::new("g:team"),
            title: "Team".into(),
            video: true,
        }),
    );
    let mut an = member(101, "An", CallMemberState::InCall);
    an.camera_on = true;
    let mut binh = member(102, "Binh", CallMemberState::Ringing);
    binh.muted = true;
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 70,
            members: vec![an, binh, member(103, "Gone", CallMemberState::Left)],
        }),
    );
    apply(
        &bench,
        ClientEvent::CallPhase {
            call_id: 70,
            phase: CallPhase::Connected,
            at: Timestamp(time_fmt::now().millis() - 5_000),
        },
    );
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::Speaking {
            call_id: 70,
            uid: 101,
            on: true,
        }),
    );
    feed.publish(VideoSource::Member(101), picture(64, 36, [200, 30, 30]));
    feed.publish(VideoSource::Local, picture(32, 24, [30, 200, 30]));
    let out = frames(&mut bench, 3);
    let t = texts(&out);
    for label in ["You", "An", "Leave", "Mute", "Camera off", "Share screen"] {
        assert!(t.iter().any(|x| x == label), "{label}: {t:?}");
    }
    assert!(
        t.iter().any(|x| x.ends_with("Binh · ringing…")),
        "muted and ringing: {t:?}"
    );
    assert!(
        !t.iter().any(|x| x.contains("Gone")),
        "left members go: {t:?}"
    );
    assert!(t.iter().any(|x| x.contains("2 in the call")), "{t:?}");
    // Three tiles; ours and An's carry pictures.
    assert_eq!(bench.app.video_view().member_textures(), [101]);
    let rects = textured(&out);
    assert_eq!(rects.len(), 2, "{rects:?}");
    let screen = egui::Rect::from_min_size(Pos2::ZERO, size);
    assert!(rects.iter().all(|r| screen.contains_rect(*r)));
    // The speaker's tile has the green ring.
    assert!(has_stroke(&out, crate::tokens::status::ACCEPT));

    // An stops talking and turns the camera off: the avatar instead of a frozen picture.
    let mut an = member(101, "An", CallMemberState::InCall);
    an.camera_on = false;
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 70,
            members: vec![an],
        }),
    );
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::Speaking {
            call_id: 70,
            uid: 101,
            on: false,
        }),
    );
    let out = frames(&mut bench, 2);
    assert!(bench.app.video_view().member_textures().is_empty());
    assert!(!has_stroke(&out, crate::tokens::status::ACCEPT));

    click(&mut bench, "Mute");
    assert_eq!(sent_now(&commands), [Command::SetCallMuted { muted: true }]);
    click(&mut bench, "Leave");
    assert_eq!(sent_now(&commands), [Command::HangUpCall]);
}

fn sent_now(commands: &mpsc::Receiver<Command>) -> Vec<Command> {
    sent(commands)
}

fn has_stroke(output: &egui::FullOutput, color: egui::Color32) -> bool {
    fn walk(shape: &egui::Shape, color: egui::Color32) -> bool {
        match shape {
            egui::Shape::Rect(r) => r.stroke.color == color && r.stroke.width >= 2.0,
            egui::Shape::Vec(v) => v.iter().any(|s| walk(s, color)),
            _ => false,
        }
    }
    output.shapes.iter().any(|s| walk(&s.shape, color))
}

#[test]
fn incoming_group_call_prompt_shows_the_group_and_a_preview() {
    let (mut bench, commands, feed) = setup_group(vec2(1000.0, 700.0));
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::GroupIncoming {
            call_id: 71,
            conv: ConvId::new("g:team"),
            title: "Team".into(),
            inviter: "An".into(),
            video: true,
            members: vec![member(101, "An", CallMemberState::InCall)],
        }),
    );
    feed.publish(VideoSource::Local, picture(64, 48, [30, 200, 30]));
    let out = frames(&mut bench, 3);
    let t = texts(&out);
    for label in [
        "Incoming group video call",
        "Team",
        "An is inviting you",
        "In the call: An",
        "Decline",
        "Voice only",
        "Join",
    ] {
        assert!(t.iter().any(|x| x == label), "{label}: {t:?}");
    }
    // Our camera's preview in the prompt.
    assert_eq!(textured(&out).len(), 1, "{:?}", textured(&out));
    click(&mut bench, "Join");
    assert_eq!(sent(&commands), [Command::AnswerCall]);
}

#[test]
fn incoming_group_call_declined_leaves_a_join_banner() {
    let (mut bench, commands, _feed) = setup_group(vec2(1000.0, 700.0));
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::GroupIncoming {
            call_id: 72,
            conv: ConvId::new("g:team"),
            title: "Team".into(),
            inviter: "An".into(),
            video: false,
            members: Vec::new(),
        }),
    );
    frames(&mut bench, 2);
    click(&mut bench, "Decline");
    assert_eq!(sent(&commands), [Command::DeclineCall]);
    apply(
        &bench,
        ClientEvent::CallEnded {
            call_id: Some(72),
            conv: ConvId::new("g:team"),
            peer: UserId::new(""),
            outgoing: false,
            video: false,
            outcome: zalor_model::CallOutcome::Declined,
            duration_s: 0,
            ts: time_fmt::now(),
        },
    );
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::Ongoing(OngoingGroupCall {
            call_id: 72,
            conv: ConvId::new("g:team"),
            title: "Team".into(),
            video: false,
            in_call: 2,
        })),
    );
    let out = frames(&mut bench, 2);
    let t = texts(&out);
    assert!(t.iter().any(|x| x == "Group call in progress"), "{t:?}");
    assert!(t.iter().any(|x| x == "2 in the call"), "{t:?}");
    click(&mut bench, "Join");
    assert_eq!(
        sent(&commands),
        [Command::Call(CallCommand::JoinGroupCall {
            call_id: 72,
            video: false
        })]
    );
    // Joining: the stage opens; the banner is gone once the call is over.
    let out = frames(&mut bench, 2);
    assert!(texts(&out).iter().any(|x| x == "Leave"));
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::OngoingGone { call_id: 72 }),
    );
    apply(
        &bench,
        ClientEvent::CallEnded {
            call_id: Some(72),
            conv: ConvId::new("g:team"),
            peer: UserId::new(""),
            outgoing: false,
            video: false,
            outcome: zalor_model::CallOutcome::Completed,
            duration_s: 3,
            ts: time_fmt::now(),
        },
    );
    let out = frames(&mut bench, 2);
    assert!(!texts(&out).iter().any(|x| x == "Group call in progress"));
}

fn two_sources() -> Vec<ScreenSource> {
    vec![
        ScreenSource::Monitor {
            id: 1,
            name: "Built-in display".into(),
        },
        ScreenSource::Window {
            id: 9,
            title: "Slides".into(),
        },
    ]
}

#[test]
fn share_screen_picker_and_the_sharing_line() {
    let (mut bench, commands, _feed) = setup(vec2(1280.0, 800.0));
    bench.app.video_view_mut().sources = two_sources;
    connected_video_call(&bench);
    frames(&mut bench, 2);
    let out = click(&mut bench, "Share screen");
    let t = texts(&out);
    for label in [
        "Share your screen",
        "Screens",
        "Built-in display",
        "Windows",
        "Slides",
    ] {
        assert!(t.iter().any(|x| x == label), "{label}: {t:?}");
    }
    let out = click(&mut bench, "Slides");
    assert_eq!(
        sent(&commands),
        [Command::Call(CallCommand::ShareScreen {
            source: Some(ScreenSource::Window {
                id: 9,
                title: "Slides".into()
            })
        })]
    );
    let _ = out;
    let out = frames(&mut bench, 2);
    let t = texts(&out);
    assert!(t.iter().any(|x| x == "You are sharing Slides"), "{t:?}");
    assert!(!t.iter().any(|x| x == "Share your screen"), "picker closed");
    // Stop from the line on top.
    let out = frames(&mut bench, 1);
    let stop = text_at(&out, "Stop sharing").expect("a stop button");
    click_at(&mut bench, stop);
    assert_eq!(
        sent(&commands),
        [Command::Call(CallCommand::ShareScreen { source: None })]
    );
    let out = frames(&mut bench, 2);
    assert!(!texts(&out).iter().any(|x| x.starts_with("You are sharing")));
}

#[test]
fn voice_call_bar_offers_no_camera_switch() {
    let (mut bench, _commands, _feed) = setup(vec2(1280.0, 800.0));
    apply(
        &bench,
        ClientEvent::CallStarted {
            call_id: 6,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            video: false,
        },
    );
    let out = frames(&mut bench, 2);
    // Shown greyed out, as Zalo PC does: there is no known voice-to-video signal.
    assert!(texts(&out).iter().any(|x| x == "Camera"));
}

#[test]
fn grid_layout_fits_tiles() {
    use crate::video_view::grid_layout;
    let area = egui::Rect::from_min_size(Pos2::new(10.0, 20.0), vec2(1200.0, 700.0));
    for n in 1..=9 {
        let tiles = grid_layout(area, n);
        assert_eq!(tiles.len(), n);
        for (i, a) in tiles.iter().enumerate() {
            assert!(area.expand(0.5).contains_rect(*a), "{n}: {a:?}");
            assert!((a.width() / a.height() - 16.0 / 9.0).abs() < 0.01);
            for b in &tiles[i + 1..] {
                assert!(!a.shrink(0.5).intersects(b.shrink(0.5)), "{n}: overlap");
            }
        }
    }
    assert!(grid_layout(area, 0).is_empty());
    // Two side by side in a wide area, four as a 2x2.
    let wide = egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 600.0));
    let two = grid_layout(wide, 2);
    assert!((two[0].center().y - two[1].center().y).abs() < 0.5);
    let four = grid_layout(area, 4);
    assert!((four[0].center().x - four[2].center().x).abs() < 0.5);
}

#[test]
fn speaker_layout_gives_the_speaker_the_big_tile() {
    use crate::video_view::speaker_layout;
    let area = egui::Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0));
    let rects = speaker_layout(area, 4);
    assert_eq!(rects.len(), 4);
    // The second tile (the speaker) is the big one, above the strip of the others.
    assert!(rects[1].width() > 2.0 * rects[0].width());
    for i in [0, 2, 3] {
        assert!(rects[i].min.y >= rects[1].max.y, "{:?}", rects[i]);
        assert!(area.expand(0.5).contains_rect(rects[i]));
    }
}

// ---- the platform's call controls ---------------------------------------------------------------

thread_local! {
    static SPEAKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLIPS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

static PLATFORM: crate::CallControls = crate::CallControls {
    access: |_, _| zalor_audio::MicAccess::Granted,
    app_settings: || {},
    speaker_on: || SPEAKER.get(),
    set_speaker: |on| SPEAKER.set(on),
    flip_camera: || FLIPS.set(FLIPS.get() + 1),
};

/// A finger's tap, so that the sizes stay those of touch mode.
fn tap(bench: &mut Bench, pos: Pos2) {
    let finger = |phase| Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    };
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![
        finger(egui::TouchPhase::Start),
        Event::PointerMoved(pos),
        button(true),
    ]);
    bench.run(vec![
        finger(egui::TouchPhase::End),
        button(false),
        Event::PointerGone,
    ]);
    frames(bench, 2);
}

/// Where the control with the accessible name `name` is, if it is shown.
fn named(bench: &mut Bench, name: &str) -> Option<egui::Rect> {
    bench.ctx.enable_accesskit();
    frames(bench, 1);
    let update = frames(bench, 1).platform_output.accesskit_update?;
    update.nodes.iter().find_map(|(_, node)| {
        let b = node.bounds().filter(|_| node.label() == Some(name))?;
        #[expect(clippy::cast_possible_truncation, reason = "screen points")]
        let at = |x: f64, y: f64| egui::pos2(x as f32, y as f32);
        Some(egui::Rect::from_min_max(at(b.x0, b.y0), at(b.x1, b.y1)))
    })
}

#[test]
fn a_320_wide_video_call_has_the_loudspeaker_in_reach_and_the_camera_switch_in_the_menu() {
    crate::calls::set_test_call_controls(&PLATFORM);
    let size = vec2(320.0, 568.0);
    let (mut bench, commands, feed) = setup(size);
    connected_video_call(&bench);
    feed.publish(VideoSource::Local, picture(360, 640, [30, 200, 30]));
    crate::input_mode::set(&bench.ctx, crate::input_mode::InputMode::Touch);
    frames(&mut bench, 3);
    let screen = egui::Rect::from_min_size(Pos2::ZERO, size);
    let speaker = named(&mut bench, "Speaker on").expect("the loudspeaker toggle");
    assert!(screen.contains_rect(speaker), "{speaker:?}");
    assert!(speaker.height() >= 43.5, "{speaker:?}");
    tap(&mut bench, speaker.center());
    assert!(SPEAKER.get());
    assert!(named(&mut bench, "Speaker off").is_some());
    assert_eq!(sent(&commands), []);
    for label in [icons::DOTS_THREE, "Switch camera"] {
        let out = frames(&mut bench, 2);
        let pos = text_at(&out, label).unwrap_or_else(|| panic!("{label}: {:?}", texts(&out)));
        tap(&mut bench, pos);
    }
    assert_eq!(FLIPS.get(), 1);
}

#[test]
fn a_320_wide_voice_call_bar_has_the_loudspeaker() {
    crate::calls::set_test_call_controls(&PLATFORM);
    let size = vec2(320.0, 568.0);
    let (mut bench, _commands, _feed) = setup(size);
    for event in [
        ClientEvent::CallStarted {
            call_id: 8,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            video: false,
        },
        ClientEvent::CallPhase {
            call_id: 8,
            phase: CallPhase::Connected,
            at: Timestamp(time_fmt::now().millis() - 3_000),
        },
    ] {
        apply(&bench, event);
    }
    let out = frames(&mut bench, 3);
    let pos = text_at(&out, "Speaker on").expect("the loudspeaker toggle");
    let screen = egui::Rect::from_min_size(Pos2::ZERO, size);
    assert!(screen.contains(pos), "{pos:?}");
    click(&mut bench, "Speaker on");
    assert!(SPEAKER.get());
    click(&mut bench, "Speaker off");
    assert!(!SPEAKER.get());
}

/// The group call's name, its view button and the sharing line keep off the tiles, whatever
/// the grid's shape.
#[test]
#[expect(clippy::too_many_lines, reason = "one set-up, checked at every size")]
fn the_group_call_tiles_stay_under_the_name_and_the_top_buttons() {
    fn tiles(out: &egui::FullOutput) -> Vec<egui::Rect> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == crate::tokens::overlay::TILE => Some(r.rect),
                _ => None,
            })
            .collect()
    }
    let title = "A group with a rather long name, for a narrow window";
    for size in [
        vec2(320.0, 568.0),
        vec2(800.0, 360.0),
        vec2(768.0, 1024.0),
        vec2(1280.0, 800.0),
    ] {
        for sharing in [false, true] {
            let (mut bench, _commands, _feed) = setup_group(size);
            apply(
                &bench,
                ClientEvent::CallUpdate(CallUpdate::GroupStarted {
                    call_id: 70,
                    conv: ConvId::new("g:team"),
                    title: title.into(),
                    video: true,
                }),
            );
            let members = (0..7)
                .map(|i| member(101 + i, "An", CallMemberState::InCall))
                .collect();
            apply(
                &bench,
                ClientEvent::CallUpdate(CallUpdate::Members {
                    call_id: 70,
                    members,
                }),
            );
            apply(
                &bench,
                ClientEvent::CallPhase {
                    call_id: 70,
                    phase: CallPhase::Connected,
                    at: Timestamp(time_fmt::now().millis() - 5_000),
                },
            );
            if sharing {
                let mut core = bench.app.model().lock();
                let command = core.state_mut().share_screen(Some(two_sources().remove(0)));
                core.dispatch_all(command);
            }
            let out = frames(&mut bench, 3);
            let tiles = tiles(&out);
            assert_eq!(tiles.len(), 8, "{size:?}");
            let t = texts(&out);
            assert_eq!(
                t.iter().any(|x| x.starts_with("You are sharing")),
                sharing,
                "{size:?}: {t:?}"
            );
            // Nor does the name in the call strip lie under the strip's buttons.
            let words: Vec<(String, egui::Rect)> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_owned(),
                        t.galley.rect.translate(t.pos.to_vec2()),
                    )),
                    _ => None,
                })
                .collect();
            let hang_up = ["Hang up", "Add members"];
            for (name, at) in words.iter().filter(|(w, _)| w == title) {
                for (button, under) in words.iter().filter(|(w, _)| hang_up.contains(&w.as_str())) {
                    assert!(
                        !at.shrink(1.0).intersects(*under),
                        "{size:?}: {name:?} at {at:?} is under {button:?} at {under:?}"
                    );
                }
            }
            for shape in &out.shapes {
                let egui::Shape::Text(text) = &shape.shape else {
                    continue;
                };
                let words = text.galley.text();
                let top = words.starts_with("A group")
                    || words.starts_with("You are sharing")
                    || ["Speaker view", "Stop sharing"].contains(&words);
                if !top {
                    continue;
                }
                let at = text.galley.rect.translate(text.pos.to_vec2());
                assert!(
                    tiles.iter().all(|tile| !tile.intersects(at)),
                    "{size:?} sharing {sharing}: {words:?} at {at:?} is on a tile"
                );
                assert!(
                    at.min.x >= 0.0 && at.max.x <= size.x,
                    "{size:?}: {words:?} at {at:?}"
                );
            }
        }
    }
}

#[test]
fn a_member_who_declined_says_so_and_can_be_rung_again() {
    let (mut bench, commands, _feed) = setup_group(vec2(1280.0, 800.0));
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::GroupStarted {
            call_id: 70,
            conv: ConvId::new("g:team"),
            title: "Team".into(),
            video: false,
        }),
    );
    let binh = member(
        102,
        "Binh",
        CallMemberState::Failed(CallMemberOutcome::Declined),
    );
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 70,
            members: vec![member(101, "An", CallMemberState::InCall), binh],
        }),
    );
    apply(
        &bench,
        ClientEvent::CallPhase {
            call_id: 70,
            phase: CallPhase::Connected,
            at: time_fmt::now(),
        },
    );
    let out = frames(&mut bench, 3);
    assert!(
        texts(&out).iter().any(|x| x.ends_with("Binh declined")),
        "{:?}",
        texts(&out)
    );
    sent_now(&commands);
    click(&mut bench, "Ring again");
    assert!(
        sent_now(&commands)
            .iter()
            .any(|c| matches!(c, Command::Call(CallCommand::InviteToGroupCall { .. }))),
        "not rung again"
    );
}

#[test]
fn a_call_can_move_to_its_small_window_and_back() {
    let (mut bench, commands, _feed) = setup(vec2(1280.0, 800.0));
    connected_video_call(&bench);
    let out = frames(&mut bench, 2);
    assert!(
        !texts(&out).iter().any(|x| x == "Small window"),
        "a platform with one window offers none"
    );
    bench.ctx.set_embed_viewports(false);
    frames(&mut bench, 2);
    click(&mut bench, "Small window");
    assert!(bench.app.video_view().popped());
    sent_now(&commands);
    click(&mut bench, "Mute");
    assert!(
        sent_now(&commands).contains(&Command::SetCallMuted { muted: true }),
        "mute did nothing"
    );
}

#[test]
fn an_ended_call_is_in_the_history_and_can_be_called_back() {
    let (mut bench, commands, _feed) = setup(vec2(360.0, 800.0));
    connected_video_call(&bench);
    apply(
        &bench,
        ClientEvent::CallEnded {
            call_id: Some(5),
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            outgoing: true,
            video: true,
            outcome: zalor_model::CallOutcome::Completed,
            duration_s: 3,
            ts: time_fmt::now(),
        },
    );
    frames(&mut bench, 2);
    sent_now(&commands);
    crate::calls::history::request(&bench.ctx);
    let out = frames(&mut bench, 3);
    let t = texts(&out);
    for label in ["Call history", "Lan"] {
        assert!(t.iter().any(|x| x == label), "{label}: {t:?}");
    }
    // The row's button: the last such icon painted, over the header's.
    let pos = out
        .shapes
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == icons::VIDEO_CAMERA => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .expect("a call back button");
    click_at(&mut bench, pos);
    let after = frames(&mut bench, 2);
    let sent = sent_now(&commands);
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::StartCall { video: true, .. })),
        "not called back: {sent:?} {:?}",
        texts(&after)
    );
}

/// An outgoing call has no id until the server answers; its small window stays when it gets one.
#[test]
fn a_small_window_opened_while_dialing_stays() {
    let (mut bench, commands, _feed) = setup(vec2(1280.0, 800.0));
    bench.ctx.set_embed_viewports(false);
    {
        let mut core = bench.app.model().lock();
        core.call_intent(|s| s.start_video_call(&ConvId::new("u:lan")));
    }
    frames(&mut bench, 2);
    click(&mut bench, "Small window");
    apply(
        &bench,
        ClientEvent::CallStarted {
            call_id: 5,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            video: true,
        },
    );
    frames(&mut bench, 3);
    assert!(bench.app.video_view().popped(), "the window closed");
    sent_now(&commands);
}

/// A long reason stays inside its tile on the smallest screen, in both languages' worth of room.
#[test]
fn a_long_reason_stays_inside_its_tile() {
    let (mut bench, _commands, _feed) = setup_group(vec2(320.0, 568.0));
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::GroupStarted {
            call_id: 70,
            conv: ConvId::new("g:team"),
            title: "Team".into(),
            video: false,
        }),
    );
    let failed = |uid, why| member(uid, "Dung", CallMemberState::Failed(why));
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 70,
            members: vec![
                member(101, "An", CallMemberState::InCall),
                failed(102, CallMemberOutcome::Unsupported),
                failed(103, CallMemberOutcome::Declined),
            ],
        }),
    );
    apply(
        &bench,
        ClientEvent::CallPhase {
            call_id: 70,
            phase: CallPhase::Connected,
            at: time_fmt::now(),
        },
    );
    let out = frames(&mut bench, 3);
    let tiles: Vec<egui::Rect> = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.fill == crate::tokens::overlay::TILE => Some(r.rect),
            _ => None,
        })
        .collect();
    assert_eq!(tiles.len(), 4, "{tiles:?}");
    let mut seen = 0;
    for clipped in &out.shapes {
        let egui::Shape::Text(t) = &clipped.shape else {
            continue;
        };
        if !t.galley.text().starts_with("Dung ") {
            continue;
        }
        let at = t.galley.rect.translate(t.pos.to_vec2());
        assert!(
            tiles.iter().any(|tile| tile.contains_rect(at.shrink(1.0))),
            "{:?} at {at:?}, tiles {tiles:?}",
            t.galley.text()
        );
        seen += 1;
    }
    assert_eq!(seen, 2);
}

/// A tile with room keeps the avatar below "Ring again".
#[test]
fn a_large_tile_shows_the_avatar_and_ring_again() {
    let (mut bench, _commands, _feed) = setup_group(vec2(1280.0, 800.0));
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::GroupStarted {
            call_id: 70,
            conv: ConvId::new("g:team"),
            title: "Team".into(),
            video: false,
        }),
    );
    apply(
        &bench,
        ClientEvent::CallUpdate(CallUpdate::Members {
            call_id: 70,
            members: vec![
                member(101, "An", CallMemberState::InCall),
                member(
                    102,
                    "Dung",
                    CallMemberState::Failed(CallMemberOutcome::Declined),
                ),
            ],
        }),
    );
    apply(
        &bench,
        ClientEvent::CallPhase {
            call_id: 70,
            phase: CallPhase::Connected,
            at: time_fmt::now(),
        },
    );
    let out = frames(&mut bench, 3);
    let text = |want: &str| {
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                Some(t.galley.rect.translate(t.pos.to_vec2()))
            }
            _ => None,
        })
    };
    let again = text(crate::i18n::t("group_call.ring_again")).expect("ring again");
    let initial = text("D").expect("the avatar of the member who declined");
    assert!(
        initial.top() > again.bottom(),
        "{initial:?} under {again:?}"
    );
}

#[test]
fn the_menus_of_the_video_view_fit() {
    for group in [false, true] {
        let menus = crate::menu_check::menus_fit("video view", 1, || {
            let (bench, commands, _feed) = if group {
                setup_group(vec2(1280.0, 800.0))
            } else {
                setup(vec2(1280.0, 800.0))
            };
            if group {
                apply(
                    &bench,
                    ClientEvent::CallUpdate(CallUpdate::GroupStarted {
                        call_id: 70,
                        conv: ConvId::new("g:team"),
                        title: "Team".into(),
                        video: true,
                    }),
                );
                apply(
                    &bench,
                    ClientEvent::CallUpdate(CallUpdate::Members {
                        call_id: 70,
                        members: vec![member(101, "An", CallMemberState::InCall)],
                    }),
                );
                apply(
                    &bench,
                    ClientEvent::CallPhase {
                        call_id: 70,
                        phase: CallPhase::Connected,
                        at: Timestamp(time_fmt::now().millis() - 5_000),
                    },
                );
            } else {
                connected_video_call(&bench);
            }
            let mut bench = bench;
            move |ui: &mut egui::Ui| {
                let _kept = &commands;
                bench.app.draw(ui);
            }
        });
        crate::menu_check::assert_opens(&menus, if group { "Mute for me" } else { "Hold" });
    }
}
