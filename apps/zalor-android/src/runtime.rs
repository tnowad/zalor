//! What lives as long as the process (client, model, model thread, notifier), apart from the
//! activity that shows it. `android_main` runs once for each activity and attaches here; the
//! rules for when the process ends are `lifecycle.rs`.
//!
//! There is one `RUNTIME`, made under its lock, so there is one client and with it one realtime
//! connection. Nothing kept for the life of the process may hold an `AndroidApp`, which keeps
//! its activity alive: Java is reached through [`current_app`], empty while no activity shows.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use jni::EnvUnowned;
use jni::objects::{JClass, JString};
use jni::sys::jboolean;
use zalor_backend::backend::ClientThread;
use zalor_backend::cache;
use zalor_backend::real::{Platform as _, SystemPlatform, TAKEN_OVER};
use zalor_model::{Command, ConnectionState, ConvId, MsgId, Session, VideoFeed, media_hub};
use zalor_ui::diagnostics::vitals;
use zalor_ui::{
    AndroidApp, CallNotice, CallTone, Desktop, EventSink, MessageNotice, ModelOptions, ModelThread,
    NoticeSink, SharedModel, ShellStatus, Waker, event_channel, mobile_notify, set_qr_saver,
};

use crate::gate::Gate;
use crate::host::Host;
use crate::lifecycle::{self, Closed, Held, Lifecycle, Next, Stopped};
use crate::{
    alarms, backups, check, diagnostics, gallery, guard, headless, live, media, notify, platform,
    stopped, vault, video_float, voice_controls,
};

struct Runtime {
    model: SharedModel,
    waker: Waker,
    client: ClientThread,
    model_thread: ModelThread,
    cache_saver: Option<cache::CacheSaver>,
}

/// How long winding up may take.
const END_LIMIT: Duration = Duration::from_secs(10);

static RUNTIME: Mutex<Option<Runtime>> = Mutex::new(None);
/// Locked for a moment only, and before `CURRENT`.
static LIFE: Mutex<Lifecycle> = Mutex::new(Lifecycle::new());
/// The activity that shows, and its window's number.
static CURRENT: Mutex<Option<AndroidApp>> = Mutex::new(None);
/// For what the status of a batch does not say.
static MODEL: OnceLock<SharedModel> = OnceLock::new();
/// Signed in, as the model thread last said.
static SIGNED_IN: Mutex<bool> = Mutex::new(false);
/// The private directory, for what runs with no activity.
static FILES: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Set by the activity on its way out: whether it is finishing.
static DESTROYING: Mutex<Option<bool>> = Mutex::new(None);

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The activity that shows now.
pub(crate) fn current_app() -> Option<AndroidApp> {
    lock(&CURRENT).clone()
}

/// Why messages have stopped, if they have with the account still there.
///
/// Never called with the model locked: the model thread lets go before it tells the notifier.
fn why_stopped() -> Option<Stopped> {
    let core = MODEL.get()?.lock();
    let state = core.state();
    // With no window a QR login is for nobody: the session no longer works.
    // (The demo backend signs in through such a login by itself.)
    if HEADLESS.load(Ordering::SeqCst)
        && !live::DEMO
        && matches!(state.session(), Session::QrLogin(_))
    {
        return Some(Stopped::Expired);
    }
    lifecycle::stopped(
        state.account().is_some(),
        state.session_expired(),
        state.terminated().map(|why| why == TAKEN_OVER),
    )
}

/// Started by the service, and no window yet.
static HEADLESS: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// "Disconnect" was pressed: the user knows that messages stop.
static DISCONNECTED: AtomicBool = AtomicBool::new(false);

/// What Android last said of the chat windows ([`lifecycle::chat_windows`]).
static HAS_WINDOWS: AtomicBool = AtomicBool::new(false);

