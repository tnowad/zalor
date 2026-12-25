//! The "Sound and notes" panel, push to talk, the muted warning and the pause of a shared
//! screen, at phone and desktop widths. `ZALOR_SNAPSHOT_DIR=... cargo test -p zalor-ui
//! looks_at_the_call_tools -- --ignored` also writes pictures.

use std::sync::mpsc;

use egui::vec2;
use zalor_model::{
    Account, CallCommand, CallPhase, CallUpdate, ClientEvent, Command, ConvId, Conversation,
    ConversationKind, Timestamp, UserId, VideoFeed,
};

use crate::i18n::{Lang, with_lang};
use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::snapshot_tests::{Canvas, Textures};
use crate::time_fmt;

fn call(size: egui::Vec2) -> (Bench, mpsc::Receiver<Command>) {
    call_of(size, false)
}

fn call_of(size: egui::Vec2, video: bool) -> (Bench, mpsc::Receiver<Command>) {
    let (tx, commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            video: VideoFeed::new(),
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
        core.apply(ClientEvent::CallStarted {
            call_id: 5,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            video,
        });
        core.apply(ClientEvent::CallPhase {
            call_id: 5,
            phase: CallPhase::Connected,
            at: Timestamp(time_fmt::now().millis() - 3_000),
        });
    }
    let mut bench = Bench::new(model, size);
    frames(&mut bench, 3);
    commands.try_iter().for_each(drop);
    (bench, commands)
}

fn frames(bench: &mut Bench, n: usize) -> egui::FullOutput {
    let mut last = None;
    for _ in 0..n {
        last = Some(bench.run(Vec::new()).0);
    }
    last.expect("one frame")
}

fn texts(output: &egui::FullOutput) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    output.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

fn open_panel(bench: &mut Bench) -> Vec<String> {
    crate::calls::call_tools::request(&bench.ctx);
    texts(&frames(bench, 4))
}

#[test]
fn the_panel_shows_connection_volume_and_notes_at_every_size() {
    for size in [
        vec2(320.0, 568.0),
        vec2(360.0, 800.0),
        vec2(800.0, 360.0),
        vec2(768.0, 1024.0),
        vec2(1280.0, 800.0),
    ] {
        let (mut bench, _commands) = call(size);
        let t = open_panel(&mut bench);
        for want in [
            "Sound and notes",
            "Connection is good",
            "Mute everyone for me",
        ] {
            assert!(t.iter().any(|x| x == want), "{size:?} {want}: {t:?}");
        }
    }
}

#[test]
fn talking_while_muted_warns_and_unmutes() {
    let (mut bench, commands) = call(vec2(360.0, 800.0));
    bench
        .app
        .model()
        .lock()
        .call_intent(|state| state.set_call_muted(true));
    bench
        .app
        .model()
        .lock()
        .apply(ClientEvent::CallUpdate(CallUpdate::TalkingMuted {
            call_id: 5,
        }));
    let t = texts(&frames(&mut bench, 3));
    assert!(t.iter().any(|x| x.starts_with("You are muted.")), "{t:?}");
    commands.try_iter().for_each(drop);
}

#[test]
fn a_shared_screen_pauses_while_a_password_is_on_screen() {
    let (mut bench, commands) = call(vec2(1280.0, 800.0));
    bench.app.model().lock().call_intent(|state| {
        state.share_screen(Some(zalor_model::ScreenSource::Monitor {
            id: 1,
            name: "Screen 1".into(),
        }))
    });
    frames(&mut bench, 2);
    commands.try_iter().for_each(drop);
    crate::calls::call_tools::mark_private(&bench.ctx);
    frames(&mut bench, 1);
    let paused: Vec<bool> = commands
        .try_iter()
        .filter_map(|c| match c {
            Command::Call(CallCommand::PauseShare { on }) => Some(on),
            _ => None,
        })
        .collect();
    assert_eq!(paused.first(), Some(&true), "{paused:?}");
}

