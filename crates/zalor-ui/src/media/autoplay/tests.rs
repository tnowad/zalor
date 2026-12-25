use std::sync::mpsc;

use egui::Context;
use zalor_model::storage::FilePrefs;
use zalor_model::{Account, ClientEvent, UserId};
use zalor_video::testing::{TempClip, sample_clip};

use super::player::sweep;
use super::{MAX_FETCH, WANTED, Wanted, counts};
use crate::model::{ModelOptions, SharedModel};

fn model() -> (SharedModel, mpsc::Receiver<zalor_model::Command>) {
    let (tx, rx) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    model.lock().apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        avatar_url: None,
        phone: None,
    }));
    (model, rx)
}

fn want(_: &Context, url: &str, size: u64) {
    let url = url.to_owned();
    WANTED.with(|w| w.borrow_mut().push(Wanted { url, size }));
}

/// The download settings with videos fetched by themselves.
fn videos_too() -> FilePrefs {
    FilePrefs {
        auto_download_videos: true,
        ..FilePrefs::default()
    }
}

/// Frames with `urls` on screen until each has its decoder (their headers are read on threads).
fn play(
    ctx: &Context,
    state: &mut zalor_model::State,
    urls: &[&str],
    downloads: Option<&FilePrefs>,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        for url in urls {
            want(ctx, url, 1000);
        }
        assert!(sweep(ctx, state, downloads).is_empty());
        if counts().0 == urls.len() || std::time::Instant::now() > deadline {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn switch(ctx: &Context, on: bool) {
    let prefs = crate::chat_prefs::ChatPrefs {
        autoplay_videos: on,
        ..Default::default()
    };
    crate::chat_prefs::set(ctx, prefs);
}

#[test]
fn only_two_small_videos_on_screen_are_fetched_and_played() {
    let ctx = Context::default();
    let (model, _rx) = model();
    let mut core = model.lock();
    let state = core.state_mut();
    let urls = ["u/a", "u/b", "u/c"];
    let shown = |ctx: &Context| {
        for url in urls {
            want(ctx, url, 1000);
        }
        want(ctx, "u/big", MAX_FETCH + 1);
        want(ctx, "u/unknown", 0);
    };
    // Off: nothing is fetched.
    shown(&ctx);
    assert!(sweep(&ctx, state, Some(&videos_too())).is_empty());

    switch(&ctx, true);
    for url in ["u/a", "u/b", "u/c"] {
        want(&ctx, url, 1000);
    }
    // The two lowest of the screen.
    assert_eq!(sweep(&ctx, state, Some(&videos_too())).len(), 2);
    assert_eq!(counts(), (0, 2));
    assert!(state.video("u/a").is_none());

    let clip = TempClip::new(&sample_clip(10, 20, 5, true));
    // Copies, as the files are deleted when autoplay is switched off.
    let dir = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for url in ["u/b", "u/c"] {
        let path = dir.path().join(url.replace('/', "_"));
        std::fs::copy(clip.path(), &path).unwrap();
        core_apply(state, url, path.to_str().unwrap());
        paths.push(path);
    }
    play(&ctx, state, &["u/b", "u/c"], Some(&videos_too()));
    assert_eq!(counts(), (2, 2));

    // Scrolled away: the decoders stop, the files stay for the way back.
    assert!(sweep(&ctx, state, Some(&videos_too())).is_empty());
    assert_eq!(counts(), (0, 2));
    assert!(paths.iter().all(|p| p.is_file()));

    // Switched off: the fetched files go.
    switch(&ctx, false);
    sweep(&ctx, state, Some(&videos_too()));
    assert_eq!(counts(), (0, 0));
    assert!(paths.iter().all(|p| !p.exists()));

    // Large or of unknown size: never fetched.
    switch(&ctx, true);
    want(&ctx, "u/big", MAX_FETCH + 1);
    want(&ctx, "u/unknown", 0);
    assert!(sweep(&ctx, state, Some(&videos_too())).is_empty());
}

fn core_apply(state: &mut zalor_model::State, url: &str, path: &str) {
    state.apply(ClientEvent::VideoReady {
        url: url.to_owned(),
        path: path.to_owned(),
    });
}

#[test]
fn only_what_the_download_settings_allow_is_fetched_and_nothing_plays_under_a_dialog() {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let (model, _rx) = model();
    let mut core = model.lock();
    let state = core.state_mut();
    switch(&ctx, true);
    want(&ctx, "u/a", 1000);
    // As installed, videos are not fetched by themselves; nor with downloads off altogether.
    for refused in [
        FilePrefs::default(),
        FilePrefs {
            auto_download: false,
            ..videos_too()
        },
    ] {
        want(&ctx, "u/a", 1000);
        assert!(sweep(&ctx, state, Some(&refused)).is_empty());
    }

    let clip = TempClip::new(&sample_clip(10, 20, 5, false));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.mp4");
    std::fs::copy(clip.path(), &path).unwrap();
    want(&ctx, "u/a", 1000);
    assert_eq!(sweep(&ctx, state, Some(&videos_too())).len(), 1);
    core_apply(state, "u/a", path.to_str().unwrap());
    want(&ctx, "u/a", 1000);
    play(&ctx, state, &["u/a"], None);
    assert_eq!(counts().0, 1, "a video already here plays");

    for _ in 0..2 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::modal::show(ui.ctx(), "dialog", "Dialog", 300.0, true, |ui| {
                ui.label("x");
            });
        });
        out.textures_delta.clear();
    }
    want(&ctx, "u/a", 1000);
    sweep(&ctx, state, Some(&videos_too()));
    assert_eq!(counts().0, 0, "a dialog is over the chat");
}

#[test]
fn nothing_plays_by_itself_under_reduced_motion() {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let (model, _rx) = model();
    let mut core = model.lock();
    let state = core.state_mut();
    switch(&ctx, true);
    crate::look::set_access(&ctx, false, true);
    want(&ctx, "u/a", 1000);
    let commands = sweep(&ctx, state, Some(&videos_too()));
    assert!(commands.is_empty(), "nothing is fetched to play");
    assert_eq!(counts(), (0, 0));
}

/// A video kept on another site does not fetch itself by being on screen.
#[test]
fn a_video_from_another_site_waits_for_a_press() {
    let ctx = Context::default();
    switch(&ctx, true);
    crate::media::set_hold_foreign(&ctx, true);
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
    let mut run = ctx.run_ui(egui::RawInput::default(), |ui| {
        super::tile(ui, "https://videos.test/a.mp4", 1000, rect);
        super::tile(ui, "https://v.dlmd.me/b.mp4", 1000, rect);
    });
    run.textures_delta.clear();
    let wanted: Vec<String> = WANTED.with(|w| w.borrow_mut().drain(..).map(|w| w.url).collect());
    assert_eq!(wanted, ["https://v.dlmd.me/b.mp4"]);
}
