//! The Rust side of the Java class `Notify`: which notifications to show (the rules are
//! `zalor-ui`'s, shared with the desktop), the background service, and what the notification
//! buttons and the system report back. Nothing here logs message text. Messages are in
//! `messages`, calls (`CallNotify`) in `calls`, the widget and the shortcuts (`HomeSurfaces`) and links in `home`.

mod calls;
mod heads;
mod home;
mod messages;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JObject, JObjectArray, JString, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use zalor_backend::backup::auto::Work;
use zalor_backend::cache::CacheFlush;
use zalor_backend::storage::{self, StorageRunner};
use zalor_model::{CallCommand, Command, ConvId, MsgId};
use zalor_ui::account_prefs;
use zalor_ui::i18n::{self, t};
use zalor_ui::mobile_notify::{self, Board, NetworkGate, Pictures, StoredPrefs, Watch};
use zalor_ui::stored;
use zalor_ui::{
    AppPrefs, CallNotice, Desktop, DesktopHooks, LoginStorage, MessageNotice, NoticeSink,
    SharedModel, ShellRequest, ShellSender, ShellStatus, StorageRequest, StorageStatus, UiPrefs,
    Waker, shell_channel,
};

use crate::host::Host;

pub(crate) use calls::{in_call, install_call_hook};
pub(crate) use heads::install as install_chat_heads;

pub(crate) const FILE_NAME: &str = "notify.json";

/// A Java object, once the activity exists.
#[derive(Clone)]
struct Java {
    vm: JavaVM,
    object: Arc<Global<JObject<'static>>>,
}

impl Java {
    fn new(env: &mut Env<'_>, object: &JObject<'_>) -> jni::errors::Result<Self> {
        Ok(Self {
            vm: env.get_java_vm()?,
            object: Arc::new(env.new_global_ref(object)?),
        })
    }
}

#[derive(Default)]
struct Hub {
    java: Option<Java>,
    model: Option<(SharedModel, ShellSender, Waker)>,
    file: PathBuf,
    prefs: AppPrefs,
    /// What the file holds.
    stored: StoredPrefs,
    board: Board,
    /// Whose messages the board holds: a bubble is opened for this account only.
    account: Option<String>,
    network: NetworkGate,
    /// Signed in and locked, as last reported.
    watch: Watch,
    /// A conversation to open once signed in (a tap that started the app).
    open: Option<ConvId>,
    /// The thumbnails being fetched for notifications.
    pictures: Pictures,
    /// The progress notification as last shown.
    transfers: Option<messages::Progress>,
    /// The backup or restore that is running.
    backup: Option<Work>,
    calls: calls::State,
    home: home::State,
}

static HUB: Mutex<Option<Hub>> = Mutex::new(None);
/// Notifications are switched off: kept outside the hub as the model asks with itself locked.
static NOTIFY_OFF: AtomicBool = AtomicBool::new(false);
/// Whether the activity is resumed; kept outside the hub as Java can report it first.
static FOREGROUND: AtomicBool = AtomicBool::new(false);

/// Whether notifications are switched off in zalor.
pub(crate) fn off() -> bool {
    NOTIFY_OFF.load(Ordering::SeqCst)
}

/// Never held while the model is locked or Java is called.
fn hub<R>(f: impl FnOnce(&mut Hub) -> R) -> R {
    let mut guard: MutexGuard<'_, Option<Hub>> = HUB.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(Hub::default))
}

fn model() -> Option<(SharedModel, ShellSender, Waker)> {
    hub(|h| h.model.clone())
}

/// The conversation in view.
pub(crate) fn active_chat() -> Option<ConvId> {
    let (model, ..) = model()?;
    let core = model.lock();
    core.state().active().cloned()
}

/// The layout (the zoom among it), beside the settings.
const LAYOUT_FILE: &str = "layout.json";

/// The layout of the last run.
pub(crate) fn layout_prefs(host: &Host) -> UiPrefs {
    host.files_dir()
        .map(|dir| stored::load::<UiPrefs>(&dir.join(LAYOUT_FILE)).sanitized())
        .unwrap_or_default()
}

