//! zalor on Android: the egui app on the live backend (`zalor-backend`), or on the scripted
//! fake one with the `demo` feature. The crate is Android-only; on other targets it is empty so
//! the workspace still checks.
//!
//! `NativeActivity` loads this library and calls `android_main` on a thread of its own. Built
//! by `build-apk.sh` next to this crate.
#![cfg(target_os = "android")]

mod alarms;
mod backups;
mod check;
mod diagnostics;
mod gallery;
mod guard;
mod java;
mod live;
mod media;
mod notify;
mod platform;
mod vault;
mod voice_controls;

use std::time::Duration;

use zalor_backend::cache;
use zalor_model::{Command, VideoFeed};
use zalor_ui::diagnostics::vitals;
use zalor_ui::{
    AndroidApp, LaunchOptions, ModelOptions, ModelThread, SharedModel, Waker, event_channel,
    launch_android, set_qr_saver,
};

/// The library's entry point, looked up by name by the activity glue.
#[expect(
    unsafe_code,
    reason = "the glue finds this symbol by its unmangled name"
)]
#[unsafe(no_mangle)]
extern "Rust" fn android_main(app: AndroidApp) {
    // The libraries that log payloads or cookies are capped, as on the desktop.
    let mut filter = String::from("info");
    for target in zalo_redact::QUIET_TARGETS {
        filter.push(',');
        filter.push_str(target);
        filter.push_str("=warn");
    }
    let logger = android_logger::AndroidLogger::new(
        android_logger::Config::default()
            .with_tag("zalor")
            .with_max_level(log::LevelFilter::Info)
            .with_filter(android_logger::FilterBuilder::new().parse(&filter).build()),
    );
    // Also kept on the phone, where the user cannot read logcat. A second activity in the
    // same process finds the logger already set.
    zalor_ui::diagnostics::ring::RingLogger::init(Box::new(logger), log::LevelFilter::Info);
    // Panic messages can quote message text: scrubbed, and to logcat (stderr is discarded).
    zalo_redact::install_panic_hook_to(|text| log::error!("{text}"));
    zalor_ui::diagnostics::crash::install_hook();
    vitals::mark("main");
    let status = match run(app) {
        Ok(()) => {
            zalor_ui::diagnostics::crash::clean_exit();
            0
        }
        Err(e) => {
            log::error!("zalor stopped: {e}");
            1
        }
    };
    // winit allows one event loop per process, and Android reuses the process for the next
    // activity: end it, so that the next start is a fresh one.
    end_process(status);
}

/// Ends the process without the C library's exit handlers: they destroy globals that the
/// system's threads (rendering, binder, ours in Java) may still be using, which aborts on some
/// phones. Everything zalor writes is on disk by now.
#[expect(unsafe_code, reason = "_exit is a C function")]
fn end_process(status: i32) -> ! {
    unsafe extern "C" {
        safe fn _exit(status: i32) -> !;
    }
    _exit(status)
}

/// Gives what earlier versions stored for every account together to its owner, or sets it
/// aside.
fn migrate_account_data(files: Option<&std::path::Path>) {
    let Ok(data) = zalo_client::session::data_dir() else {
        return;
    };
    let mut known = zalo_client::accounts::known_accounts(&data);
    if let Some(files) = files {
        known.extend(zalor_ui::account_prefs::accounts_named(
            files,
            &files.join(notify::FILE_NAME),
        ));
    }
    if let Err(e) =
        zalo_client::accounts::remember_accounts(&data, known.iter().map(String::as_str))
    {
        log::warn!("cannot note the accounts: {e}");
        return;
    }
    if let Err(e) = zalor_ui::attach::store::PrefsStore::locate().migrate() {
        log::warn!("cannot move the saved bank accounts: {e}");
    }
    if let Some(files) = files
        && let Err(e) =
            zalor_ui::account_prefs::migrate(files, &files.join(notify::FILE_NAME), &known)
    {
        log::warn!("cannot move the accounts' settings: {e}");
    }
}

