//! zalor desktop app.
//!
//! Bootstrap: logging, single instance, settings, the client thread with its tokio runtime, the
//! model thread that applies client events, desktop integration (tray, notifications,
//! close-to-tray) and the UI on the main thread through `zalor_ui::launch`. The client is
//! [`real::RealBackend`] (zalo-client and zalo-realtime); `--fake` or `ZALOR_FAKE=1` selects the
//! scripted `fake::FakeBackend` instead, for development without an account.
//!
//! The process outlives the window: with close-to-tray on, closing the window destroys it (or, on
//! X11, unmaps it) while the tray, the notifier, the model thread and the client keep running.
//! `launch` returns only when the app quits (docs/architecture.md).
//!
//! Window placement is saved in Settings and restored at startup; a start that never reaches its
//! window leaves a marker behind, so the next one runs in safe mode ([`startup`]).
//!
//! Start on login ([`startup::autostart`]), the notification sound ([`notify::sound`]) and the
//! in-app backup ([`backup`]) are described in docs/settings.md.

mod backup;
mod bar_status;
mod desktop;
mod diagnostics;
mod fake;
mod global_keys;
mod launcher_search;
mod media;
mod notify;
#[cfg(target_os = "linux")]
mod saver;
#[cfg(feature = "call-camera")]
mod settings;
mod speech;
mod startup;
mod system;
#[cfg(all(test, target_os = "linux"))]
mod test_bus;
mod tray;
mod update;

use std::process::ExitCode;
use std::time::Duration;

use zalor_backend::{backend, cache, real, service, storage, video};
use zalor_model::{Command, VideoFeed};

use backend::ClientThread;
use desktop::DesktopIntegration;
use fake::fake_call_video_factory;
use notify::{CoalesceLimits, Notifier, SystemToaster};
use real::{RealBackend, SystemPlatform};
use settings::{AppDirs, SharedSettings};
use startup::single_instance::{self, Instance, InstancePaths};
use startup::{StartGuard, autostart, launch, logging, signals};
use system::{network, session};
use zalor_fake::{FakeBackend, FakeScript};
use zalor_ui::{
    Desktop, LaunchOptions, ModelOptions, ModelThread, NoticeSink, SharedModel, Waker,
    event_channel, shell_channel,
};

/// `--minimized`: start with the window closed to the tray (what the autostart entry passes).
fn start_minimized() -> bool {
    std::env::args()
        .skip(1)
        .any(|a| a == autostart::MINIMIZED_FLAG)
}

/// `--safe-mode` or `ZALOR_SAFE_MODE=1`: prefer a software GPU adapter and ignore the saved
/// window placement. Also what the start guard asks for after a start that never reached its
/// window.
fn safe_mode_requested() -> bool {
    std::env::args().skip(1).any(|a| a == "--safe-mode")
        || std::env::var("ZALOR_SAFE_MODE").is_ok_and(|v| v == "1")
}

/// `--fake` or `ZALOR_FAKE=1`: run on the scripted fake backend.
fn use_fake_backend() -> bool {
    std::env::args().skip(1).any(|a| a == "--fake")
        || std::env::var("ZALOR_FAKE").is_ok_and(|v| v == "1")
}

/// Starts the client thread on the real backend, or the fake one.
fn spawn_client(
    fake: bool,
    events: zalor_ui::EventSink,
    video: &VideoFeed,
) -> std::io::Result<(ClientThread, backend::TokioCommandSink)> {
    if fake {
        log::info!("using the fake backend (--fake / ZALOR_FAKE=1)");
        let backend = FakeBackend::new(FakeScript::from_env())
            .with_video(video.clone())
            .with_call_video(fake_call_video_factory());
        ClientThread::spawn(backend, events)
    } else {
        let backend = RealBackend::new(SystemPlatform).with_video(video.clone());
        ClientThread::spawn(backend, events)
    }
}

/// The pictures of video calls: the call threads publish, the UI draws. A new picture wakes the
/// UI.
fn video_feed(waker: &Waker) -> VideoFeed {
    let video = VideoFeed::new();
    let waker = waker.clone();
    video.set_notify(move || waker.wake());
    video
}