/// Hands the backend the stored "Files" preferences. Call before the cache writer starts, which
/// applies the history limits among them.
pub(crate) fn apply_file_prefs(host: &Host) {
    if let Some(dir) = host.files_dir() {
        let stored: StoredPrefs = stored::load(&dir.join(FILE_NAME));
        zalor_backend::real::file_prefs::set(&stored.files);
    }
}

/// Gives the chat views outside the window the settings and the zoom, which they draw nothing
/// without. A window publishes its own from then on. Call after [`start`].
pub(crate) fn publish_for_surfaces(host: &Host) {
    let shared = zalor_ui::host::HostPrefs::shared();
    shared.publish_zoom(layout_prefs(host).zoom);
    shared.publish(&hub(|h| h.prefs.clone()));
}

/// Loads the stored settings and wires the model. Call before the model thread starts.
pub(crate) fn start(
    host: &Host,
    waker: &Waker,
    model: &SharedModel,
) -> Result<(Desktop, Box<dyn NoticeSink>), String> {
    let file = host
        .files_dir()
        .ok_or("the app has no private directory")?
        .join(FILE_NAME);
    let dir = file.parent().ok_or("the settings have no directory")?;
    // Before the settings: reading a damaged file replaces it.
    let app_lock = stored::load_lock(dir, &file);
    let mut stored: StoredPrefs = stored::load(&file);
    model.lock().set_quiet_hours(stored.notify.dnd);
    NOTIFY_OFF.store(!stored.notify.enabled, Ordering::SeqCst);
    model
        .lock()
        .set_reminder_hold(|_| NOTIFY_OFF.load(Ordering::SeqCst) || crate::alarms::blocked());
    if stored.app_lock != app_lock {
        // The settings' copy was lost or is behind: it is written again at once.
        stored.app_lock = app_lock;
        if let Err(e) = stored::save(&file, &stored) {
            log::warn!("the notification settings are not saved: {e}");
        }
    }
    (stored.accounts, stored.unowned) = account_prefs::load(dir);
    let mut prefs = stored.to_prefs();
    model
        .lock()
        .set_mutes((*prefs.mutes).clone(), (*prefs.mute_exceptions).clone());
    // The account of the last run's chat list, so its mutes hold before the first frame.
    let cached = model
        .lock()
        .state()
        .account()
        .map(|a| a.user_id.as_str().to_owned());
    prefs.switch_account(cached.as_deref());
    // What is picked in a bubble is saved here too, with a window or with none.
    zalor_ui::host::HostPrefs::shared().on_change(|change| {
        if let Some(files) = change.files() {
            zalor_backend::real::file_prefs::set(files);
        }
        hub(|h| change.apply(&mut h.prefs));
        save_if_changed();
    });
    zalor_ui::app_lock_ui::keep_tries_in(dir);
    zalor_ui::app_lock_ui::cover_from_start(&prefs.app_lock);
    mobile_notify::set_background_delivery(!stored.background_off);
    mobile_notify::set_start_at_boot(stored.start_at_boot);
    mobile_notify::set_show_in_car(!stored.car_off);
    mobile_notify::set_conversation_settings_handler(Box::new(messages::open_settings));
    i18n::set_language(prefs.effective_language());

    let (sender, requests) = shell_channel(waker);
    // Reply and "mark as read" must work with no frame being drawn.
    sender.attach_model(model.clone());
    let (link, open) = hub(|h| {
        h.file = file;
        h.prefs = prefs;
        h.stored = stored;
        h.model = Some((model.clone(), sender.clone(), waker.clone()));
        // A notification tapped between two activities; before the first it waits for the
        // sign-in.
        let open = h.open.take_if(|_| h.watch.signed_in);
        (h.home.link.take(), open)
    });
    if let Some(conv) = open {
        sender.send(ShellRequest::OpenConversation(conv));
    }
    // The window keeps it until someone is signed in.
    if let Some(link) = link {
        sender.send(ShellRequest::Launch(link));
    }
    // After the hub has the model, and read under its lock: the activity may resume while this
    // runs, and `nativeForeground` must either be seen here or find the model.
    {
        let mut core = model.lock();
        core.set_background(!FOREGROUND.load(Ordering::SeqCst));
    }
    publish_labels();
    mobile_notify::set_leave_handler(Box::new(|| {
        // Quitting would also end a call.
        let stay = hub(|h| {
            (mobile_notify::background_delivery() && h.watch.signed_in) || h.calls.in_call()
        }) || (crate::chat_windows::opened() && crate::chat_windows::any_open());
        if stay {
            call_java("background", |env, object| {
                env.call_method(object, jni_str!("background"), jni_sig!("()V"), &[])?;
                Ok(())
            });
        }
        stay
    }));
    // The desktop's Data & storage jobs, over the app's private directories.
    let storage = storage::Dirs::system().map(|mut dirs| {
        dirs.config = hub(|h| h.file.parent().map(PathBuf::from));
        StorageRunner::new(dirs, waker.clone())
    });
    let desktop = Desktop {
        hooks: Box::new(Hooks { storage }),
        requests,
    };
    Ok((desktop, Box::new(Sink)))
}