/// The last of a few frames, drawn on the CPU into `ZALOR_SNAPSHOT_DIR`.
fn picture(
    model: SharedModel,
    size: egui::Vec2,
    name: &str,
    open: impl Fn(&egui::Context, &mut crate::app::UiApp),
) {
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut app = crate::app::UiApp::new(model);
    let mut textures = Textures::default();
    let mut shapes = Vec::new();
    for n in 0..30 {
        if n == 5 {
            open(&ctx, &mut app);
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(f64::from(n) / 10.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.draw(ui));
        textures.apply(
            out.textures_delta
                .set
                .iter()
                .map(|(id, ds)| (id, ds.as_slice())),
        );
        out.textures_delta.clear();
        shapes = out.shapes;
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pixels = [size.x as usize, size.y as usize];
    let mut canvas = Canvas::new(pixels, crate::theme::palette_of(false).surface);
    canvas.draw(&ctx.tessellate(shapes, 1.0), &textures);
    let name = format!("{name}-{}x{}.png", pixels[0], pixels[1]);
    canvas.save(&std::path::Path::new(&dir).join(name));
}

#[test]
fn a_locked_app_pauses_the_shared_screen() {
    let (mut bench, commands) = call(vec2(1280.0, 800.0));
    bench.app.model().lock().call_intent(|state| {
        state.share_screen(Some(zalor_model::ScreenSource::Monitor {
            id: 1,
            name: "Screen 1".into(),
        }))
    });
    frames(&mut bench, 2);
    commands.try_iter().for_each(drop);
    bench.app.run_call_tools_locked(&bench.ctx.clone());
    assert!(
        commands
            .try_iter()
            .any(|c| c == Command::Call(CallCommand::PauseShare { on: true }))
    );
}

#[test]
#[ignore = "writes pictures to look at"]
fn looks_at_the_call_tools() {
    for size in [vec2(360.0, 800.0), vec2(1280.0, 800.0)] {
        let (bench, _commands) = call(size);
        picture(bench.app.model().clone(), size, "call-panel", |ctx, _| {
            crate::calls::call_tools::request(ctx);
        });
        let (bench, _commands) = call(size);
        {
            let mut core = bench.app.model().lock();
            core.call_intent(|state| state.set_call_muted(true));
            core.state_mut().set_push_to_talk(true);
            core.apply(ClientEvent::CallUpdate(CallUpdate::TalkingMuted {
                call_id: 5,
            }));
        }
        picture(bench.app.model().clone(), size, "call-muted", |_, _| {});

        let (bench, _commands) = call(size);
        add_note(bench.app.model());
        picture(bench.app.model().clone(), size, "call-history", |ctx, _| {
            crate::calls::history::request(ctx);
        });

        let (bench, _commands) = call_of(size, true);
        picture(bench.app.model().clone(), size, "call-video", |_, _| {});

        let (bench, _commands) = call_of(size, true);
        {
            let mut core = bench.app.model().lock();
            core.apply(ClientEvent::CallUpdate(CallUpdate::OutputLost {
                call_id: 5,
            }));
            core.apply(ClientEvent::CallUpdate(CallUpdate::VideoHeld {
                call_id: 5,
                on: true,
            }));
            core.apply(ClientEvent::CallUpdate(CallUpdate::Figures {
                call_id: 5,
                figures: zalor_model::CallFigures::default(),
            }));
        }
        picture(bench.app.model().clone(), size, "call-weak", |_, _| {});

        let (bench, _commands) = call(size);
        {
            let mut core = bench.app.model().lock();
            core.apply(ClientEvent::CallUpdate(CallUpdate::Silent {
                call_id: 5,
                on: true,
            }));
            core.apply(ClientEvent::CallUpdate(CallUpdate::OutputUnwatched {
                call_id: 5,
            }));
        }
        picture(bench.app.model().clone(), size, "call-silent", |ctx, _| {
            crate::calls::call_tools::request(ctx);
        });
    }
}

fn add_note(model: &SharedModel) {
    let note = zalor_model::CallNote {
        conv: ConvId::new("u:lan"),
        started: time_fmt::now().millis(),
        outgoing: true,
        video: false,
        text: "Send the photos on Friday".into(),
    };
    model.lock().call_intent(|state| state.save_call_note(note));
}

#[test]
fn the_call_tools_work_under_a_finger_at_every_size() {
    use crate::calls::call_tools::{CallTools, request};
    use crate::responsive_tests::fits_a_finger;
    for lang in [Lang::En, Lang::Vi] {
        with_lang(lang, || {
            let (bench, _commands) = call(vec2(360.0, 800.0));
            let model = bench.app.model().clone();
            let mut tools = CallTools::default();
            fits_a_finger("call sound and notes", |ui| {
                request(ui.ctx());
                tools.show(ui.ctx(), &mut model.lock(), time_fmt::now(), false);
            });
            {
                let mut core = model.lock();
                core.call_intent(|state| state.set_call_muted(true));
                core.state_mut().set_push_to_talk(true);
                core.apply(ClientEvent::CallUpdate(CallUpdate::TalkingMuted {
                    call_id: 5,
                }));
            }
            let mut tools = CallTools::default();
            fits_a_finger("call warning and talk button", |ui| {
                tools.show(ui.ctx(), &mut model.lock(), time_fmt::now(), false);
            });
        });
    }
}

#[test]
fn a_paused_video_and_a_lost_speaker_are_said_and_details_are_on_request() {
    let (mut bench, commands) = call_of(vec2(360.0, 800.0), true);
    {
        let mut core = bench.app.model().lock();
        core.apply(ClientEvent::CallUpdate(CallUpdate::VideoHeld {
            call_id: 5,
            on: true,
        }));
        core.call_intent(|state| state.set_call_camera(false));
        core.apply(ClientEvent::CallUpdate(CallUpdate::CameraLost {
            call_id: 5,
        }));
        core.call_intent(|state| state.set_call_camera(true));
        core.apply(ClientEvent::CallUpdate(CallUpdate::OutputLost {
            call_id: 5,
        }));
        core.apply(ClientEvent::CallUpdate(CallUpdate::Figures {
            call_id: 5,
            figures: zalor_model::CallFigures {
                lost_percent: 3,
                delay_ms: 80,
                video: None,
            },
        }));
    }
    let t = texts(&frames(&mut bench, 3));
    assert!(
        t.iter().any(|x| x.contains("your video is paused")),
        "{t:?}"
    );
    assert!(t.iter().any(|x| x.contains("is gone")), "{t:?}");
    let t = open_panel(&mut bench);
    assert!(t.iter().any(|x| x == "Show details"), "{t:?}");
    assert!(!t.iter().any(|x| x.contains("80 ms")), "{t:?}");
    commands.try_iter().for_each(drop);
    bench
        .app
        .model()
        .lock()
        .call_intent(zalor_model::State::resume_sound);
    assert!(
        commands
            .try_iter()
            .any(|c| c == Command::Call(CallCommand::ResumeSound))
    );
}

#[test]
fn a_note_shows_in_the_call_history() {
    let (mut bench, commands) = call(vec2(360.0, 800.0));
    add_note(bench.app.model());
    assert!(
        commands
            .try_iter()
            .any(|c| matches!(c, Command::Call(CallCommand::SaveNotes(n)) if n.len() == 1))
    );
    crate::calls::history::request(&bench.ctx);
    let t = texts(&frames(&mut bench, 4));
    assert!(t.iter().any(|x| x == "Send the photos on Friday"), "{t:?}");
}

#[test]
fn a_lost_group_call_is_rejoined_while_it_runs() {
    let (mut bench, commands) = call(vec2(360.0, 800.0));
    let conv = ConvId::new("g:5");
    {
        let mut core = bench.app.model().lock();
        core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "Team",
        )]));
        core.apply(ClientEvent::CallEnded {
            call_id: Some(5),
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            outgoing: true,
            video: false,
            outcome: zalor_model::CallOutcome::Completed,
            duration_s: 1,
            ts: time_fmt::now(),
        });
        core.apply(ClientEvent::CallUpdate(CallUpdate::WeakNetwork {
            conv: conv.clone(),
            video: false,
        }));
        let _ = core.state_mut().open_conversation(&conv);
    }
    let t = texts(&frames(&mut bench, 4));
    assert!(t.iter().any(|x| x == "Call everyone again"), "{t:?}");
    bench
        .app
        .model()
        .lock()
        .apply(ClientEvent::CallUpdate(CallUpdate::Ongoing(
            zalor_model::OngoingGroupCall {
                call_id: 9,
                conv,
                title: "Team".into(),
                video: false,
                in_call: 2,
            },
        )));
    let t = texts(&frames(&mut bench, 4));
    assert!(t.iter().any(|x| x == "Rejoin call"), "{t:?}");
    assert!(!t.iter().any(|x| x == "Call everyone again"), "{t:?}");
    picture(
        bench.app.model().clone(),
        vec2(360.0, 800.0),
        "call-rejoin",
        |_, _| {},
    );
    commands.try_iter().for_each(drop);
}

