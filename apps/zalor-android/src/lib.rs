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
mod runtime;
mod spike;
mod vault;
mod voice_controls;

use std::sync::Once;

use zalor_ui::diagnostics::vitals;
use zalor_ui::{AndroidApp, LaunchOptions, launch_android};

/// The library's entry point, looked up by name by the activity glue.
#[expect(
    unsafe_code,
    reason = "the glue finds this symbol by its unmangled name"
)]
#[unsafe(no_mangle)]
extern "Rust" fn android_main(app: AndroidApp) {
    static ONCE: Once = Once::new();
    let mut dirs = Ok(());
    ONCE.call_once(|| {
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
        // First: nothing may look for a directory, or start a thread, before this.
        dirs = live::use_private_dirs(&app);
        log::info!(
            "zalor Android starting ({} backend)",
            if live::DEMO { "fake" } else { "live" }
        );
    });
    vitals::mark("main");
    spike::journal("android_main: a new activity's thread");
    let status = match dirs
        .map_err(Box::<dyn std::error::Error>::from)
        .and_then(|()| run(app))
    {
        // Returning lets `onDestroy` go on; the process stays.
        Ok(true) => return,
        Ok(false) => {
            zalor_ui::diagnostics::crash::clean_exit();
            0
        }
        Err(e) => {
            log::error!("zalor stopped: {e}");
            spike::journal("zalor stopped with an error");
            1
        }
    };
    // As before the spike: a quit ends the process.
    spike::journal("process exit (quit)");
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

/// One activity's UI. `Ok(true)` when Android destroyed the activity and the process goes on.
fn run(app: AndroidApp) -> Result<bool, Box<dyn std::error::Error>> {
    let attached = runtime::attach(&app)?;
    let options = LaunchOptions {
        app_id: "io.github.tnowad.zalor".into(),
        prefs: notify::layout_prefs(&app),
        ..LaunchOptions::default()
    };
    let result = launch_android(
        &options,
        &attached.waker,
        attached.model,
        app,
        Some(attached.desktop),
    );
    let destroyed = zalor_ui::platform::detaching();
    zalor_ui::platform::set_detaching(false);
    if destroyed {
        spike::journal("UI detached (activity destroyed, runtime stays)");
    } else {
        runtime::shutdown();
    }
    result?;
    Ok(destroyed)
}