/// The app is quitting: the connection ends, so the service and a ringing call go.
pub(crate) fn stop() {
    set_service(false);
    messages::show_transfers(None);
    calls::stop();
}

struct Hooks {
    storage: Option<StorageRunner>,
}

impl DesktopHooks for Hooks {
    fn app_prefs(&mut self) -> Option<AppPrefs> {
        // Read every frame: also where the background switch is noticed.
        let delivery = mobile_notify::background_delivery();
        let at_boot = mobile_notify::start_at_boot();
        if delivery == hub(|h| h.stored.background_off)
            || at_boot != hub(|h| h.stored.start_at_boot)
            || mobile_notify::show_in_car() == hub(|h| h.stored.car_off)
        {
            save_if_changed();
            // At once: a restart or a boot may come before the next event does.
            crate::runtime::settings_changed(delivery, at_boot);
        }
        heads::sync(false);
        // Also where an unlock, and a call placed or answered in the window, are noticed.
        calls::answer_if_ready();
        calls::sync();
        home::sync(false);
        messages::sync_transfers();
        let mut prefs = hub(|h| h.prefs.clone());
        show_login_storage(&mut prefs);
        Some(prefs)
    }

    fn app_prefs_changed(&mut self, prefs: &AppPrefs) {
        zalor_backend::real::file_prefs::set(&prefs.files);
        let language_changed = hub(|h| {
            let changed = h.prefs.language != prefs.language;
            NOTIFY_OFF.store(!prefs.notify.enabled, Ordering::SeqCst);
            h.prefs = prefs.clone();
            changed
        });
        save_if_changed();
        if language_changed {
            i18n::set_language(prefs.effective_language());
            publish_labels();
        }
        // A passcode set just now takes the names off the home screen. Not here: the caller
        // may hold the model's lock. The next `app_prefs` does it.
        hub(|h| h.home.stale());
        heads::stale();
    }

    fn prefs_changed(&mut self, prefs: &UiPrefs) {
        let file = hub(|h| h.file.with_file_name(LAYOUT_FILE));
        if let Err(e) = stored::save(&file, prefs) {
            log::warn!("the layout is not saved: {e}");
        }
    }

    fn status_changed(&mut self, status: &ShellStatus) {
        apply_status(status);
    }

    fn storage_request(&mut self, request: StorageRequest) {
        if let Some(storage) = &self.storage {
            storage.start(request);
        }
    }

    fn forget_account(&mut self, uid: &str) {
        if let Some(storage) = &self.storage {
            storage.forget_account(uid);
        }
    }

    fn storage_status(&mut self) -> StorageStatus {
        self.storage
            .as_ref()
            .map(StorageRunner::status)
            .unwrap_or_default()
    }
}

