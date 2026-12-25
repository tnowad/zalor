//! Headless tests of the media viewers and the call screen on every size of screen, driven by
//! simulated fingers: the events `egui-winit` makes of a touch.

use std::cell::Cell;
use std::time::{Duration, Instant};

use egui::{Context, Event, Pos2, Rect, TouchPhase, Vec2, pos2, vec2};
use zalor_model::{
    Account, Call, CallLink, CallPhase, ClientEvent, Command, ConvId, State, Timestamp, UserId,
    VideoFeed,
};
use zalor_video::testing::{TempClip, sample_clip};

use crate::call_bar::{self, CallAction};
use crate::image_viewer::{self, ViewerItem};
use crate::video_view::VideoView;
use crate::{icons, input_mode, media, video_viewer};

const SIZES: [Vec2; 5] = [
    vec2(320.0, 568.0),
    vec2(360.0, 800.0),
    vec2(800.0, 360.0),
    vec2(768.0, 1024.0),
    vec2(1280.0, 800.0),
];

struct Screen {
    ctx: Context,
    size: Vec2,
    time: Cell<f64>,
}

impl Screen {
    fn new(size: Vec2) -> Self {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        Self {
            ctx,
            size,
            time: Cell::new(0.0),
        }
    }

    fn run(&self, events: Vec<Event>, draw: &mut dyn FnMut(&mut egui::Ui)) -> egui::FullOutput {
        self.time.set(self.time.get() + 1.0 / 60.0);
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time.get()),
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| draw(ui));
        output.textures_delta.clear();
        output
    }
}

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

/// The first finger, which also moves the pointer.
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

fn signed_in() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    state
}

/// A screen with the viewer open on the second of three pictures (800x400).
struct Photos {
    screen: Screen,
    state: State,
}

