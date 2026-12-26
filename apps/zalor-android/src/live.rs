//! What the app gives the backend on a phone: private directories, the client thread and the
//! chat cache. The backend itself is `zalor-backend`, the same one the desktop app runs.

use std::path::Path;

use zalor_backend::backend::{ClientThread, TokioCommandSink};
use zalor_model::VideoFeed;
use zalor_ui::{AndroidApp, EventSink};

/// Whether this build runs on the scripted fake backend (feature `demo`): no account, no traffic.
pub(crate) const DEMO: bool = cfg!(feature = "demo");

/// Points every data, config, cache and temporary file into the app's private directory, which
/// the manifest keeps out of backups. `zalo-client`, the backend and the UI all find their
/// directories through `directories` and `std::env::temp_dir`, which read these variables; on
/// Android they would otherwise point nowhere writable.
///
/// Call before starting any thread.
pub(crate) fn use_private_dirs(app: &AndroidApp) -> Result<(), String> {
    let files = app
        .internal_data_path()
        .ok_or("the app has no private directory")?;
    // `Context.getCacheDir()` is the files directory's sibling.
    let cache = files.parent().unwrap_or(&files).join("cache");
    let tmp = cache.join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|e| format!("cannot create the temp directory: {e}"))?;
    set_env("HOME", &files);
    set_env("XDG_DATA_HOME", &files.join("data"));
    set_env("XDG_CONFIG_HOME", &files.join("config"));
    set_env("XDG_CACHE_HOME", &cache);
    set_env("TMPDIR", &tmp);
    // "System" language in the settings reads the locale variables, which Android leaves unset.
    if let Some(lang) = app.config().language() {
        set_env("LANG", Path::new(&lang));
    }
    Ok(())
}

#[expect(unsafe_code, reason = "std::env::set_var is unsafe")]
fn set_env(name: &str, value: &Path) {
    // SAFETY: called at the top of `android_main`, before this library starts a thread; nothing
    // else in the process writes the environment.
    unsafe { std::env::set_var(name, value) };
}

/// Starts the client thread: the real backend (a stored session signs in, otherwise the QR login
/// starts), or the fake one in a demo build.
pub(crate) fn spawn_client(
    events: EventSink,
    video: &VideoFeed,
) -> std::io::Result<(ClientThread, TokioCommandSink)> {
    #[cfg(feature = "demo")]
    {
        // The fake's pictures of calls need its `calls` feature, which this build leaves out.
        let _ = video;
        // Spike S4: without the group's message every 40 s, only the scheduled ones notify.
        let backend = zalor_fake::FakeBackend::new(zalor_fake::FakeScript {
            ping_every: std::time::Duration::from_secs(u64::from(u32::MAX)),
            ..zalor_fake::FakeScript::default()
        });
        ClientThread::spawn(backend, events)
    }
    #[cfg(not(feature = "demo"))]
    {
        zalo_client::install_crypto_provider();
        let backend = zalor_backend::real::RealBackend::new(zalor_backend::real::SystemPlatform)
            .with_video(video.clone());
        ClientThread::spawn(backend, events)
    }
}