/// Where the login is, for Settings, Security. A phone always seals it, so the desktop's
/// keyring switch stays on; "keyring" there is the Android Keystore here.
fn show_login_storage(prefs: &mut AppPrefs) {
    use zalo_client::session::{SecretLocation, keyring_failed, login_location};
    prefs.keyring = true;
    prefs.login_storage = match login_location() {
        None => LoginStorage::None,
        Some(SecretLocation::Keyring) => LoginStorage::Keyring,
        Some(SecretLocation::File) if keyring_failed() => LoginStorage::FileKeyringUnavailable,
        Some(SecretLocation::File) => LoginStorage::File,
    };
}

struct Sink;

impl NoticeSink for Sink {
    fn message_arrived(&mut self, notice: MessageNotice, status: &ShellStatus) {
        messages::arrived(notice, status);
    }

    fn withdrawn(&mut self, gone: &[(ConvId, MsgId)]) {
        messages::withdrawn(gone);
    }

    fn call(&mut self, notice: CallNotice, _status: &ShellStatus) {
        calls::notice(notice);
    }

    fn unsent(&mut self, count: usize, status: &ShellStatus) {
        messages::unsent(count, status);
    }

    fn batch_applied(&mut self, status: &ShellStatus) {
        apply_status(status);
        calls::sync();
        home::sync(false);
        // At once: with the app away nothing else comes back to a batch that was skipped.
        heads::sync(true);
        messages::pictures_arrived();
        messages::sync_transfers();
    }

    fn account_changed(&mut self) {
        hub(|h| {
            h.board = Board::default();
            h.account = None;
            h.open = None;
            h.transfers = None;
            h.pictures = Pictures::default();
        });
        messages::cancel_all();
        heads::reset();
        crate::chat_windows::account_changed();
    }
}

/// Signed in or out, and which conversations are still unread.
fn apply_status(status: &ShellStatus) {
    let (seen, open) = hub(|h| {
        let seen = h.board.status(&mut h.watch, status);
        let open = h
            .open
            .take_if(|_| status.signed_in)
            .and_then(|conv| Some((conv, h.model.as_ref()?.1.clone())));
        (seen, open)
    });
    if seen.cancel_all {
        // The progress notification goes with the rest, and comes back if files still move.
        hub(|h| h.transfers = None);
        messages::cancel_all();
    }
    if let Some((conv, sender)) = open {
        sender.send(ShellRequest::OpenConversation(conv));
    }
    for conv in &seen.cancel {
        messages::cancel(conv);
    }
    let signed_in = status.signed_in;
    set_service(signed_in && mobile_notify::background_delivery());
    if seen.signed_in_changed || seen.locked_now {
        home::sync(true);
    }
    if seen.signed_in_changed {
        if signed_in {
            ask_permission(false);
        } else {
            // The session then reads as not yet known (`Home::pending`), which would leave the
            // names on the home screen.
            home::signed_out();
        }
    }
}

/// Writes the settings the rules need when they differ from the file.
fn save_if_changed() {
    let background = mobile_notify::background_delivery();
    let change = hub(|h| {
        let mut now = StoredPrefs::from_prefs(&h.prefs, background);
        now.extra.clone_from(&h.stored.extra);
        now.car_off = !mobile_notify::show_in_car();
        (now != h.stored).then(|| {
            let switched_on = h.stored.background_off && background;
            let switched = h.stored.background_off == background;
            h.stored = now.clone();
            (
                now,
                h.file.clone(),
                h.watch.signed_in,
                switched,
                switched_on,
            )
        })
    });
    let Some((stored, file, signed_in, switched, switched_on)) = change else {
        return;
    };
    if let Some(dir) = file.parent() {
        if let Err(e) = account_prefs::save(dir, &stored.accounts, stored.unowned.as_ref()) {
            log::warn!("the account's notification settings are not saved: {e}");
        }
        if let Err(e) = stored::save_lock(dir, &stored.app_lock) {
            log::warn!("the app lock is not saved: {e}");
        }
    }
    if let Err(e) = stored::save(&file, &stored) {
        log::warn!("the notification settings are not saved: {e}");
    }
    if switched {
        set_service(signed_in && background);
    }
    if switched_on {
        ask_permission(true);
    }
}

