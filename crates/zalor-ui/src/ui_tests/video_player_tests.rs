//! Headless tests of the in-app video player: a click on a video in the log opens the overlay,
//! the download's progress, the player with its controls (pause, seek bar, mute, full screen),
//! keys, closing (the temporary file goes away), a failed download and "open in system player".
//! Sound goes to a `FakeOutput`; no window, no network, no sound card.

use crate::test_support::{click_at, frames, painted};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use egui::{Event, Key, Pos2, vec2};
use zalor_audio::FakeOutput;
use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, Command, ConvId, Conversation,
    ConversationKind, IncomingMessage, MessageBody, MsgId, Timestamp, UserId,
};
use zalor_video::testing::{TempClip, sample_clip};

use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::{icons, video_viewer};

const URL: &str = "https://cdn.test/clip.mp4";

fn last_at(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    painted(output)
        .into_iter()
        .rev()
        .find(|(t, _)| t == want)
        .map(|(_, p)| p)
}

fn painted_containing(output: &egui::FullOutput, part: &str) -> bool {
    painted(output).iter().any(|(t, _)| t.contains(part))
}

/// The player is there (the header is read on a thread of its own) and its picture is drawn.
fn first_picture(output: &egui::FullOutput) -> bool {
    video_viewer::with_player(|_| ()).is_some() && textured(output)
}

fn textured(output: &egui::FullOutput) -> bool {
    fn walk(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Mesh(m) => m.texture_id != egui::TextureId::default(),
            egui::Shape::Rect(r) => r.fill_texture_id() != egui::TextureId::default(),
            egui::Shape::Vec(v) => v.iter().any(walk),
            _ => false,
        }
    }
    output.shapes.iter().any(|s| walk(&s.shape))
}

fn key(bench: &mut Bench, key: Key) -> egui::FullOutput {
    let event = |pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![event(true)]);
    bench.run(vec![event(false)]);
    frames(bench, 2)
}

/// Runs frames until `done` holds for the output (the decode thread needs real time).
fn until(
    bench: &mut Bench,
    what: &str,
    done: impl Fn(&egui::FullOutput) -> bool,
) -> egui::FullOutput {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let out = frames(bench, 1);
        if done(&out) {
            return out;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn setup() -> (Bench, mpsc::Receiver<Command>, FakeOutput) {
    let out = FakeOutput::default();
    let device = out.clone();
    video_viewer::use_output(move || Box::new(device.clone()));
    let (tx, commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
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
        core.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("u:lan"),
            message: IncomingMessage {
                server_id: MsgId::new("v1"),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(1_700_000_000_000),
                body: MessageBody::Attachment(Attachment {
                    kind: AttachmentKind::Video {
                        width: 64,
                        height: 48,
                    },
                    name: "clip.mp4".into(),
                    url: Some(URL.into()),
                    duration_ms: 500,
                    ..Attachment::default()
                }),
                reactions: zalor_model::Reactions::default(),
            },
        });
    }
    let mut bench = Bench::new(model, vec2(1000.0, 700.0));
    frames(&mut bench, 3);
    commands.try_iter().for_each(drop);
    (bench, commands, out)
}

fn fetches(commands: &mpsc::Receiver<Command>) -> Vec<Command> {
    commands
        .try_iter()
        .filter(|c| matches!(c, Command::FetchVideo { .. } | Command::OpenFile { .. }))
        .collect()
}

fn apply(bench: &Bench, event: ClientEvent) {
    bench.app.model().lock().apply(event);
}

/// Opens the overlay by clicking the video's play button in the log.
fn open_by_click(bench: &mut Bench) {
    let out = frames(bench, 1);
    let play = last_at(&out, icons::PLAY).expect("the video's play button");
    click_at(bench, play);
    assert!(video_viewer::is_open(), "the click did not open the player");
}