impl Photos {
    fn new(size: Vec2) -> Self {
        let screen = Screen::new(size);
        let mut state = signed_in();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(800, 400, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("encode");
        let bytes = png.into_inner();
        let items: Vec<ViewerItem> = (0..3)
            .map(|i| {
                ViewerItem {
                    url: format!("https://p.test/touch-{i}.png"),
                    name: format!("{i}.png"),
                    // No thumbnail: the list draws placeholders, the pictures are the only
                    // textures.
                    thumb_url: String::new(),
                    origin: None,
                }
            })
            .collect();
        // Fetch and decode all three, as the app does.
        let urls: Vec<String> = items.iter().map(|i| i.url.clone()).collect();
        let end = Instant::now() + Duration::from_secs(60);
        let mut ready = 0;
        while ready < urls.len() {
            screen.run(Vec::new(), &mut |ui| {
                ready = urls
                    .iter()
                    .filter(|u| media::full_texture(ui.ctx(), &state, u).is_some())
                    .count();
            });
            for command in media::after_frame(&screen.ctx, &mut state) {
                if let Command::FetchMedia { url } = command {
                    state.apply(ClientEvent::MediaLoaded {
                        url,
                        bytes: bytes.clone(),
                    });
                }
            }
            assert!(Instant::now() < end, "the pictures never decoded");
            std::thread::sleep(Duration::from_millis(5));
        }
        // The finger that opens it, on the chat: the mode switches once it has lifted.
        screen.run(down(pos2(5.0, 5.0)), &mut |_| {});
        screen.run(up(pos2(5.0, 5.0)), &mut |_| {});
        image_viewer::open(&screen.ctx, items, 1);
        let photos = Self { screen, state };
        photos.idle(2);
        photos
    }

    fn run(&self, events: Vec<Event>) -> egui::FullOutput {
        self.screen.run(events, &mut |ui| {
            image_viewer::show(ui.ctx(), &self.state);
        })
    }

    /// The largest textured rectangle: the picture.
    fn picture(output: &egui::FullOutput) -> Option<Rect> {
        textured(output)
            .into_iter()
            .max_by(|a, b| a.area().total_cmp(&b.area()))
    }

    fn view(&self) -> (usize, f32, Vec2, bool) {
        image_viewer::view(&self.screen.ctx).expect("the viewer is open")
    }

    fn open(&self) -> bool {
        image_viewer::current(&self.screen.ctx).is_some()
    }

    fn idle(&self, frames: usize) -> egui::FullOutput {
        let mut last = self.run(Vec::new());
        for _ in 1..frames {
            last = self.run(Vec::new());
        }
        last
    }

    fn tap(&self, pos: Pos2) {
        self.run(down(pos));
        self.run(up(pos));
    }

    fn drag(&self, from: Pos2, by: Vec2) {
        self.run(down(from));
        for step in 1..=4 {
            #[expect(clippy::cast_precision_loss, reason = "four steps")]
            let at = from + by * (step as f32 / 4.0);
            self.run(moved(at));
        }
        self.run(up(from + by));
        self.idle(2);
    }

    /// Two fingers around `centre`, `from` apart, moving to `to` apart.
    fn pinch(&self, centre: Pos2, from: f32, to: f32) {
        let pair = |gap: f32| (centre - vec2(gap / 2.0, 0.0), centre + vec2(gap / 2.0, 0.0));
        let (a, b) = pair(from);
        self.run(down(a));
        self.run(vec![touch(2, TouchPhase::Start, b)]);
        for step in 1..=4 {
            #[expect(clippy::cast_precision_loss, reason = "four steps")]
            let (a, b) = pair(from + (to - from) * (step as f32 / 4.0));
            let mut events = moved(a);
            events.push(touch(2, TouchPhase::Move, b));
            self.run(events);
        }
        let (a, b) = pair(to);
        self.run(vec![touch(2, TouchPhase::End, b)]);
        self.run(up(a));
        self.idle(2);
    }
}

fn textured(output: &egui::FullOutput) -> Vec<Rect> {
    fn walk(shape: &egui::Shape, out: &mut Vec<Rect>) {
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

/// Every painted text and where its centre is.
fn texts(output: &egui::FullOutput) -> Vec<(String, Pos2)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            egui::Shape::Text(t) => out.push((
                t.galley.text().to_owned(),
                t.pos + t.galley.rect.center().to_vec2(),
            )),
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

fn at(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    texts(output)
        .into_iter()
        .rev()
        .find(|(t, _)| t == want)
        .map(|(_, p)| p)
}

#[test]
fn pictures_fill_the_width_and_the_controls_stay_on_screen() {
    for size in SIZES {
        let photos = Photos::new(size);
        let screen = Rect::from_min_size(Pos2::ZERO, size);
        // A first tap switches to touch and hides the controls, a second brings them back.
        photos.tap(screen.center());
        photos.idle(40);
        photos.tap(screen.center());
        let out = photos.idle(40);
        let picture = Photos::picture(&out).expect("the picture");
        assert!(
            (picture.width() - size.x.min(800.0)).abs() < 1.0 || picture.height() >= size.y - 1.0,
            "{size:?}: {picture:?}"
        );
        for icon in [icons::X, icons::DOWNLOAD_SIMPLE, icons::DOTS_THREE] {
            let pos = at(&out, icon).unwrap_or_else(|| panic!("{size:?}: {icon} is missing"));
            assert!(
                screen.shrink(20.0).contains(pos),
                "{size:?}: {icon} at {pos:?}"
            );
        }
    }
}

#[test]
fn a_narrow_window_moves_footer_buttons_into_the_menu() {
    let photos = Photos::new(vec2(320.0, 568.0));
    photos.tap(pos2(160.0, 284.0));
    photos.idle(40);
    photos.tap(pos2(160.0, 284.0));
    let out = photos.idle(40);
    assert!(
        at(&out, icons::MAGNIFYING_GLASS_MINUS).is_none(),
        "moved out"
    );
    let more = at(&out, icons::DOTS_THREE).expect("more");
    photos.tap(more);
    let out = photos.idle(3);
    let entry = format!(
        "{}  {}",
        icons::MAGNIFYING_GLASS_MINUS,
        crate::i18n::t("viewer.zoom_out")
    );
    let zoom = at(&out, &entry).expect("zoom out is in the menu");
    photos.tap(zoom);
    photos.idle(2);
    assert!(photos.view().1 < 0.9);
}

#[test]
fn a_pinch_zooms_about_the_fingers_and_a_drag_then_pans() {
    for size in SIZES {
        let photos = Photos::new(size);
        let centre = pos2(size.x / 2.0, size.y / 2.0);
        photos.tap(pos2(2.0, size.y / 2.0));
        let before = Photos::picture(&photos.idle(40)).unwrap();
        let fingers = centre + vec2(size.x / 8.0, 0.0);
        photos.pinch(fingers, 60.0, 180.0);
        let (index, zoom, _, _) = photos.view();
        assert_eq!(index, 1, "{size:?}: a pinch is no swipe");
        assert!((zoom - 3.0).abs() < 0.3, "{size:?}: {zoom}");
        // What was under the fingers still is.
        let after = Photos::picture(&photos.idle(2)).unwrap();
        let was = (fingers.x - before.min.x) / before.width();
        let is = (fingers.x - after.min.x) / after.width();
        assert!((was - is).abs() < 0.05, "{size:?}: {was} {is}");
        let pan = photos.view().2;
        photos.drag(centre, vec2(-50.0, 0.0));
        assert!(photos.view().2.x < pan.x, "{size:?}: panned");
        assert_eq!(photos.view().0, 1);
        // Pinching back in settles at the whole picture.
        photos.pinch(centre, 240.0, 30.0);
        assert_eq!(
            (photos.view().1, photos.view().2),
            (1.0, Vec2::ZERO),
            "{size:?}"
        );
    }
}

#[test]
fn swipes_step_through_the_pictures_and_down_closes() {
    for size in SIZES {
        let photos = Photos::new(size);
        let centre = pos2(size.x / 2.0, size.y / 2.0);
        photos.drag(centre, vec2(-120.0, 4.0));
        assert_eq!(photos.view().0, 2, "{size:?}: swiped left");
        photos.drag(centre, vec2(120.0, -4.0));
        photos.drag(centre, vec2(120.0, 0.0));
        assert_eq!(photos.view().0, 0, "{size:?}: swiped right");
        photos.drag(centre, vec2(0.0, -120.0));
        assert!(photos.open(), "{size:?}: up does nothing");
        photos.drag(centre, vec2(3.0, 130.0));
        assert!(!photos.open(), "{size:?}: swiped down");
    }
}

#[test]
fn a_tap_hides_the_controls_and_a_double_tap_zooms() {
    for size in SIZES {
        let photos = Photos::new(size);
        let centre = pos2(size.x / 2.0, size.y / 2.0);
        photos.tap(centre);
        assert!(!photos.view().3, "{size:?}: waits for a second tap");
        let out = photos.idle(40);
        assert!(photos.view().3, "{size:?}: hidden");
        assert!(at(&out, icons::X).is_none());
        photos.tap(centre);
        photos.idle(40);
        assert!(!photos.view().3, "{size:?}: shown again");
        photos.tap(centre);
        photos.tap(centre);
        photos.idle(40);
        let (_, zoom, _, hidden) = photos.view();
        assert!(zoom > 2.0 && !hidden, "{size:?}: {zoom}");
        photos.tap(centre);
        photos.tap(centre);
        photos.idle(40);
        assert_eq!(photos.view().1, 1.0);
    }
}

#[test]
fn a_mouse_drag_still_pans_and_keeps_its_sizes() {
    let photos = Photos::new(vec2(1280.0, 800.0));
    let from = pos2(640.0, 400.0);
    let by = vec2(-200.0, 0.0);
    // A mouse is seen moving before it presses.
    photos.run(vec![Event::PointerMoved(from)]);
    photos.run(vec![Event::PointerMoved(from), button(from, true)]);
    photos.run(vec![Event::PointerMoved(from + by / 2.0)]);
    photos.run(vec![Event::PointerMoved(from + by)]);
    photos.run(vec![button(from + by, false)]);
    let (index, _, pan, _) = photos.view();
    assert_eq!(index, 1);
    assert!((pan - by).length() < 1.0, "{pan:?}");
    assert!(!input_mode::is_touch(&photos.screen.ctx));
}

#[test]
fn a_finger_gets_44_points_and_a_mouse_takes_over_again() {
    let screen = Screen::new(vec2(360.0, 800.0));
    let mut size = 0.0;
    let pos = pos2(10.0, 10.0);
    screen.run(down(pos), &mut |ui| {
        size = input_mode::target(ui.ctx(), 32.0);
    });
    assert_eq!(size, 32.0, "nothing grows under a finger");
    screen.run(up(pos), &mut |ui| {
        size = input_mode::target(ui.ctx(), 32.0);
    });
    screen.run(Vec::new(), &mut |ui| {
        size = input_mode::target(ui.ctx(), 32.0);
    });
    assert_eq!(size, 44.0, "remembered between events");
    screen.run(vec![Event::PointerMoved(pos)], &mut |ui| {
        size = input_mode::target(ui.ctx(), 32.0);
    });
    assert_eq!(size, 32.0);
}

#[test]
fn the_video_controls_fit_every_screen() {
    for size in SIZES {
        for (button, touch) in [(40.0, false), (44.0, true)] {
            let screen = Rect::from_min_size(Pos2::ZERO, size);
            let l = video_viewer::layout_for(screen, button, touch);
            let controls = [l.play, l.seek, l.mute, l.volume, l.fullscreen];
            for (i, a) in controls.iter().enumerate() {
                assert!(screen.contains_rect(*a), "{size:?}: {a:?}");
                for b in &controls[i + 1..] {
                    assert!(!a.intersects(*b), "{size:?}: {a:?} {b:?}");
                }
            }
            assert!(l.seek.width() >= 150.0, "{size:?}: {}", l.seek.width());
            if touch {
                assert!(controls.iter().all(|c| c.height() >= 44.0));
                assert_eq!(l.area, screen);
            }
        }
    }
}

/// A finger on the playing video: taps show and hide the controls, double taps seek and pause,
/// a swipe down closes.
#[test]
fn the_video_answers_to_taps_and_a_swipe_down() {
    const URL: &str = "https://cdn.test/touch.mp4";
    video_viewer::use_output(|| Box::new(zalor_audio::FakeOutput::default()));
    let clip = TempClip::new(&sample_clip(100, 10, 5, false));
    for size in SIZES {
        let screen = Screen::new(size);
        let mut state = signed_in();
        let _ = video_viewer::open(&screen.ctx, &mut state, URL, "clip.mp4");
        // A copy: closing the overlay deletes its file.
        let path = std::env::temp_dir().join(format!("zalor-touch-{}.mp4", std::process::id()));
        std::fs::copy(clip.path(), &path).expect("copy the clip");
        state.apply(ClientEvent::VideoReady {
            url: URL.into(),
            path: path.display().to_string(),
        });
        // The finger that opened it, on the chat: touch mode from the first frame.
        screen.run(down(pos2(5.0, 5.0)), &mut |_| {});
        screen.run(up(pos2(5.0, 5.0)), &mut |_| {});
        let mut run = |events| {
            screen.run(events, &mut |ui| {
                video_viewer::show(ui.ctx(), &mut state);
            })
        };
        let wait = |run: &mut dyn FnMut(Vec<Event>) -> egui::FullOutput| {
            for _ in 0..40 {
                run(Vec::new());
            }
            run(Vec::new())
        };
        // The header is read on a thread of its own.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while video_viewer::with_player(|_| ()).is_none() && std::time::Instant::now() < deadline {
            run(Vec::new());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        run(Vec::new());
        assert_eq!(video_viewer::with_player(|p| p.is_playing()), Some(true));
        let centre = pos2(size.x / 2.0, size.y / 2.0);
        wait(&mut run);
        // One tap hides the controls, the next brings them back.
        run(down(centre));
        run(up(centre));
        let out = wait(&mut run);
        assert!(at(&out, icons::X).is_none(), "{size:?}: hidden");
        run(down(centre));
        run(up(centre));
        let out = wait(&mut run);
        let close = at(&out, icons::X).unwrap_or_else(|| panic!("{size:?}: not shown again"));
        assert!(Rect::from_min_size(Pos2::ZERO, size).contains(close));
        // A double tap in the middle pauses without touching the controls.
        for _ in 0..2 {
            run(down(centre));
            run(up(centre));
        }
        let out = wait(&mut run);
        assert_eq!(
            video_viewer::with_player(|p| p.is_playing()),
            Some(false),
            "{size:?}"
        );
        assert!(at(&out, icons::PLAY).is_some(), "{size:?}");
        // A swipe down closes.
        run(down(centre));
        run(moved(centre + vec2(0.0, 60.0)));
        run(moved(centre + vec2(0.0, 140.0)));
        run(up(centre + vec2(0.0, 140.0)));
        run(Vec::new());
        assert!(!video_viewer::is_open(), "{size:?}: swiped down");
    }
}

fn call(video: bool, phase: CallPhase) -> Call {
    Call {
        call_id: Some(1),
        conv: ConvId::new("u:1"),
        peer: UserId::new("1"),
        peer_name: "Lan".into(),
        outgoing: true,
        video,
        phase,
        connected_at: Some(Timestamp(1_000)),
        muted: false,
        peer_muted: false,
        camera_on: true,
        peer_camera_on: true,
        held: false,
        peer_held: false,
        link: CallLink::default(),
        sharing: false,
        group: None,
    }
}

/// Every button of the connected video call is on the stage or one tap away in its menu.
#[test]
fn every_call_control_is_reachable() {
    // Too short for the whole menu: it scrolls, and never leaves the screen.
    let short = vec2(320.0, 150.0);
    let labels = [
        "Camera off",
        "Mute",
        "Hold",
        "Share screen",
        "Hang up",
        "Chats",
        "Full screen",
    ];
    let call = call(true, CallPhase::Connected);
    let mut state = State::new();
    state.apply(ClientEvent::CallStarted {
        call_id: 1,
        conv: ConvId::new("u:1"),
        peer: UserId::new("1"),
        video: true,
    });
    for size in SIZES.into_iter().chain([short]) {
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            let screen = Screen::new(size);
            let mut view = VideoView::default();
            view.sync(&screen.ctx, Some(&call), &VideoFeed::new());
            let action = Cell::new(None);
            let mut run = |events| {
                screen.run(events, &mut |ui| {
                    if let Some(a) = view.show(ui, &state, &call, Timestamp(5_000)) {
                        action.set(Some(a));
                    }
                })
            };
            let finger = pos2(size.x / 2.0, 10.0);
            run(down(finger));
            run(up(finger));
            run(Vec::new());
            let shown = run(Vec::new());
            let bounds = Rect::from_min_size(Pos2::ZERO, size);
            let inline: Vec<&str> = labels
                .into_iter()
                .filter(|l| at(&shown, l).is_some_and(|p| bounds.contains(p)))
                .collect();
            for label in ["Mute", "Hang up"] {
                assert!(inline.contains(&label), "{size:?}: {inline:?}");
            }
            if inline.len() < labels.len() {
                let more = at(&shown, icons::DOTS_THREE)
                    .unwrap_or_else(|| panic!("{size:?}: no menu for {inline:?}"));
                assert!(bounds.contains(more), "{size:?}: {more:?}");
                run(down(more));
                run(up(more));
                run(Vec::new());
                let menu = run(Vec::new());
                if size == short {
                    // A finger scrolls from the first entry to the last.
                    let first = at(&menu, "Hold").expect("the first entry");
                    assert!(bounds.contains(first), "{size:?}: {first:?}");
                    for _ in 0..3 {
                        run(down(first));
                        for step in 1..=4 {
                            #[expect(clippy::cast_precision_loss, reason = "four steps")]
                            let by = -60.0 * (step as f32 / 4.0);
                            run(moved(first + vec2(0.0, by)));
                        }
                        run(up(first + vec2(0.0, -60.0)));
                        for _ in 0..30 {
                            run(Vec::new());
                        }
                    }
                    let menu = run(Vec::new());
                    let last = at(&menu, "Full screen").expect("scrolled to");
                    assert!(bounds.contains(last), "{size:?}: {last:?}");
                    assert!(at(&menu, "Hold").is_none_or(|p| p.y < first.y));
                    return;
                }
                for label in labels {
                    let pos =
                        at(&menu, label).unwrap_or_else(|| panic!("{size:?}: {label} unreachable"));
                    assert!(bounds.contains(pos), "{size:?}: {label} at {pos:?}");
                }
            }
        });
    }
}

#[test]
fn the_call_bar_and_the_incoming_prompt_fit_every_screen() {
    let state = State::new();
    for size in SIZES {
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            for (phase, video, labels) in [
                (
                    CallPhase::Connected,
                    true,
                    ["Hang up", "Mute", "Hold", "Camera off"].as_slice(),
                ),
                (
                    CallPhase::Incoming,
                    true,
                    ["Decline", "Voice only", "Accept"].as_slice(),
                ),
            ] {
                let call = call(video, phase);
                let screen = Screen::new(size);
                let mut last: Option<CallAction> = None;
                let mut run = |events| {
                    screen.run(events, &mut |ui| {
                        last = call_bar::show(ui, &state, &call, Timestamp(5_000), None)
                            .or(last.take());
                    })
                };
                let finger = pos2(size.x / 2.0, size.y - 2.0);
                run(down(finger));
                run(up(finger));
                run(Vec::new());
                let out = run(Vec::new());
                let bounds = Rect::from_min_size(Pos2::ZERO, size);
                for label in labels {
                    let pos =
                        at(&out, label).unwrap_or_else(|| panic!("{size:?}: {label} is missing"));
                    assert!(
                        bounds.shrink(8.0).contains(pos),
                        "{size:?}: {label} at {pos:?}"
                    );
                }
            }
        });
    }
}

