//! zalor Android demo: the full egui app running on the scripted fake backend, with no account
//! and no network (the manifest asks for no permission at all). The crate is Android-only; on
//! other targets it is empty so the workspace still checks.
//!
//! `NativeActivity` loads this library and calls `android_main` on a thread of its own. Built
//! by `build-apk.sh` next to this crate.
#![cfg(target_os = "android")]

use std::thread;

use zalor_fake::{Backend, FakeBackend, FakeScript};
use zalor_model::Command;
use zalor_ui::{
    AndroidApp, CommandSink, Lang, LaunchOptions, ModelOptions, ModelThread, SharedModel, Waker,
    event_channel, launch_android,
};

/// Forwards UI commands to the fake backend's runtime.
struct CmdSink(tokio::sync::mpsc::UnboundedSender<Command>);

impl CommandSink for CmdSink {
    fn send(&self, command: Command) -> bool {
        self.0.send(command).is_ok()
    }
}

/// The library's entry point, looked up by name by the activity glue.
#[expect(
    unsafe_code,
    reason = "the glue finds this symbol by its unmangled name"
)]
#[unsafe(no_mangle)]
extern "Rust" fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("zalor")
            .with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
    let status = match run(app) {
        Ok(()) => 0,
        Err(e) => {
            log::error!("zalor stopped: {e}");
            1
        }
    };
    // winit allows one event loop per process, and Android reuses the process for the next
    // activity: end it, so that the next start is a fresh one.
    std::process::exit(status);
}

fn run(app: AndroidApp) -> Result<(), Box<dyn std::error::Error>> {
    log::info!("zalor Android demo starting (fake backend)");
    if app.config().language().as_deref() == Some("vi") {
        zalor_ui::i18n::set_language(Lang::Vi);
    }

    let (events, events_rx) = event_channel();
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("zalor-rt")
        .enable_time()
        .build()?;
    thread::Builder::new()
        .name("zalor-client".into())
        .spawn(move || {
            runtime.block_on(FakeBackend::new(FakeScript::default()).run(cmd_rx, events));
        })?;

    // ModelOptions::default() sets auto_start_login, so the demo asks for a QR code right away.
    let model = SharedModel::new(Box::new(CmdSink(cmd_tx)), &ModelOptions::default());
    let waker = Waker::new();
    let _model_thread = ModelThread::spawn(model.clone(), events_rx, waker.clone(), None)?;

    let options = LaunchOptions {
        app_id: "io.github.tnowad.zalor".into(),
        ..LaunchOptions::default()
    };
    launch_android(&options, &waker, model, app)?;
    Ok(())
}