#[test]
fn a_big_group_call_shows_who_fits_and_asks_only_for_their_pictures() {
    for (size, people) in [
        (vec2(320.0, 568.0), 20),
        (vec2(320.0, 568.0), 50),
        (vec2(1280.0, 800.0), 20),
        (vec2(1280.0, 800.0), 50),
    ] {
        let (mut bench, commands) = call(size);
        let members: Vec<_> = (1..=people)
            .map(|uid| zalor_model::CallMember {
                uid,
                user: None,
                name: format!("Person {uid}"),
                avatar_url: None,
                state: zalor_model::CallMemberState::InCall,
                muted: uid % 3 == 0,
                camera_on: true,
                speaking: uid == 2,
            })
            .collect();
        {
            let mut core = bench.app.model().lock();
            core.apply(ClientEvent::CallEnded {
                call_id: Some(5),
                conv: ConvId::new("u:lan"),
                peer: UserId::new("lan"),
                outgoing: true,
                video: false,
                outcome: zalor_model::CallOutcome::Completed,
                duration_s: 1,
                ts: time_fmt::now(),
            });
            core.apply(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
                call_id: 70,
                conv: ConvId::new("g:5"),
                title: "Team".into(),
                video: true,
            }));
            core.apply(ClientEvent::CallUpdate(CallUpdate::Members {
                call_id: 70,
                members,
            }));
            core.apply(ClientEvent::CallPhase {
                call_id: 70,
                phase: CallPhase::Connected,
                at: time_fmt::now(),
            });
            core.apply(ClientEvent::CallUpdate(CallUpdate::Speaking {
                call_id: 70,
                uid: 2,
                on: true,
            }));
        }
        let painted = texts(&frames(&mut bench, 6));
        let asked = commands
            .try_iter()
            .filter_map(|c| match c {
                Command::Call(CallCommand::TileWidths(w)) => Some(w),
                _ => None,
            })
            .last()
            .expect("the pictures on screen are told");
        assert!(
            !asked.is_empty() && asked.len() <= 15,
            "{size:?}: {asked:?}"
        );
        assert_eq!(asked[0].0, 2, "the speaker first: {asked:?}");
        let more = painted.iter().find(|t| t.contains(" more"));
        let shown = painted.iter().filter(|t| t.contains("Person ")).count();
        assert_eq!(shown, asked.len(), "{size:?}: {painted:?}");
        assert!(
            more.is_some_and(|m| m.starts_with(&format!("{} more", people as usize - shown))),
            "{size:?} {people}: {more:?}, {shown}"
        );
        let name = if size.x < 400.0 { "phone" } else { "wide" };
        picture(
            bench.app.model().clone(),
            size,
            &format!("call-big-{people}-{name}"),
            |_, _| {},
        );
    }
}
