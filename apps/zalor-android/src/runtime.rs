//! Spike S3: what lives as long as the process (client, model, model thread, notifier), apart
//! from the activity that shows it. `android_main` runs once per activity and attaches here.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use zalor_backend::backend::ClientThread;
use zalor_backend::cache;
use zalor_model::{Command, VideoFeed};
use zalor_ui::diagnostics::vitals;
use zalor_ui::{
    AndroidApp, Desktop, EventSink, ModelOptions, ModelThread, SharedModel, Waker, event_channel,
    set_qr_saver,
};

use crate::{
    alarms, backups, check, diagnostics, gallery, guard, live, media, notify, platform, spike,
    vault, voice_controls,
};

struct Runtime {
    model: SharedModel,
    waker: Waker,
    client: ClientThread,
    model_thread: ModelThread,
    cache_saver: Option<cache::CacheSaver>,
}

static RUNTIME: Mutex<Option<Runtime>> = Mutex::new(None);
/// The activity of the latest `android_main`: what is installed once per process reaches Java
/// through this one, not through the activity that happened to be first.
static CURRENT: Mutex<Option<AndroidApp>> = Mutex::new(None);
static ATTACHES: AtomicU32 = AtomicU32::new(0);

/// The newest activity's handle, or `or` before there is one.
pub(crate) fn current_app(or: &AndroidApp) -> AndroidApp {
    CURRENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_else(|| or.clone())
}

/// What one activity's UI needs.
pub(crate) struct Attached {
    pub(crate) model: SharedModel,
    pub(crate) waker: Waker,
    pub(crate) desktop: Desktop,
}

/// Starts the runtime if this process has none, and gives the new activity its part of it.
pub(crate) fn attach(app: &AndroidApp) -> Result<Attached, Box<dyn std::error::Error>> {
    *CURRENT.lock().unwrap_or_else(PoisonError::into_inner) = Some(app.clone());
    let number = ATTACHES.fetch_add(1, Ordering::SeqCst) + 1;
    let mut slot = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
    let desktop = if let Some(runtime) = slot.as_ref() {
        guard::install(app);
        // Again for this window: the settings and a new channel for shell requests. The model
        // thread keeps the notice sink it was started with.
        let (desktop, _) = notify::start(app, &runtime.waker, &runtime.model)?;
        desktop
    } else {
        let (runtime, desktop) = start(app)?;
        *slot = Some(runtime);
        desktop
    };
    let runtime = slot.as_ref().ok_or("no runtime")?;
    spike::journal(&format!("UI attached (attach #{number} of this process)"));
    Ok(Attached {
        model: runtime.model.clone(),
        waker: runtime.waker.clone(),
        desktop,
    })
}

/// Quitting: the runtime goes, as before the spike.
pub(crate) fn shutdown() {
    let runtime = RUNTIME
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(runtime) = runtime else {
        return;
    };
    spike::journal("runtime stop (quit)");
    notify::stop();
    notify::on_pause(None);
    runtime.model.lock().dispatch(Command::Shutdown);
    runtime.client.join(Duration::from_secs(3));
    runtime.model_thread.join(Duration::from_secs(1));
    if let Some(saver) = runtime.cache_saver {
        saver.finish();
    }
}

fn start(app: &AndroidApp) -> Result<(Runtime, Desktop), Box<dyn std::error::Error>> {
    spike::journal("runtime start");
    zalor_fake::set_connection_log(spike::connection);
    // From the locale set above; what the activity reports counts more.
    zalor_ui::i18n::set_language(zalor_ui::i18n::detect_system());
    zalor_ui::prewarm();
    let gallery_app = app.clone();
    set_qr_saver(Box::new(move |png| {
        gallery::save_png(&current_app(&gallery_app), png)
    }));
    if let Err(e) = media::install(app) {
        log::error!("audio and camera are unavailable: {e}");
    }

    platform::install(app);
    voice_controls::install(app);
    check::install(app);
    guard::install(app);
    if !live::DEMO {
        diagnostics::install(app);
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
        match vault::install(app) {
            Ok(()) => {
                diagnostics::KEYSTORE.store(true, Ordering::Relaxed);
                zalo_client::seal::seal_key_files();
            }
            Err(e) => log::error!("the Android Keystore is unavailable: {e}"),
        }
        // Before the client starts, which removes what earlier sign-outs left.
        crate::migrate_account_data(app.internal_data_path().as_deref());
    }

    vitals::mark("folders and keys");
    let waker = Waker::new();
    let video = VideoFeed::new();
    let wake = waker.clone();
    video.set_notify(move || wake.wake());
    let (events, events_rx): (EventSink, _) = event_channel();
    spike::set_events(events.clone());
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
    notify::apply_file_prefs(app);
    // The last run's chat list, before the first frame and any network call.
    let cache_saver = cache::data_dir().filter(|_| !live::DEMO).and_then(|dir| {
        let restored = cache::restore(&model, &dir);
        cache::CacheSaver::spawn(model.clone(), dir, restored)
            .map_err(|e| log::warn!("the chat cache is not saved: {e}"))
            .ok()
    });
    vitals::mark("chat list from cache");
    backups::install(app, &model, &waker);
    alarms::install(app, &model);
    // A paused app may be ended without another word: save at once.
    notify::on_pause(cache_saver.as_ref().map(cache::CacheSaver::flusher));
    let (desktop, notices) = notify::start(app, &waker, &model)?;
    let model_thread = ModelThread::spawn(model.clone(), events_rx, waker.clone(), Some(notices))?;
    Ok((
        Runtime {
            model,
            waker,
            client,
            model_thread,
            cache_saver,
        },
        desktop,
    ))
}