/// `attached`: a main window is open. Not to be called with [`LIFE`] locked.
fn held(attached: bool) -> Held {
    let windows = lifecycle::chat_windows(
        attached,
        crate::chat_windows::opened(),
        HAS_WINDOWS.load(Ordering::SeqCst),
        crate::chat_windows::any_open,
    );
    HAS_WINDOWS.store(windows, Ordering::SeqCst);
    // Asked only where it can change anything, as above: a call into the system too.
    let views = !attached
        && !windows
        && crate::chat_windows::opened()
        && (crate::chat_windows::other_views()
            || lifecycle::playback(
                crate::voice_controls::holds(),
                crate::voice_controls::is_alone(),
                media_hub::hub().now().is_some_and(|now| now.playing),
            ));
    Held {
        revoked: why_stopped().is_some(),
        signed_in: *lock(&SIGNED_IN),
        delivery: mobile_notify::background_delivery(),
        in_call: notify::in_call(),
        windows,
        views,
    }
}

/// What one activity's window needs.
pub(crate) struct Attached {
    pub(crate) window: u64,
    pub(crate) model: SharedModel,
    pub(crate) waker: Waker,
    pub(crate) desktop: Desktop,
}

/// Starts the runtime if this process has none, and gives the new activity its part of it.
pub(crate) fn attach(app: &AndroidApp) -> Result<Attached, Box<dyn std::error::Error>> {
    let host = Host::Window(app.clone());
    // Held by `end` until the process is gone, so nothing starts beside one that is ending.
    let mut slot = lock(&RUNTIME);
    let window = {
        let mut life = lock(&LIFE);
        *lock(&CURRENT) = Some(app.clone());
        life.attach()
    };
    HEADLESS.store(false, Ordering::SeqCst);
    // Opening zalor is the reconnect that a held start waits for.
    if let Some(dir) = host.files_dir() {
        headless::update(&dir, Gate::opened);
    }
    let desktop = if let Some(runtime) = slot.as_ref() {
        backups::attach(&host);
        stopped::attach(&host);
        // Again for this window: the settings, the app lock and a new channel for shell
        // requests. The model thread keeps the notice sink it was started with.
        let (desktop, _) = notify::start(&host, &runtime.waker, &runtime.model)?;
        desktop
    } else {
        let (runtime, desktop) = start(&host)?;
        *slot = Some(runtime);
        desktop
    };
    let runtime = slot.as_ref().ok_or("no runtime")?;
    Ok(Attached {
        window,
        model: runtime.model.clone(),
        waker: runtime.waker.clone(),
        desktop,
    })
}

/// Whether this process has its runtime.
pub(crate) fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Whether there is a runtime and it is connected to Zalo now.
pub(crate) fn is_connected() -> bool {
    is_running()
        && MODEL
            .get()
            .is_some_and(|model| model.lock().state().connection() == ConnectionState::Online)
}

/// Starts the runtime for the service, with no activity. `Ok(false)`: there is nothing to
/// connect with, or the key to read it is not to be had; nothing is changed or removed.
pub(crate) fn start_headless(host: &Host) -> Result<bool, Box<dyn std::error::Error>> {
    let mut slot = lock(&RUNTIME);
    if slot.is_some() {
        return Ok(true);
    }
    live::use_private_dirs(host)?;
    crate::chat_windows::install_without_activity(host);
    if !live::DEMO {
        vault::install(host)?;
        // Without a session the client would start a QR login that nobody sees.
        if !matches!(SystemPlatform.load_session(), Ok(Some(_))) {
            log::info!("not starting without a window: no session can be read");
            return Ok(false);
        }
    }
    HEADLESS.store(true, Ordering::SeqCst);
    lock(&LIFE).headless();
    // No window reads the shell's requests: the next one gets its own channel.
    let (runtime, _desktop) = start(host)?;
    *slot = Some(runtime);
    Ok(true)
}

/// Notes for a later headless start what the settings now say.
pub(crate) fn settings_changed(delivery: bool, at_boot: bool) {
    if let Some(dir) = lock(&FILES).clone() {
        headless::update(&dir, |gate| {
            gate.delivery = delivery;
            gate.at_boot = at_boot;
        });
    }
}