fn model_options(fake: bool, video: &VideoFeed) -> ModelOptions {
    // The real backend decides on its own: a stored session signs in, otherwise it starts the QR
    // login. The fake one waits to be asked.
    ModelOptions {
        auto_start_login: fake,
        video: video.clone(),
        ..ModelOptions::default()
    }
}

/// Puts the last run's chat list into `model` before the window opens and before any network
/// call, so the first frame is not empty (the backend then signs in and refreshes it in place),
/// and starts saving it. `None` without a data directory.
fn start_cache(model: &SharedModel) -> Option<cache::CacheSaver> {
    let dir = cache::data_dir()?;
    let restored = cache::restore(model, &dir);
    cache::CacheSaver::spawn(model.clone(), dir, restored)
        .map_err(|e| log::warn!("the chat cache is not saved: {e}"))
        .ok()
}

/// Follows the login session (logind or elogind, the screen saver) and the network
/// ([`session`], [`network`]).
fn start_session_watchers(
    model: &SharedModel,
    shell: &zalor_ui::ShellSender,
    settings: &SharedSettings,
) {
    let nudge = |model: &SharedModel| {
        let model = model.clone();
        Box::new(move || model.lock().dispatch(Command::NetworkChanged))
            as Box<dyn Fn() + Send + Sync>
    };
    let (quit, lock) = (shell.clone(), shell.clone());
    let settings = settings.clone();
    session::spawn(session::Actions {
        nudge: nudge(model),
        quit: Box::new(move || {
            quit.send(zalor_ui::ShellRequest::Quit);
        }),
        lock: Box::new(move || {
            if settings.get().lock_with_screen {
                lock.send(zalor_ui::ShellRequest::LockApp);
            }
        }),
    });
    network::spawn(nudge(model));
}

/// Gives what earlier versions stored for every account together to its owner, or sets it
/// aside.
fn migrate_account_data(config: Option<&std::path::Path>) {
    let Ok(data) = zalo_client::session::data_dir() else {
        return;
    };
    let mut known = zalo_client::accounts::known_accounts(&data);
    if let Some(config) = config {
        let file = config.join(settings::FILE_NAME);
        known.extend(zalor_ui::account_prefs::accounts_named(config, &file));
    }
    // The imported history of earlier versions can say whose it is.
    known.extend(
        backup::load_history(&backup::history_path(&data))
            .ok()
            .and_then(|history| history.owner()),
    );
    if let Err(e) =
        zalo_client::accounts::remember_accounts(&data, known.iter().map(String::as_str))
    {
        log::warn!("cannot note the accounts: {e}");
        // Without the note an account could be forgotten: nothing is given away now.
        return;
    }
    if let Err(e) = zalor_ui::attach::store::PrefsStore::locate().migrate() {
        log::warn!("cannot move the saved bank accounts: {e}");
    }
    if let Some(config) = config
        && let Err(e) =
            zalor_ui::account_prefs::migrate(config, &config.join(settings::FILE_NAME), &known)
    {
        log::warn!("cannot move the accounts' settings: {e}");
    }
}

