//! Headless tests of the video call UI: the header's video call button, the incoming video call
//! prompt (accept, voice only), the stage with both pictures as textures, the camera button, the
//! minimized corner window, the peer's camera turning off, and a narrow window.

use std::sync::mpsc;

use egui::{Event, Pos2, vec2};
use zalor_model::{
    Account, CallPhase, ClientEvent, Command, ConvId, Conversation, ConversationKind, Timestamp,
    UserId, VideoFeed, VideoImage, VideoSource,
};

use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::{icons, time_fmt};

fn texts(output: &egui::FullOutput) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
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

fn text_at(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    fn walk(shape: &egui::Shape, want: &str) -> Option<Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, want)),
            _ => None,
        }
    }
    output.shapes.iter().find_map(|s| walk(&s.shape, want))
}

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

fn frames(bench: &mut Bench, n: usize) -> egui::FullOutput {
    let mut last = None;
    for _ in 0..n {
        last = Some(bench.run(Vec::new()).0);
    }
    last.expect("one frame")
}

fn click(bench: &mut Bench, label: &str) -> egui::FullOutput {
    let output = frames(bench, 1);
    let pos = text_at(&output, label)
        .unwrap_or_else(|| panic!("{label:?} not painted: {:?}", texts(&output)));
    click_at(bench, pos)
}

fn click_at(bench: &mut Bench, pos: Pos2) -> egui::FullOutput {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![Event::PointerMoved(pos), button(true)]);
    bench.run(vec![button(false)]);
    frames(bench, 2)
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
        .filter(|c| !matches!(c, Command::GroupTools(_) | Command::LoadLastOnline { .. }))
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