/// The same, and whether the server or a takeover has stopped messages.
fn remember() {
    let stopped = why_stopped().is_some();
    if let Some(dir) = lock(&FILES).clone() {
        headless::update(&dir, |gate| {
            gate.stopped = stopped;
            gate.delivery = mobile_notify::background_delivery();
            gate.at_boot = mobile_notify::start_at_boot();
        });
    }
}

/// The activity whose window closed, if it was destroyed.
fn destroying() -> Option<bool> {
    lock(&DESTROYING).take()
}

/// The window numbered `window` is closed. The answer says whether `android_main` only returns.
pub(crate) fn closed(window: u64) -> (Next, Closed) {
    let how = match destroying() {
        None => Closed::Quit,
        Some(false) => Closed::Destroyed,
        Some(true) => Closed::Finished,
    };
    zalor_ui::platform::set_detaching(false);
    remember();
    // Quitting is a choice, as "Disconnect" is.
    if how == Closed::Quit
        && let Some(dir) = lock(&FILES).clone()
    {
        headless::update(&dir, |gate| gate.disconnected = true);
    }
    // An older window closing leaves the newest one attached.
    let attached = !lock(&LIFE).is_newest(window);
    let held = held(attached);
    let (next, newest) = {
        let mut life = lock(&LIFE);
        let next = life.closed(window, how, held);
        let newest = life.is_newest(window);
        if newest {
            *lock(&CURRENT) = None;
        }
        (next, newest)
    };
    if next == Next::KeepRunning && newest {
        cover();
    }
    (next, how)
}

/// With no window, a passcode counts as locked until the next activity's lock screen takes over:
/// notifications show no words meanwhile.
fn cover() {
    let Some(dir) = lock(&FILES).clone() else {
        return;
    };
    let store = zalor_ui::stored::load_lock(&dir, &dir.join(notify::FILE_NAME));
    zalor_ui::app_lock_ui::cover_from_start(&store);
}

/// Stops the client and ends the process.
///
/// `_exit` runs no C exit handlers: they destroy globals that the system's threads (rendering,
/// binder, ours in Java) may still be using, which aborts on some phones. Everything zalor writes
/// is on disk by then.
pub(crate) fn end(status: i32) -> ! {
    // The activity's destroy may be waiting on the main thread: winding up is given a limit,
    // short of the 20 seconds after which the system calls a waiting service unresponsive.
    let watched = std::thread::Builder::new()
        .name("zalor-runtime-limit".into())
        .spawn(|| {
            std::thread::sleep(END_LIMIT);
            log::error!("winding up took too long");
            exit_now(1);
        });
    if watched.is_err() {
        log::warn!("winding up has no limit");
    }
    let mut slot = lock(&RUNTIME);
    if !DISCONNECTED.load(Ordering::SeqCst)
        && let Some(why) = why_stopped()
    {
        stopped::say(Some(why), true);
    }
    crate::chat_windows::close_all();
    if let Some(runtime) = slot.take() {
        notify::stop();
        notify::on_pause(None);
        runtime.model.lock().dispatch(Command::Shutdown);
        // A running call is hung up first, which the client waits for.
        runtime.client.join(Duration::from_secs(4));
        runtime.model_thread.join(Duration::from_secs(1));
        if let Some(saver) = runtime.cache_saver {
            saver.finish();
        }
    }
    if status == 0 {
        zalor_ui::diagnostics::crash::clean_exit();
    }
    exit_now(status)
}

#[expect(unsafe_code, reason = "_exit is a C function")]
fn exit_now(status: i32) -> ! {
    unsafe extern "C" {
        safe fn _exit(status: i32) -> !;
    }
    _exit(status)
}

/// The last chat window closed: with no main window either, there may be nothing to stay for.
pub(crate) fn windows_closed() {
    look();
}

/// How long after nothing was found to hold the process it is looked at again.
const GRACE: Duration = Duration::from_secs(10);

/// Looks at whether there is still a reason to run, and ends the process if not.
fn look() {
    look_once(false);
}