fn cancel(pos: Pos2) -> Vec<Event> {
    vec![touch(1, TouchPhase::Cancel, pos), Event::PointerGone]
}

/// A drag or a pinch the system takes away does nothing, and the next finger works at once.
#[test]
fn a_cancelled_touch_does_not_spoil_the_next_one() {
    for size in SIZES {
        let photos = Photos::new(size);
        let centre = pos2(size.x / 2.0, size.y / 2.0);
        photos.run(down(centre));
        photos.run(moved(centre + vec2(-120.0, 0.0)));
        photos.run(cancel(centre + vec2(-120.0, 0.0)));
        photos.idle(2);
        assert_eq!(photos.view().0, 1, "{size:?}: cancelled");
        photos.drag(centre, vec2(-120.0, 0.0));
        assert_eq!(photos.view().0, 2, "{size:?}: the next swipe");

        photos.run(down(centre));
        photos.run(vec![touch(2, TouchPhase::Start, centre + vec2(40.0, 0.0))]);
        let mut both = cancel(centre);
        both.insert(1, touch(2, TouchPhase::Cancel, centre + vec2(40.0, 0.0)));
        photos.run(both);
        photos.idle(2);
        photos.drag(centre, vec2(-120.0, 0.0));
        assert_eq!(
            photos.view().0,
            0,
            "{size:?}: the swipe after a cancelled pinch"
        );
    }
}