/// A backup or a restore began or ended (backups.rs).
pub(crate) fn backup_working(work: Option<Work>) {
    hub(|h| h.backup = work);
    messages::sync_transfers();
}

/// A scheduled backup failed (backups.rs). The words name no chat and no folder.
pub(crate) fn backup_failed() {
    call_java("backupFailed", |env, object| {
        let channel = env.new_string(t("autobackup.title"))?;
        let text = env.new_string(t("autobackup.notify_failed"))?;
        env.call_method(
            object,
            jni_str!("backupFailed"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
            &[JValue::Object(&channel), JValue::Object(&text)],
        )?;
        Ok(())
    });
}

// ---- calls into Java ---------------------------------------------------------------------------

/// Calls into the `Notify` object.
fn call_java(what: &str, call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>) {
    call_on(hub(|h| h.java.clone()), what, call);
}

fn call_on(
    java: Option<Java>,
    what: &str,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>,
) {
    let Some(java) = java else {
        return;
    };
    let result = java
        .vm
        .attach_current_thread(|env| -> jni::errors::Result<()> {
            let object: &Global<JObject> = &java.object;
            let done = call(env, object.as_ref());
            if done.is_err() {
                env.exception_clear();
            }
            done
        });
    if let Err(e) = result {
        log::warn!("notification call {what} failed: {e}");
    }
}

fn strings<'local>(
    env: &mut Env<'local>,
    values: &[&str],
) -> jni::errors::Result<JObjectArray<'local, JString<'local>>> {
    let array = env.new_object_type_array::<JString>(values.len(), JString::null())?;
    for (i, value) in values.iter().enumerate() {
        let value = env.new_string(value)?;
        array.set_element(env, i, &value)?;
    }
    Ok(array)
}

/// Follows a change of the phone's language while the app's language is "system".
pub(crate) fn system_language_changed() {
    let Some(prefs) = hub(|h| h.model.is_some().then(|| h.prefs.clone())) else {
        return;
    };
    if prefs.language.is_none() {
        i18n::set_language(prefs.effective_language());
        publish_labels();
    }
}

/// The channel names and button labels, in the app's language. With the account already known
/// from the last run, also asks for the delivery service at once: a swipe away before the first
/// batch of events would otherwise find the process without it.
fn publish_labels() {
    let labels = [
        t("notify.channel_messages"),
        t("notify.channel_quiet"),
        t("notify.channel_calls"),
        t("notify.channel_background"),
        t("notify.service_text"),
        t("notify.mark_read"),
        t("notify.reply"),
        t("notify.reply"),
        t("notify.locked"),
        t("notify.you"),
        t("notify.failed"),
        t("notify.decline"),
        t("notify.accept"),
        t("notify.in_call"),
        t("notify.channel_groups"),
        t("notify.channel_mentions"),
        t("notify.channel_other"),
        t("notify.channel_reactions"),
        // The same words `ReminderAlarms` names this channel with.
        t("model.reminder"),
        t("notify.mute_hour"),
        t("notify.like"),
        // These four stay last: `Notify.configure` counts them from the end.
        t("permission.continue"),
        t("permission.notifications"),
        t("permission.microphone"),
        t("permission.camera"),
    ];
    call_java("configure", |env, object| {
        let labels = strings(env, &labels)?;
        env.call_method(
            object,
            jni_str!("configure"),
            jni_sig!("([Ljava/lang/String;)V"),
            &[JValue::Object(&labels)],
        )?;
        Ok(())
    });
    let signed_in = model().is_some_and(|(model, ..)| {
        let core = model.lock();
        core.state().account().is_some() && !core.state().session_expired()
    });
    if signed_in && mobile_notify::background_delivery() {
        set_service(true);
    }
}