fn run(app: AndroidApp) -> Result<(), Box<dyn std::error::Error>> {
    // First: nothing may look for a directory, or start a thread, before this.
    live::use_private_dirs(&app)?;
    log::info!(
        "zalor Android starting ({} backend)",
        if live::DEMO { "fake" } else { "live" }
    );
    // From the locale set above; what the activity reports counts more.
    zalor_ui::i18n::set_language(zalor_ui::i18n::detect_system());
    zalor_ui::prewarm();
    let gallery_app = app.clone();
    set_qr_saver(Box::new(move |png| gallery::save_png(&gallery_app, png)));
    if let Err(e) = media::install(&app) {
        log::error!("audio and camera are unavailable: {e}");
    }

    platform::install(&app);
    voice_controls::install(&app);
    check::install(&app);
    guard::install(&app);
    if !live::DEMO {
        diagnostics::install(&app);
    }
    // Trimmed videos go where the other passing copies go.
    zalor_ui::set_temp_dir(zalor_backend::real::temp_dir);
    platform::watch_saving();
    platform::watch_power();
    zalor_ui::export_ui::set_local_data(zalor_backend::real::local_data());
    notify::install_call_hook();
    if !live::DEMO {
        // Before anything reads a secret. Without it the files stay plain in the app's own
        // directory, and sealed ones ask for a new sign-in.
        match vault::install(&app) {
            Ok(()) => {
                diagnostics::KEYSTORE.store(true, std::sync::atomic::Ordering::Relaxed);
                zalo_client::seal::seal_key_files();
            }
            Err(e) => log::error!("the Android Keystore is unavailable: {e}"),
        }
        // Before the client starts, which removes what earlier sign-outs left.
        migrate_account_data(app.internal_data_path().as_deref());
    }

    vitals::mark("folders and keys");
    let waker = Waker::new();
    let video = VideoFeed::new();
    let wake = waker.clone();
    video.set_notify(move || wake.wake());
    let (events, events_rx) = event_channel();
    let (client, commands) = live::spawn_client(events, &video)?;
    vitals::mark("backend started");
    // The real backend decides on its own: a stored session signs in, otherwise it starts the QR
    // login. The fake one waits to be asked.
    let model = SharedModel::new(
        Box::new(commands),
        &ModelOptions {
            auto_start_login: live::DEMO,
            video,
            ..ModelOptions::default()
        },
    );
    voice_controls::watch_model(model.clone());
    // SPIKE: the second surface draws the same model.
    zalor_ui::set_host_model(model.clone(), waker.clone());
    notify::apply_file_prefs(&app);
    // The last run's chat list, before the first frame and any network call.
    let cache_saver = cache::data_dir().filter(|_| !live::DEMO).and_then(|dir| {
        let restored = cache::restore(&model, &dir);
        cache::CacheSaver::spawn(model.clone(), dir, restored)
            .map_err(|e| log::warn!("the chat cache is not saved: {e}"))
            .ok()
    });
    vitals::mark("chat list from cache");
    backups::install(&app, &model, &waker);
    alarms::install(&app, &model);
    // A paused app may be ended without another word: save at once.
    notify::on_pause(cache_saver.as_ref().map(cache::CacheSaver::flusher));
    let (desktop, notices) = notify::start(&app, &waker, &model)?;
    let model_thread = ModelThread::spawn(model.clone(), events_rx, waker.clone(), Some(notices))?;

    let options = LaunchOptions {
        app_id: "io.github.tnowad.zalor".into(),
        prefs: notify::layout_prefs(&app),
        ..LaunchOptions::default()
    };
    let result = launch_android(&options, &waker, model.clone(), app, Some(desktop));
    notify::stop();
    notify::on_pause(None);

    model.lock().dispatch(Command::Shutdown);
    client.join(Duration::from_secs(3));
    model_thread.join(Duration::from_secs(1));
    if let Some(saver) = cache_saver {
        saver.finish();
    }
    result?;
    Ok(())
}