/// Two fingers on a video are no swipe down, whichever lifts first, and no tap.
#[test]
fn a_pinch_on_a_video_neither_closes_nor_hides() {
    video_viewer::use_output(|| Box::new(zalor_audio::FakeOutput::default()));
    let screen = Screen::new(SIZES[1]);
    let mut state = signed_in();
    let _ = video_viewer::open(&screen.ctx, &mut state, "https://cdn.test/p.mp4", "p.mp4");
    let mut run = |events| {
        screen.run(events, &mut |ui| {
            video_viewer::show(ui.ctx(), &mut state);
        })
    };
    let a = pos2(180.0, 300.0);
    let b = pos2(180.0, 500.0);
    for first_up in [1, 2] {
        run(down(a));
        run(vec![touch(2, TouchPhase::Start, b)]);
        for step in [60.0, 120.0] {
            let mut events = moved(a + vec2(0.0, step));
            events.push(touch(2, TouchPhase::Move, b));
            run(events);
        }
        let end = a + vec2(0.0, 120.0);
        if first_up == 1 {
            run(up(end));
            run(vec![touch(2, TouchPhase::End, b)]);
        } else {
            run(vec![touch(2, TouchPhase::End, b)]);
            run(up(end));
        }
        run(Vec::new());
        assert!(video_viewer::is_open(), "finger {first_up} first");
    }
    let _ = video_viewer::close(&screen.ctx, &mut state);
}