/// `waited`: this is the second look of [`Next::Wait`].
fn look_once(waited: bool) {
    let next = loop {
        let attached = lock(&LIFE).attached();
        let held = held(attached);
        // A main window may have closed while Android was being asked.
        if let Some(next) = lock(&LIFE).changed_if(attached, held, waited) {
            break next;
        }
    };
    match next {
        Next::KeepRunning => {}
        Next::Wait => look_again_later(),
        Next::EndProcess => end_soon(),
    }
}

/// One thread at most: [`Lifecycle`] answers [`Next::Wait`] once until it has been waited for.
fn look_again_later() {
    let spawned = std::thread::Builder::new()
        .name("zalor-runtime-wait".into())
        .spawn(|| {
            std::thread::sleep(GRACE);
            if let Err(e) = zalo_redact::catching(|| look_once(true)) {
                log::error!("looking again for a reason to run: {e:?}");
            }
        });
    if spawned.is_err() {
        // Nothing to wait on: the answer as it stands.
        look_once(true);
    }
}

/// A bubble or the last chat head closed, or playback stopped: the process may have stayed for
/// it. From a thread of its own, as the caller may hold what a look locks.
pub(crate) fn view_closed() {
    let attached = lock(&LIFE).attached();
    if !lifecycle::look_again(attached, crate::chat_windows::opened()) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("zalor-runtime-look".into())
        .spawn(|| {
            if let Err(e) = zalo_redact::catching(look) {
                log::error!("looking for a reason to run: {e:?}");
            }
        });
    if spawned.is_err() {
        log::warn!("no thread to look for a reason to run");
    }
}

/// Ends the process from a thread of its own: the caller is one that [`end`] waits for.
fn end_soon() {
    let spawned = std::thread::Builder::new()
        .name("zalor-runtime-end".into())
        .spawn(|| end(0));
    if spawned.is_err() {
        // No thread to stop the client on: the process going ends the connection too.
        exit_now(1);
    }
}

/// The notifier, with a look afterwards at whether there is still a reason to run.
struct Watched(Box<dyn NoticeSink>);

impl Watched {
    fn look(status: &ShellStatus) {
        *lock(&SIGNED_IN) = status.signed_in;
        remember();
        // Also with the activity still there but out of sight, where nothing else says it.
        stopped::say(why_stopped(), false);
        look();
    }
}

impl NoticeSink for Watched {
    fn message_arrived(&mut self, notice: MessageNotice, status: &ShellStatus) {
        self.0.message_arrived(notice, status);
    }

    fn withdrawn(&mut self, gone: &[(ConvId, MsgId)]) {
        self.0.withdrawn(gone);
    }

    fn call(&mut self, notice: CallNotice, status: &ShellStatus) {
        self.0.call(notice, status);
        Self::look(status);
    }

    fn call_tone(&mut self, tone: Option<CallTone>) {
        self.0.call_tone(tone);
    }

    fn batch_applied(&mut self, status: &ShellStatus) {
        self.0.batch_applied(status);
        Self::look(status);
    }

    fn unsent(&mut self, count: usize, status: &ShellStatus) {
        self.0.unsent(count, status);
    }

    fn account_changed(&mut self) {
        self.0.account_changed();
    }
}

/// Every bridge that follows the model and lives as long as the process: notifications and the
/// home surfaces, backups, reminders, and zalor-ui's. A headless start has no activity, so a new
/// one is installed here or in `install_process_bridges`, never with the window.
fn install_bridges(
    host: &Host,
    model: &SharedModel,
    waker: &Waker,
    cache_saver: Option<&cache::CacheSaver>,
) -> Result<(Desktop, Box<dyn NoticeSink>), Box<dyn std::error::Error>> {
    if let Some(files) = host.files_dir() {
        host.with_context(|env, context| {
            zalor_ui::platform::install_process_bridges(env, context, &files);
            Ok(())
        })?;
    }
    backups::attach(host);
    stopped::attach(host);
    backups::install(host, model, waker);
    alarms::install(host, model);
    // A paused app may be ended without another word: save at once.
    notify::on_pause(cache_saver.map(cache::CacheSaver::flusher));
    Ok(notify::start(host, waker, model)?)
}