fn set_service(wanted: bool) {
    call_java("service", |env, object| {
        env.call_method(
            object,
            jni_str!("service"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(wanted)],
        )?;
        Ok(())
    });
}

fn ask_permission(again: bool) {
    call_java("askPermission", |env, object| {
        env.call_method(
            object,
            jni_str!("askPermission"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(again)],
        )?;
        Ok(())
    });
}

// ---- calls from Java ---------------------------------------------------------------------------

/// Runs `f` with the Java string as a Rust one; `R::default()` if that fails.
fn with_string<R: Default>(
    mut env: EnvUnowned<'_>,
    string: &JString<'_>,
    f: impl FnOnce(String) -> R,
) -> R {
    env.with_env(|env| Ok::<_, jni::errors::Error>(f(string.try_to_string(env)?)))
        .resolve::<zalor_ui::jni_policy::Quiet>()
}

/// What saves the chat cache when the activity is paused.
static SAVE_ON_PAUSE: Mutex<Option<CacheFlush>> = Mutex::new(None);
/// How long pausing waits for that write: far longer than it takes, and short of the system's
/// patience.
const PAUSE_SAVE_WAIT: Duration = Duration::from_millis(500);

pub fn on_pause(save: Option<CacheFlush>) {
    *SAVE_ON_PAUSE.lock().unwrap_or_else(PoisonError::into_inner) = save;
}

fn reconnect(wanted: bool) {
    if wanted && let Some((model, ..)) = model() {
        model.lock().dispatch(Command::NetworkChanged);
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeAttach<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    object: JObject<'local>,
) {
    env.with_env(|env| {
        let java = Java::new(env, &object)?;
        hub(|h| h.java = Some(java));
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
    // Attached after `start`: the labels and the state it could not deliver.
    if model().is_some() {
        publish_labels();
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeForeground<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    foreground: bool,
) {
    FOREGROUND.store(foreground, Ordering::SeqCst);
    if !foreground {
        // Here, not on the next frame, which may only come when the user returns. The UI then
        // keeps the recording as a preview. Calls record through `CallAudio`, not this.
        zalor_audio::release_microphones();
        // What the home screen shows is seen next.
        home::sync(true);
        heads::sync(true);
        messages::sync_transfers();
        // The camera check of Settings > Calls, for the same reason.
        if let Some((model, ..)) = model() {
            model
                .lock()
                .dispatch(Command::Call(CallCommand::TestCamera { on: false }));
        }
        let save = SAVE_ON_PAUSE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(save) = save {
            save.flush(PAUSE_SAVE_WAIT);
        }
    }
    if foreground {
        crate::guard::forget_states();
    }
    let Some((model, _, waker)) = model() else {
        return;
    };
    model.lock().set_background(!foreground);
    // A frame reports the window again.
    waker.wake();
    if foreground {
        messages::sync_transfers();
        calls::answer_if_ready();
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeOpen<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
) {
    with_string(env, &conv, |conv| {
        let conv = ConvId::new(conv);
        let now = hub(|h| {
            let sender = h
                .model
                .as_ref()
                .filter(|_| h.watch.signed_in)
                .map(|m| m.1.clone());
            if sender.is_none() {
                h.open = Some(conv.clone());
            }
            sender
        });
        // With its activity gone the sender says so: kept for the next one (`start`).
        if let Some(sender) = now
            && !sender.send(ShellRequest::OpenConversation(conv.clone()))
        {
            hub(|h| h.open = Some(conv));
        }
    });
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeNetworkAvailable<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    network: i64,
) {
    zalo_realtime::set_offline(false);
    reconnect(hub(|h| h.network.available(network, Instant::now())));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeNetworkLost<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    network: i64,
) {
    let offline = hub(|h| {
        h.network.lost(network);
        h.network.offline()
    });
    zalo_realtime::set_offline(offline);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeWoke<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    reconnect(hub(|h| h.network.woke(Instant::now())));
}