#[test]
#[expect(clippy::too_many_lines, reason = "one walk through the whole player")]
fn a_click_opens_the_player_which_downloads_then_plays_with_controls() {
    let (mut bench, commands, out) = setup();
    open_by_click(&mut bench);
    assert_eq!(
        fetches(&commands),
        vec![Command::FetchVideo { url: URL.into() }]
    );
    // Downloading: the text, then the progress.
    let shown = frames(&mut bench, 2);
    assert!(
        painted_containing(&shown, "Downloading video"),
        "{:?}",
        painted(&shown)
    );
    apply(
        &bench,
        ClientEvent::VideoProgress {
            url: URL.into(),
            done: 5_000,
            total: Some(20_000),
        },
    );
    let shown = frames(&mut bench, 2);
    assert!(painted_containing(&shown, "4 KB of 19 KB") || painted_containing(&shown, " of "));
    assert!(video_viewer::with_player(|_| ()).is_none(), "no player yet");

    // The file arrives: the player opens, plays and shows the picture.
    let clip = TempClip::new(&sample_clip(10, 20, 5, true));
    let path = clip.path().display().to_string();
    apply(
        &bench,
        ClientEvent::VideoReady {
            url: URL.into(),
            path: path.clone(),
        },
    );
    let shown = until(&mut bench, "the first picture", first_picture);
    assert!(
        last_at(&shown, icons::PAUSE).is_some(),
        "controls: pause shown while playing"
    );
    assert!(painted_containing(&shown, " / "), "time label");
    assert!(last_at(&shown, icons::SPEAKER_HIGH).is_some());
    assert!(last_at(&shown, icons::ARROWS_OUT_SIMPLE).is_some());
    assert!(!painted_containing(&shown, "No sound"));
    assert_eq!(out.opens(), 1, "the sound card opened");

    // Pause with the button; play with Space.
    let pause = last_at(&shown, icons::PAUSE).unwrap();
    let after = click_at(&mut bench, pause);
    assert_eq!(video_viewer::with_player(|p| p.is_playing()), Some(false));
    assert!(last_at(&after, icons::PLAY).is_some());
    key(&mut bench, Key::Space);
    // (it plays on to the end of a 0.5 s clip quickly: only the flag matters here)
    assert!(video_viewer::with_player(|p| p.is_playing() || p.ended()).unwrap());

    // The seek bar: a click in the middle seeks there.
    let lay = video_viewer::layout(egui::Rect::from_min_size(Pos2::ZERO, bench.size));
    video_viewer::with_player(|p| {
        p.pause();
        p.seek_ms(0);
    });
    frames(&mut bench, 3);
    click_at(&mut bench, lay.seek.center());
    let end = Instant::now() + Duration::from_secs(60);
    while video_viewer::with_player(|p| p.position_ms()).unwrap() < 200 && Instant::now() < end {
        frames(&mut bench, 1);
        std::thread::sleep(Duration::from_millis(10));
    }
    let pos = video_viewer::with_player(|p| p.position_ms()).unwrap();
    assert!((200..=350).contains(&pos), "sought to {pos} ms");

    // Mute with M, volume with the arrows; full screen with F.
    assert_eq!(video_viewer::with_player(|p| p.volume()), Some(1.0));
    key(&mut bench, Key::M);
    assert_eq!(video_viewer::with_player(|p| p.volume()), Some(0.0));
    key(&mut bench, Key::M);
    assert_eq!(video_viewer::with_player(|p| p.volume()), Some(1.0));
    key(&mut bench, Key::ArrowDown);
    let v = video_viewer::with_player(|p| p.volume()).unwrap();
    assert!((v - 0.9).abs() < 0.01, "{v}");
    bench.run(vec![Event::Key {
        key: Key::F,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    bench.run(Vec::new());
    // Escape leaves full screen first, then closes, and the temp file is deleted.
    let escape = |bench: &mut Bench| {
        let (o, _) = bench.run(vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        o
    };
    let o = escape(&mut bench);
    let fullscreen_cmds: Vec<bool> = o
        .viewport_output
        .values()
        .flat_map(|v| v.commands.iter())
        .filter_map(|c| match c {
            egui::ViewportCommand::Fullscreen(b) => Some(*b),
            _ => None,
        })
        .collect();
    assert_eq!(fullscreen_cmds, vec![false], "leaves full screen first");
    assert!(video_viewer::is_open());
    escape(&mut bench);
    assert!(!video_viewer::is_open());
    assert!(
        !clip.path().exists(),
        "the temporary file is deleted on close"
    );
    assert_eq!(
        bench.app.model().lock().state().video(URL),
        None,
        "the model forgot it"
    );
}

#[test]
fn a_failed_download_offers_retry_and_the_system_player() {
    let (mut bench, commands, _out) = setup();
    open_by_click(&mut bench);
    fetches(&commands);
    apply(
        &bench,
        ClientEvent::VideoFailed {
            url: URL.into(),
            reason: "too large".into(),
        },
    );
    let shown = frames(&mut bench, 2);
    assert!(
        painted_containing(&shown, "cannot be played here: too large"),
        "{:?}",
        painted(&shown)
    );
    // Retry asks for the download again.
    let retry = last_at(&shown, "Try again").expect("a retry button");
    click_at(&mut bench, retry);
    assert_eq!(
        fetches(&commands),
        vec![Command::FetchVideo { url: URL.into() }]
    );
    apply(
        &bench,
        ClientEvent::VideoFailed {
            url: URL.into(),
            reason: "HTTP 500".into(),
        },
    );
    let shown = frames(&mut bench, 2);
    // "Open in system player" (the top-right icon) falls back to the old behaviour.
    let external = last_at(&shown, icons::ARROW_SQUARE_OUT).expect("the system player button");
    click_at(&mut bench, external);
    assert_eq!(
        fetches(&commands),
        vec![Command::OpenFile {
            url: URL.into(),
            name: "clip.mp4".into()
        }]
    );
    // The close button.
    let shown = frames(&mut bench, 1);
    let close = last_at(&shown, icons::X).expect("the close button");
    click_at(&mut bench, close);
    assert!(!video_viewer::is_open());
}

#[test]
fn a_video_that_cannot_be_opened_says_so() {
    let (mut bench, commands, _out) = setup();
    open_by_click(&mut bench);
    fetches(&commands);
    let junk = TempClip::new(b"this is not an mp4 file, only text, but long enough");
    apply(
        &bench,
        ClientEvent::VideoReady {
            url: URL.into(),
            path: junk.path().display().to_string(),
        },
    );
    // The file is read on a thread: a busy machine needs more than a few frames.
    until(&mut bench, "the reason", |out| {
        painted_containing(out, "cannot be played here")
    });
    assert!(video_viewer::with_player(|_| ()).is_none());
    key(&mut bench, Key::Escape);
    assert!(!video_viewer::is_open());
}

#[test]
fn the_player_changes_speed_and_goes_to_a_corner_and_back() {
    let (mut bench, _commands, _out) = setup();
    open_by_click(&mut bench);
    let clip = TempClip::new(&sample_clip(10, 20, 5, true));
    apply(
        &bench,
        ClientEvent::VideoReady {
            url: URL.into(),
            path: clip.path().display().to_string(),
        },
    );
    let shown = until(&mut bench, "the first picture", first_picture);
    let speed = last_at(&shown, "1×").expect("the speed button");
    let shown = click_at(&mut bench, speed);
    assert_eq!(video_viewer::with_player(|p| p.speed()), Some(1.5));
    assert!(last_at(&shown, "1.5×").is_some());

    key(&mut bench, Key::P);
    let shown = frames(&mut bench, 2);
    assert!(video_viewer::is_mini() && !video_viewer::is_open());
    assert!(video_viewer::with_player(|_| ()).is_some(), "still playing");
    // The app behind has its keys back: Escape does not close the corner window.
    key(&mut bench, Key::Escape);
    assert!(video_viewer::is_mini());
    let restore = last_at(&shown, icons::ARROWS_OUT_SIMPLE).expect("restore");
    click_at(&mut bench, restore);
    assert!(video_viewer::is_open());
}

#[test]
fn a_chat_hidden_meanwhile_takes_its_corner_video_with_it() {
    let (mut bench, _commands, _out) = setup();
    open_by_click(&mut bench);
    let clip = TempClip::new(&sample_clip(10, 20, 5, true));
    apply(
        &bench,
        ClientEvent::VideoReady {
            url: URL.into(),
            path: clip.path().display().to_string(),
        },
    );
    until(&mut bench, "the first picture", first_picture);
    key(&mut bench, Key::P);
    frames(&mut bench, 2);
    assert!(video_viewer::is_mini());
    let hide = bench
        .app
        .model()
        .lock()
        .state_mut()
        .hide_conversation(&ConvId::new("u:lan"), true);
    assert!(hide.is_some());
    frames(&mut bench, 2);
    assert!(!video_viewer::is_mini() && video_viewer::with_player(|_| ()).is_none());
}

fn connect_call(bench: &Bench) {
    apply(
        bench,
        ClientEvent::CallStarted {
            call_id: 5,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            video: false,
        },
    );
    apply(
        bench,
        ClientEvent::CallPhase {
            call_id: 5,
            phase: zalor_model::CallPhase::Connected,
            at: Timestamp(1_700_000_000_000),
        },
    );
}

/// The call pauses what plays when it connects. A video still downloading then must not start
/// playing, with sound, in the middle of the call.
#[test]
fn a_video_that_arrives_during_a_call_does_not_start_playing() {
    let (mut bench, _commands, _out) = setup();
    open_by_click(&mut bench);
    connect_call(&bench);
    frames(&mut bench, 3);
    let clip = TempClip::new(&sample_clip(10, 100, 5, true));
    apply(
        &bench,
        ClientEvent::VideoReady {
            url: URL.into(),
            path: clip.path().display().to_string(),
        },
    );
    until(&mut bench, "the player", |_| {
        video_viewer::with_player(|_| ()).is_some()
    });
    assert_eq!(video_viewer::with_player(|p| p.is_playing()), Some(false));
}

/// Plays the clip in the main window and returns the file it plays from.
fn playing_clip(bench: &mut Bench) -> TempClip {
    open_by_click(bench);
    let clip = TempClip::new(&sample_clip(10, 20, 5, true));
    apply(
        bench,
        ClientEvent::VideoReady {
            url: URL.into(),
            path: clip.path().display().to_string(),
        },
    );
    until(bench, "the first picture", first_picture);
    clip
}

#[test]
fn a_video_stops_when_its_message_is_recalled_or_deleted() {
    let gone: [fn() -> ClientEvent; 2] = [
        || ClientEvent::MessageRecalled {
            conv: ConvId::new("u:lan"),
            msg: MsgId::new("v1"),
        },
        || ClientEvent::MessageDeleted {
            conv: ConvId::new("u:lan"),
            msg: MsgId::new("v1"),
        },
    ];
    for event in gone {
        let (mut bench, _commands, _out) = setup();
        let _clip = playing_clip(&mut bench);
        apply(&bench, event());
        frames(&mut bench, 2);
        assert!(!video_viewer::of(&ConvId::new("u:lan")));
        assert!(!video_viewer::is_open());
    }
}

#[test]
fn a_video_whose_player_was_given_up_goes_on_from_its_place() {
    let (mut bench, _commands, _out) = setup();
    let clip = playing_clip(&mut bench);
    video_viewer::with_player(|p| {
        p.pause();
        p.seek_ms(250);
    });
    frames(&mut bench, 2);
    video_viewer::release_from(&ConvId::new("u:lan"));
    assert!(
        video_viewer::with_player(|_| ()).is_none(),
        "the player stayed"
    );
    assert!(clip.path().exists(), "the file went");
    until(&mut bench, "the picture again", first_picture);
    let (at, playing) =
        video_viewer::with_player(|p| (p.position_ms(), p.is_playing())).expect("a player");
    assert!(!playing, "it started to sound by itself");
    assert!((200..=300).contains(&at), "at {at}");
}

mod floating {
    use std::rc::Rc;
    use std::sync::Mutex;

    use zalor_model::{ListEvent, VanishEvent};

    use super::*;
    use crate::video_viewer::float::{VideoButton, VideoHost, VideoShown, test_host};

    #[derive(Default)]
    struct Phone(Mutex<Vec<VideoShown>>);

    struct Told(std::sync::Arc<Phone>);

    impl VideoHost for Told {
        fn show(&self, video: &VideoShown) {
            self.0.0.lock().unwrap().push(*video);
        }
        fn enter(&self) {}
        fn keeps(&self) -> bool {
            true
        }
        fn set_keeps(&self, _on: bool) {}
    }

    impl Phone {
        fn now(&self) -> VideoShown {
            self.0.lock().unwrap().last().copied().unwrap_or_default()
        }
    }

    /// The buttons' queue and the sound to stop are the process's: one of these at a time.
    static ONE: Mutex<()> = Mutex::new(());

    fn alone() -> std::sync::MutexGuard<'static, ()> {
        ONE.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A playing video, with the phone listening.
    fn playing() -> (Bench, std::sync::Arc<Phone>, FakeOutput, TempClip) {
        let (mut bench, _commands, out) = setup();
        let phone = std::sync::Arc::new(Phone::default());
        test_host::use_host(Rc::new(Told(phone.clone())));
        apply(&bench, ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        open_by_click(&mut bench);
        let clip = TempClip::new(&sample_clip(600, 20, 20, true));
        apply(
            &bench,
            ClientEvent::VideoReady {
                url: URL.into(),
                path: clip.path().display().to_string(),
            },
        );
        until(&mut bench, "the first picture", first_picture);
        frames(&mut bench, 2);
        (bench, phone, out, clip)
    }

    #[test]
    fn a_hidden_recalled_or_disappearing_video_does_not_float() {
        let _alone = alone();
        let conv = ConvId::new("u:lan");
        let msg = MsgId::new("v1");
        let events = [
            ClientEvent::List(ListEvent::HiddenSet(vec![conv.clone()])),
            ClientEvent::MessageRecalled {
                conv: conv.clone(),
                msg: msg.clone(),
            },
            ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(msg, 60_000_000_000)])),
        ];
        for event in events {
            let (mut bench, phone, _out, _clip) = playing();
            let told = phone.now();
            let float = told.float.expect("it may float");
            assert!(float.playing && told.sounding);
            assert!(float.width > 0 && float.height > 0);
            assert!(float.source[2] > float.source[0] && float.source[3] > float.source[1]);
            apply(&bench, event);
            frames(&mut bench, 2);
            assert_eq!(phone.now().float, None);
            // The player is the thread's: it is closed before the next one is opened.
            key(&mut bench, Key::Escape);
        }
    }

    #[test]
    fn a_call_keeps_the_small_window() {
        let _alone = alone();
        let (mut bench, phone, _out, _clip) = playing();
        apply(
            &bench,
            ClientEvent::CallIncoming {
                call_id: 9,
                conv: ConvId::new("u:lan"),
                peer: UserId::new("lan"),
                peer_name: "Lan".into(),
                video: false,
            },
        );
        frames(&mut bench, 2);
        let told = phone.now();
        assert_eq!(told.float, None, "a video never floats beside a call");
        assert!(!told.sounding);
    }

    #[test]
    fn the_small_windows_buttons_and_leaving_work_the_player() {
        let _alone = alone();
        let (mut bench, phone, out, _clip) = playing();
        crate::video_viewer::float::video_button(VideoButton::PlayPause);
        frames(&mut bench, 2);
        assert_eq!(video_viewer::with_player(|p| p.is_playing()), Some(false));
        let told = phone.now();
        assert!(!told.sounding && !told.float.expect("still there").playing);
        crate::video_viewer::float::video_button(VideoButton::PlayPause);
        frames(&mut bench, 2);
        assert_eq!(video_viewer::with_player(|p| p.is_playing()), Some(true));
        // Out of sight: the sound stops before any frame.
        let sound = video_viewer::with_player(|p| p.sound()).flatten().unwrap();
        crate::video_viewer::float::video_hidden();
        assert!(!sound.is_playing());
        frames(&mut bench, 2);
        assert_eq!(video_viewer::with_player(|p| p.is_playing()), Some(false));
        drop(out);
    }
}
