//! zalor on Android: the egui app on the live backend (`zalor-backend`), or on the scripted
//! fake one with the `demo` feature. The crate is Android-only; on other targets it is empty so
//! the workspace still checks.
//!
//! `NativeActivity` loads this library and calls `android_main` on a thread of its own, once for
//! each activity; what outlives an activity is `runtime.rs`. Built by `build-apk.sh` next to this
//! crate.
#![cfg(target_os = "android")]

mod alarms;
mod backups;
mod chat_windows;
mod check;
mod diagnostics;
mod gallery;
mod gate;
mod guard;
mod headless;
mod host;
mod java;
mod lifecycle;
mod live;
mod media;
mod notify;
mod platform;
mod runtime;
mod stopped;
mod surface;
mod vault;
mod video_float;
mod voice_controls;

use lifecycle::{Closed, Next};
use zalor_ui::diagnostics::vitals;
use zalor_ui::{AndroidApp, LaunchOptions, launch_android};

/// The library's entry point, looked up by name by the activity glue.
#[expect(
    unsafe_code,
    reason = "the glue finds this symbol by its unmangled name"
)]
#[unsafe(no_mangle)]
extern "Rust" fn android_main(app: AndroidApp) {
    start_logging_once();
    let _watch = EndOnPanic;
    vitals::mark("main");
    match run(app) {
        // The activity is gone and the process goes on.
        Ok(Next::KeepRunning | Next::Wait) => {}
        // Also after a quit: the next start is then a fresh one.
        Ok(Next::EndProcess) => runtime::end(0),
        Err(e) => {
            log::error!("zalor stopped: {e}");
            runtime::end(1);
        }
    }
}

/// The logger and the panic and crash hooks, once: the activity or a headless start.
fn start_logging_once() {
    static LOGGING: std::sync::Once = std::sync::Once::new();
    LOGGING.call_once(start_logging);
}

/// A panic that unwinds out of the window's thread ends the process, as the glue would only
/// finish the activity and leave what the thread held to the next one. The status keeps the
/// crash report.
struct EndOnPanic;

impl Drop for EndOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            runtime::end(1);
        }
    }
}

fn start_logging() {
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
    // Also kept on the phone, where the user cannot read logcat.
    zalor_ui::diagnostics::ring::RingLogger::init(Box::new(logger), log::LevelFilter::Info);
    // Panic messages can quote message text: scrubbed, and to logcat (stderr is discarded).
    zalo_redact::install_panic_hook_to(|text| log::error!("{text}"));
    zalor_ui::diagnostics::crash::install_hook();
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

/// One activity's window over the runtime.
fn run(app: AndroidApp) -> Result<Next, Box<dyn std::error::Error>> {
    let attached = runtime::attach(&app)?;
    chat_windows::install(&app);
    let options = LaunchOptions {
        app_id: "io.github.tnowad.zalor".into(),
        prefs: notify::layout_prefs(&host::Host::Window(app.clone())),
        ..LaunchOptions::default()
    };
    let result = launch_android(
        &options,
        &attached.waker,
        attached.model,
        app,
        Some(attached.desktop),
    );
    let (next, how) = runtime::closed(attached.window);
    match result {
        // A window that fails while its activity is taken away is no reason to stop.
        Err(e) if how == Closed::Quit => Err(e.into()),
        Err(e) => {
            log::warn!("the window closed with an error: {e}");
            Ok(next)
        }
        Ok(()) => Ok(next),
    }
}
