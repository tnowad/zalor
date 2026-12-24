use std::sync::mpsc;

use egui::Context;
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
    assert!(sweep(&ctx, state).is_empty());

    switch(&ctx, true);
    for url in ["u/a", "u/b", "u/c"] {
        want(&ctx, url, 1000);
    }
    // The two lowest of the screen.
    assert_eq!(sweep(&ctx, state).len(), 2);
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
    want(&ctx, "u/b", 1000);
    want(&ctx, "u/c", 1000);
    assert!(sweep(&ctx, state).is_empty());
    assert_eq!(counts(), (2, 2));

    // Scrolled away: the decoders stop, the files stay for the way back.
    assert!(sweep(&ctx, state).is_empty());
    assert_eq!(counts(), (0, 2));
    assert!(paths.iter().all(|p| p.is_file()));

    // Switched off: the fetched files go.
    switch(&ctx, false);
    sweep(&ctx, state);
    assert_eq!(counts(), (0, 0));
    assert!(paths.iter().all(|p| !p.exists()));

    // Large or of unknown size: never fetched.
    switch(&ctx, true);
    want(&ctx, "u/big", MAX_FETCH + 1);
    want(&ctx, "u/unknown", 0);
    assert!(sweep(&ctx, state).is_empty());
}

fn core_apply(state: &mut zalor_model::State, url: &str, path: &str) {
    state.apply(ClientEvent::VideoReady {
        url: url.to_owned(),
        path: path.to_owned(),
    });
}