#[expect(clippy::too_many_lines, reason = "the bootstrap, step by step")]
fn main() -> ExitCode {
    // Before anything else: these only print.
    if let Some(text) = startup::usage::answer(std::env::args().skip(1)) {
        println!("{text}");
        return ExitCode::SUCCESS;
    }
    logging::init();
    // Started by the autostart entry that goes with the user unit, in a session where the unit
    // starts zalor: nothing to do.
    if std::env::args().any(|a| a == autostart::AUTOSTART_FLAG) && autostart::left_to_unit() {
        log::info!("started at login by the systemd user unit; leaving it to that");
        return ExitCode::SUCCESS;
    }
    // What the desktop does for the length of a call (awake, other players paused).
    zalor_backend::call_media::set_hook(|pause_others| {
        Box::new(media::CallMedia::start(pause_others))
    });
    zalo_client::install_crypto_provider();
    let fake = use_fake_backend();

    let waker = Waker::new();
    let video = video_feed(&waker);
    let (shell, shell_requests) = shell_channel(&waker);
    // Quit from the tray must not wait for a window that is not being drawn (see `ShellSender`).
    let shell = shell.with_quit_watchdog(Duration::from_secs(3));
    // SIGTERM (logout, `systemctl stop`, any service manager), SIGINT and SIGHUP quit like the
    // tray's Quit, so the chats and settings are saved.
    signals::spawn(shell.clone());
    let dirs = AppDirs::locate();

    // What this launch was asked to do besides starting: links, files, desktop actions. A second
    // launch hands them to the first (relative paths made absolute: its working directory
    // differs); the first reads its own after the settings exist.
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let args = std::env::current_dir().map_or_else(
        |_| raw_args.clone(),
        |cwd| launch::absolutize(&raw_args, &cwd),
    );
    let (launch_tx, launch_rx) = std::sync::mpsc::channel();

    // Single instance first: a second launch only has to knock and leave.
    let _instance = if let Some(dirs) = &dirs {
        let paths = InstancePaths::in_dir(&dirs.runtime, "zalor");
        let token = single_instance::launch_token();
        match single_instance::acquire(&paths, token.as_deref(), &args, move |a| {
            let _ = launch_tx.send(a);
        }) {
            Ok(Instance::Primary(guard)) => Some(guard),
            Ok(Instance::Secondary) => {
                log::info!("zalor is already running; handed this launch to it");
                // A `Type=notify` unit that started while zalor already ran: ready, then done,
                // rather than a failed start.
                service::ready();
                service::status("Already running; handed over to that instance");
                return ExitCode::SUCCESS;
            }
            Err(e @ single_instance::InstanceError::NoAnswer(_)) => {
                log::error!("{e}");
                return ExitCode::FAILURE;
            }
            Err(e) => {
                log::warn!("{e}; continuing without single-instance support");
                None
            }
        }
    } else {
        log::warn!("no home directory; settings are not saved and single instance is off");
        None
    };

    // After the single-instance guard: only the primary instance writes the start marker.
    let start_guard = dirs
        .as_ref()
        .and_then(|dirs| match StartGuard::begin(&dirs.runtime) {
            Ok(guard) => Some(guard),
            Err(e) => {
                log::warn!("cannot write the start marker: {e}");
                None
            }
        });
    let safe_mode =
        safe_mode_requested() || start_guard.as_ref().is_some_and(StartGuard::recovered);
    if safe_mode {
        log::warn!(
            "safe mode: a software GPU adapter is preferred and the saved window placement is ignored"
        );
    }

    // Early, so that a crash while the stored data is read is kept too. The fake backend
    // leaves the user's own data alone.
    if !fake {
        diagnostics::keep();
    }

    let config_dir = dirs.as_ref().map(|d| d.config.clone());
    if !fake {
        // Before the client: its start removes what earlier sign-outs left, traces included.
        migrate_account_data(dirs.as_ref().map(|d| d.config.as_path()));
    }
    let mut loaded = config_dir
        .as_deref()
        .map(settings::load)
        .unwrap_or_default();
    // Wrong tries of the app lock survive a restart.
    if !fake && let Some(dir) = &config_dir {
        zalor_ui::app_lock_ui::keep_tries_in(dir);
    }
    if let Some(dir) = config_dir.as_deref()
        && !fake
        && let Ok(data) = zalo_client::session::data_dir()
    {
        settings::forget_removed(dir, &data, &mut loaded);
    }
    zalo_client::session::set_keyring_enabled(loaded.store_in_keyring);
    let quiet_hours = loaded.app_prefs().notify.dnd;
    let ui_prefs = loaded.ui_prefs();
    // The saved language, or the system's, before any text is made.
    zalor_ui::i18n::set_language(loaded.app_prefs().effective_language());
    zalor_ui::prewarm();
    zalor_ui::export_ui::set_local_data(real::local_data());
    // The microphone, speaker and camera picked in Settings > Calls.
    #[cfg(feature = "call-camera")]
    zalor_audio::devices::set_camera_lister(video::camera_names);
    #[cfg(feature = "call-camera")]
    zalor_backend::scan_camera::register(|| Ok(()));
    zalor_ui::call_devices_ui::load();
    #[cfg(target_os = "linux")]
    saver::watch(&waker);
    // Trimmed videos go where the other passing copies go.
    zalor_ui::set_temp_dir(zalor_backend::real::temp_dir);
    if loaded.autostart && autostart::sandbox().is_none() {
        // Keeps the entry's program path current; a failure only means it may point elsewhere.
        // Inside a sandbox the entry is host-invisible and a Flatpak portal request would prompt
        // the user again on every launch, so it is skipped there. On a thread: it may run
        // `systemctl --user`, which the window should not wait for.
        let minimized = loaded.start_minimized;
        let _ = std::thread::Builder::new()
            .name("zalor-autostart".into())
            .spawn(move || {
                if let Err(e) = autostart::set(true, minimized) {
                    log::warn!("cannot refresh the start-at-login entry: {e}");
                }
            });
    }
    real::file_prefs::set(&loaded.files);
    let settings = SharedSettings::new(loaded, config_dir.clone());
    if !fake {
        diagnostics::probe(settings.clone());
    }
    if let Err(e) = launch::spawn_worker(launch_rx, shell.clone(), settings.clone()) {
        log::warn!("later launches cannot be handled: {e}");
    }
    // This launch's own links and files wait in the window until the account is signed in.
    let own_plan = launch::plan(&args);
    launch::apply(&own_plan, own_plan.own_requests(), &shell, &settings);
    if safe_mode {
        // A saved placement that cannot open (an unplugged monitor) is a plausible cause of the
        // previous failed start, so it is dropped.
        settings.update(|s| s.set_window_state(zalor_ui::WindowState::default()));
    }
    let window = if safe_mode {
        None
    } else {
        Some(settings.get().window_state())
    };

    let chime = dirs
        .as_ref()
        .and_then(|d| notify::sound::Chime::new(&d.runtime).ok());
    let ringer = dirs
        .as_ref()
        .map(|d| notify::sound::Ringer::new(&d.runtime));
    let notifier = Notifier::spawn(
        settings.clone(),
        CoalesceLimits::default(),
        SystemToaster::new(shell.clone())
            .with_chime(chime)
            .with_ringer(ringer),
    )
    .map_err(|e| log::warn!("notifications are off: cannot start their thread: {e}"))
    .ok();
    let (events_tx, events_rx) = event_channel();
    let (client, commands) = match spawn_client(fake, events_tx, &video) {
        Ok(pair) => pair,
        Err(e) => {
            log::error!("cannot start the client thread: {e}");
            return ExitCode::FAILURE;
        }
    };
    let model = SharedModel::new(Box::new(commands), &model_options(fake, &video));
    model.lock().set_quiet_hours(quiet_hours);
    // A reminder is not taken as said while its notification would not show.
    let held = settings.clone();
    model.lock().set_reminder_hold(move |now| {
        let s = held.get();
        !s.notifications
            || s.paused_at(now)
            || s.dnd_until_ms > now
            || notify::silenced_by_system(&s)
    });
    // Notification "Mark as read" and reply need no frame.
    shell.attach_model(model.clone());
    // The media keys and the shell's now-playing view (MPRIS); the UI feeds the hub.
    #[cfg(target_os = "linux")]
    if let Err(e) = media::mpris::spawn(zalor_model::media_hub::hub()) {
        log::warn!("media keys are off: cannot start the MPRIS thread: {e}");
    }
    // Before the model thread starts: nothing the backend reports can come first.
    let cache_saver = if fake { None } else { start_cache(&model) };
    // The cached account's own mutes hold for notifications before the first frame.
    let cached = model
        .lock()
        .state()
        .account()
        .map(|a| a.user_id.as_str().to_owned());
    if let Some(uid) = cached {
        settings.update(|s| {
            let mut prefs = s.app_prefs();
            prefs.switch_account(Some(&uid));
            s.set_app_prefs(&prefs);
        });
    }
    let data_dir = zalo_client::session::data_dir().ok();
    let storage_config = config_dir.clone();
    if !fake {
        backup::start_scheduled(
            backup::Dirs {
                data: data_dir.clone(),
                config: config_dir.clone(),
            },
            &model,
            &waker,
        );
    }
    let backups = backup::BackupRunner::new(
        model.clone(),
        backup::Dirs {
            data: data_dir,
            config: config_dir,
        },
        settings.clone(),
        waker.clone(),
    );
    if !fake {
        // Before the window: the cached account's imported history is there from the start.
        backups.follow_account();
        backups.follow();
    }
    // Contacts and conversations in KRunner and GNOME Shell; gated by a setting read per call.
    let _desktop_search =
        launcher_search::Service::spawn(std::sync::Arc::new(launcher_search::ModelBackend {
            model: model.clone(),
            settings: settings.clone(),
            shell: shell.clone(),
        }));
    // Real runs only: the portal and the desktop's Do Not Disturb are read from the live session.
    let system = (!fake).then(|| system::spawn(&waker));
    let (shell_for_session, settings_for_session) = (shell.clone(), settings.clone());
    let global_keys = global_keys::system(shell.clone(), waker.clone());
    let update_notifier = notifier.clone();
    let updates = update::Updates::spawn(waker.clone(), move |version| {
        if let Some(notifier) = &update_notifier {
            notifier.update_available(version);
        }
    });
    // Waybar, Polybar and i3blocks read the unread count from the session bus (`zalor bar`).
    let bar = bar_status::BarStatus::spawn(shell.clone());
    let mut integration = DesktopIntegration::new(settings, shell, notifier.clone())
        .with_backups(backups)
        .start_hidden(start_minimized());
    if !fake {
        integration = integration.with_launcher_badge();
    }
    if let Some(bar) = bar {
        integration = integration.with_bar_status(bar);
    }
    if let Some(keys) = global_keys {
        integration = integration.with_global_keys(keys);
    }
    if let Some(updates) = updates {
        integration = integration.with_updates(updates);
    }
    if let Some(system) = system {
        integration = integration.with_system(system);
    }
    if let Some(mut dirs) = storage::Dirs::system() {
        dirs.config = storage_config;
        dirs.old_history = Some(backup::others_old_history);
        integration = integration.with_storage(storage::StorageRunner::new(dirs, waker.clone()));
    }
    if let Some(guard) = start_guard {
        integration = integration.with_start_guard(guard);
    }
    let desktop = Desktop {
        hooks: Box::new(integration),
        requests: shell_requests,
    };
    let model_thread = match ModelThread::spawn(
        model.clone(),
        events_rx,
        waker.clone(),
        notifier.map(|n| Box::new(n) as Box<dyn NoticeSink>),
    ) {
        Ok(thread) => thread,
        Err(e) => {
            log::error!("cannot start the model thread: {e}");
            model.lock().dispatch(Command::Shutdown);
            client.join(Duration::from_secs(3));
            return ExitCode::FAILURE;
        }
    };

    // Real runs only: sleep, shutdown and the screen lock from logind, the network coming back.
    if !fake {
        start_session_watchers(&model, &shell_for_session, &settings_for_session);
    }
    // Everything is up; the window comes next. Tells systemd (`Type=notify`), s6 or dinit.
    service::ready();
    service::Watchdog::spawn(!fake);

    let options = LaunchOptions {
        // Wayland app_id / X11 WM_CLASS: the desktop file's name (packaging/linux), so the
        // compositor matches the window, its icon and its notifications to it.
        app_id: notify::DESKTOP_ENTRY.into(),
        title: "zalor".into(),
        prefs: ui_prefs,
        window,
        safe_mode,
    };
    let result = zalor_ui::launch(&options, &waker, model.clone(), Some(desktop));

    service::stopping();
    // Quit (from the tray or the window): `UiApp::on_exit` sent `Command::Shutdown`. Send it again
    // in case the UI never started. The client thread ends and drops its event sender, which ends
    // the model thread.
    model.lock().dispatch(Command::Shutdown);
    client.join(Duration::from_secs(3));
    model_thread.join(Duration::from_secs(1));
    if let Some(saver) = cache_saver {
        saver.finish();
    }

    match result {
        Ok(surface) => {
            log::debug!("quit ({surface:?})");
            zalor_ui::diagnostics::crash::clean_exit();
            ExitCode::SUCCESS
        }
        Err(e) => {
            log::error!("cannot open the window: {e}");
            ExitCode::FAILURE
        }
    }
}