/// What happens once in a process.
fn start(host: &Host) -> Result<(Runtime, Desktop), Box<dyn std::error::Error>> {
    // First: nothing may look for a directory, or start a thread, before this.
    live::use_private_dirs(host)?;
    *lock(&FILES) = host.files_dir();
    log::info!(
        "zalor Android starting ({} backend)",
        if live::DEMO { "fake" } else { "live" }
    );
    // From the locale set above; what the activity reports counts more.
    zalor_ui::i18n::set_language(zalor_ui::i18n::detect_system());
    zalor_ui::prewarm();
    set_qr_saver(Box::new(gallery::save_png));
    if let Err(e) = media::install(host) {
        log::error!("audio and camera are unavailable: {e}");
    }

    platform::install();
    voice_controls::install();
    video_float::install();
    check::install();
    guard::install();
    if !live::DEMO {
        diagnostics::install(host);
    }
    // Trimmed videos go where the other passing copies go.
    zalor_ui::set_temp_dir(zalor_backend::real::temp_dir);
    platform::watch_saving();
    platform::watch_power();
    zalor_ui::export_ui::set_local_data(zalor_backend::real::local_data());
    notify::install_call_hook();
    notify::install_chat_heads();
    if !live::DEMO {
        // Before anything reads a secret. Without it the files stay plain in the app's own
        // directory, and sealed ones ask for a new sign-in.
        match vault::install(host) {
            Ok(()) => {
                diagnostics::KEYSTORE.store(true, std::sync::atomic::Ordering::Relaxed);
                zalo_client::seal::seal_key_files();
            }
            Err(e) => log::error!("the Android Keystore is unavailable: {e}"),
        }
        // Before the client starts, which removes what earlier sign-outs left.
        crate::migrate_account_data(host.files_dir().as_deref());
    }

    vitals::mark("folders and keys");
    let waker = Waker::new();
    let video = VideoFeed::new();
    let wake = waker.clone();
    video.set_notify(move || wake.wake());
    let (events, events_rx): (EventSink, _) = event_channel();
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
    let _ = MODEL.set(model.clone());
    voice_controls::watch_model(model.clone());
    notify::apply_file_prefs(host);
    // The last run's chat list, before the first frame and any network call.
    let cache_saver = cache::data_dir().filter(|_| !live::DEMO).and_then(|dir| {
        let restored = cache::restore(&model, &dir);
        cache::CacheSaver::spawn(model.clone(), dir, restored)
            .map_err(|e| log::warn!("the chat cache is not saved: {e}"))
            .ok()
    });
    vitals::mark("chat list from cache");
    let (desktop, notices) = install_bridges(host, &model, &waker, cache_saver.as_ref())?;
    // Bubbles, chat heads and chat windows draw from these, also in a process with no window.
    zalor_ui::host::set_client(model.clone(), &waker);
    notify::publish_for_surfaces(host);
    let model_thread = ModelThread::spawn(
        model.clone(),
        events_rx,
        waker.clone(),
        Some(Box::new(Watched(notices))),
    )?;
    RUNNING.store(true, Ordering::SeqCst);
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

/// `ZalorActivity.onDestroy`, before `android_main` is told to return.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorActivity_nativeDestroying<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    finishing: jboolean,
) {
    *lock(&DESTROYING) = Some(finishing);
    zalor_ui::platform::set_detaching(true);
}

/// "Disconnect" on the ongoing notification. zalor stays disconnected until it is opened: the
/// process ends, and nothing starts it again.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_DeliveryService_nativeDisconnect<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    DISCONNECTED.store(true, Ordering::SeqCst);
    lock(&LIFE).disconnect();
    end_soon();
}

/// The words of that button, in the app's language.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_DeliveryService_nativeDisconnectLabel<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    env.with_env(|env| env.new_string(zalor_ui::i18n::t("notify.disconnect")))
        .resolve::<zalor_ui::jni_policy::Quiet>()
}
