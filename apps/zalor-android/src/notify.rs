//! The Rust side of the Java class `Notify`: which notifications to show (the rules are
//! `zalor-ui`'s, shared with the desktop), the background service, and what the notification
//! buttons and the system report back. Nothing here logs message text.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JIntArray, JLongArray, JObject, JObjectArray, JString, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use zalor_backend::cache::CacheFlush;
use zalor_backend::storage::{self, StorageRunner};
use zalor_model::{CallCommand, CallPhase, Command, ConvId, MsgId, State};
use zalor_ui::account_prefs;
use zalor_ui::home_view::{self, Home, HomeChat};
use zalor_ui::i18n::{self, t, tf};
use zalor_ui::mobile_notify::{
    self, Board, Channel, NetworkGate, Post, StoredPrefs, Unsent, Watch, Withdrawn,
};
use zalor_ui::notify_rules::{self, Rules};
use zalor_ui::stored;
use zalor_ui::{
    AndroidApp, AppPrefs, CallNotice, Desktop, DesktopHooks, LaunchIntent, LoginStorage,
    MessageNotice, NoticeSink, SharedModel, ShellRequest, ShellSender, ShellStatus, StorageRequest,
    StorageStatus, UiPrefs, Waker, link_intent, shell_channel,
};

pub(crate) const FILE_NAME: &str = "notify.json";

/// The Java object, once the activity exists.
#[derive(Clone)]
struct Java {
    vm: JavaVM,
    object: Arc<Global<JObject<'static>>>,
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
    network: NetworkGate,
    /// Signed in and locked, as last reported.
    watch: Watch,
    /// A conversation to open once signed in (a tap that started the app).
    open: Option<ConvId>,
    /// A link tapped before the app could take it.
    link: Option<LaunchIntent>,
    /// What the widget and the launcher were last given, and when that was looked at.
    home: Option<(Home, String)>,
    home_looked: Option<Instant>,
    ringing: Option<(u32, String)>,
    /// A call accepted from its notification, to answer once the app is in front and unlocked.
    answer: Option<u32>,
    /// Running call audio (the backend's hook).
    call_audio: u32,
    /// The model has a call that was placed or answered.
    call_live: bool,
    /// What the call service was last told.
    call_service: bool,
    /// What the picture-in-picture window was last told: muted, video, camera on.
    call_shown: Option<(bool, bool, bool)>,
}

impl Hub {
    /// Whether a call needs the microphone and camera kept.
    fn in_call(&self) -> bool {
        self.call_live || self.call_audio > 0
    }

    /// The new wish for the call service, if it changed.
    fn call_service_change(&mut self) -> Option<bool> {
        let wanted = self.in_call();
        (wanted != self.call_service).then(|| {
            self.call_service = wanted;
            wanted
        })
    }
}

static HUB: Mutex<Option<Hub>> = Mutex::new(None);
/// Notifications are switched off: kept outside the hub as the model asks with itself locked.
static NOTIFY_OFF: AtomicBool = AtomicBool::new(false);
/// Whether the activity is resumed; kept outside the hub as Java can report it first.
static FOREGROUND: AtomicBool = AtomicBool::new(false);

/// Keeps the calls that tell Java about the call service in the order of what they read.
static CALL: Mutex<()> = Mutex::new(());

/// Whether notifications are switched off in zalor.
pub(crate) fn off() -> bool {
    NOTIFY_OFF.load(Ordering::SeqCst)
}

/// Never held while the model is locked or Java is called.
fn hub<R>(f: impl FnOnce(&mut Hub) -> R) -> R {
    let mut guard: MutexGuard<'_, Option<Hub>> = HUB.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(Hub::default))
}

/// Whether a call rings or runs.
pub(crate) fn in_call() -> bool {
    hub(|h| h.in_call())
}

fn model() -> Option<(SharedModel, ShellSender, Waker)> {
    hub(|h| h.model.clone())
}

/// Makes the call service follow the call's audio. Call before the backend starts.
pub(crate) fn install_call_hook() {
    zalor_backend::call_media::set_hook(|_pause_others| {
        call_audio(true);
        Box::new(CallAudio)
    });
}

/// Held by the backend while a call's audio runs.
struct CallAudio;

impl Drop for CallAudio {
    fn drop(&mut self) {
        call_audio(false);
    }
}

fn call_audio(started: bool) {
    let _order = CALL.lock().unwrap_or_else(PoisonError::into_inner);
    let change = hub(|h| {
        h.call_audio = if started {
            h.call_audio + 1
        } else {
            h.call_audio.saturating_sub(1)
        };
        h.call_service_change()
    });
    if let Some(wanted) = change {
        set_call_service(wanted);
    }
}

/// Follows the model's call: the service that keeps the microphone, and the ringing
/// notification of a call answered or declined in the app (the model reports no notice then).
fn sync_call() {
    let Some((model, ..)) = model() else {
        return;
    };
    let _order = CALL.lock().unwrap_or_else(PoisonError::into_inner);
    let (call, shown) = {
        let core = model.lock();
        let c = core.state().call();
        (
            c.map(|c| (c.call_id, c.phase)),
            c.filter(|c| !matches!(c.phase, CallPhase::Incoming | CallPhase::Ending))
                .map(|c| (c.muted, c.video, c.camera_on)),
        )
    };
    let live = shown.is_some();
    let shown_changed = hub(|h| {
        let changed = h.call_shown != shown;
        h.call_shown = shown;
        changed
    });
    if shown_changed {
        set_call_state(shown);
    }
    let (picked_up, change) = hub(|h| {
        h.call_live = live;
        let picked_up = h.ringing.take_if(|(id, _)| {
            call.is_some_and(|(c, p)| c == Some(*id) && p != CallPhase::Incoming)
        });
        (picked_up, h.call_service_change())
    });
    if let Some((_, name)) = picked_up {
        call_over(&name, "");
    }
    if let Some(wanted) = change {
        set_call_service(wanted);
    }
}

/// Answers the call accepted from its notification, once the app is in front (Android gives the
/// microphone only then) and unlocked (the lock screen cannot answer a call).
fn answer_if_ready() {
    if !FOREGROUND.load(Ordering::SeqCst) || zalor_ui::app_lock_ui::is_locked() {
        return;
    }
    let Some((model, _, waker)) = model() else {
        return;
    };
    let Some(call_id) = hub(|h| h.answer.take()) else {
        return;
    };
    {
        let mut core = model.lock();
        if core.state().call().and_then(|c| c.call_id) != Some(call_id) {
            return;
        }
        core.call_intent(State::answer_call);
    }
    sync_call();
    waker.wake();
}

/// The conversation in view.
pub(crate) fn active_chat() -> Option<ConvId> {
    let (model, ..) = model()?;
    let core = model.lock();
    core.state().active().cloned()
}

/// How often the widget and the shortcuts are brought up to date at most.
const HOME_GAP: Duration = Duration::from_secs(2);

/// Gives the widget and the launcher what they may show now.
fn sync_home(at_once: bool) {
    // Before the activity's Java side is there, nothing could be given to it.
    let Some((model, ..)) = model().filter(|_| hub(|h| h.java.is_some())) else {
        return;
    };
    let now = Instant::now();
    let due = hub(|h| {
        let due = at_once
            || h.home_looked
                .is_none_or(|at| now.duration_since(at) >= HOME_GAP);
        if due {
            h.home_looked = Some(now);
        }
        due
    });
    if !due {
        return;
    }
    let (now_ms, _) = notify_rules::local_now();
    let (mutes, app_lock) = hub(|h| (h.prefs.mutes.clone(), h.prefs.app_lock.clone()));
    let home = {
        let core = model.lock();
        let state = core.state();
        let passcode = state
            .account()
            .is_some_and(|a| app_lock.get(a.user_id.as_str()).is_some());
        home_view::home(state, &mutes, now_ms, passcode)
    };
    if home.pending {
        return;
    }
    let headline = if !home.signed_in {
        t("home.signed_out").to_owned()
    } else if home.total == 0 {
        t("home.none").to_owned()
    } else {
        tf("home.unread", &[("n", &home.total.to_string())])
    };
    let shown = Some((home, headline));
    give_home(shown);
}

/// Hands `shown` to Java when it differs from what Java has.
fn give_home(shown: Option<(Home, String)>) {
    let Some((home, headline)) = shown.clone() else {
        return;
    };
    let Some(before) = hub(|h| (h.home != shown).then(|| std::mem::replace(&mut h.home, shown)))
    else {
        return;
    };
    let before = before.as_ref().map(|(home, _)| home);
    let newly_hidden = home_view::newly_hidden(before, &home);
    show_home(&home, &headline, &newly_hidden);
}

fn show_home(home: &Home, headline: &str, newly_hidden: &[&str]) {
    let picture = |url: Option<&str>| {
        url.and_then(zalor_backend::real::cached_picture_path)
            .and_then(|path| path.to_str().map(str::to_owned))
            .unwrap_or_default()
    };
    let ids = |chats: &[HomeChat]| -> Vec<String> {
        chats.iter().map(|c| c.conv.as_str().to_owned()).collect()
    };
    let unread = ids(&home.unread);
    let names: Vec<&str> = home.unread.iter().map(|c| c.name.as_str()).collect();
    let counts: Vec<i32> = home
        .unread
        .iter()
        .map(|c| i32::try_from(c.unread).unwrap_or(i32::MAX))
        .collect();
    let recent = ids(&home.recent);
    let recent_names: Vec<&str> = home.recent.iter().map(|c| c.name.as_str()).collect();
    let avatars: Vec<String> = home
        .recent
        .iter()
        .map(|c| picture(c.avatar_url.as_deref()))
        .collect();
    call_java("home", |env, object| {
        let headline = env.new_string(headline)?;
        let unread: Vec<&str> = unread.iter().map(String::as_str).collect();
        let unread = strings(env, &unread)?;
        let names = strings(env, &names)?;
        let array = JIntArray::new(env, counts.len())?;
        array.set_region(env, 0, &counts)?;
        let recent: Vec<&str> = recent.iter().map(String::as_str).collect();
        let recent = strings(env, &recent)?;
        let recent_names = strings(env, &recent_names)?;
        let avatars: Vec<&str> = avatars.iter().map(String::as_str).collect();
        let avatars = strings(env, &avatars)?;
        let account = env.new_string(&home.account)?;
        let hidden = strings(env, newly_hidden)?;
        env.call_method(
            object,
            jni_str!("home"),
            jni_sig!(
                "(Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;[Ljava/lang/String;[I[Ljava/lang/String;[Ljava/lang/String;[Ljava/lang/String;)V"
            ),
            &[
                JValue::Object(&account),
                JValue::Object(&hidden),
                JValue::Object(&headline),
                JValue::Object(&unread),
                JValue::Object(&names),
                JValue::Object(&array),
                JValue::Object(&recent),
                JValue::Object(&recent_names),
                JValue::Object(&avatars),
            ],
        )?;
        Ok(())
    });
}

/// The layout (the zoom among it), beside the settings.
const LAYOUT_FILE: &str = "layout.json";

/// The layout of the last run.
pub(crate) fn layout_prefs(app: &AndroidApp) -> UiPrefs {
    app.internal_data_path()
        .map(|dir| stored::load::<UiPrefs>(&dir.join(LAYOUT_FILE)).sanitized())
        .unwrap_or_default()
}

/// Hands the backend the stored "Files" preferences. Call before the cache writer starts, which
/// applies the history limits among them.
pub(crate) fn apply_file_prefs(app: &AndroidApp) {
    if let Some(dir) = app.internal_data_path() {
        let stored: StoredPrefs = stored::load(&dir.join(FILE_NAME));
        zalor_backend::real::file_prefs::set(&stored.files);
    }
}

/// Loads the stored settings and wires the model. Call before the model thread starts.
pub(crate) fn start(
    app: &AndroidApp,
    waker: &Waker,
    model: &SharedModel,
) -> Result<(Desktop, Box<dyn NoticeSink>), String> {
    let file = app
        .internal_data_path()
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
    zalor_ui::app_lock_ui::keep_tries_in(dir);
    zalor_ui::app_lock_ui::cover_from_start(&prefs.app_lock);
    mobile_notify::set_background_delivery(!stored.background_off);
    i18n::set_language(prefs.effective_language());

    let (sender, requests) = shell_channel(waker);
    // Reply and "mark as read" must work with no frame being drawn.
    sender.attach_model(model.clone());
    let link = hub(|h| {
        h.file = file;
        h.prefs = prefs;
        h.stored = stored;
        h.model = Some((model.clone(), sender.clone(), waker.clone()));
        h.link.take()
    });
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
        let stay =
            hub(|h| (mobile_notify::background_delivery() && h.watch.signed_in) || h.in_call());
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
    set_call_service(false);
    call_over("", "");
}

struct Hooks {
    storage: Option<StorageRunner>,
}

impl DesktopHooks for Hooks {
    fn app_prefs(&mut self) -> Option<AppPrefs> {
        // Read every frame: also where the background switch is noticed.
        if mobile_notify::background_delivery() == hub(|h| h.stored.background_off) {
            save_if_changed();
        }
        // Also where an unlock, and a call placed or answered in the window, are noticed.
        answer_if_ready();
        sync_call();
        sync_home(false);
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
        hub(|h| h.home_looked = None);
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
        let Some((model, ..)) = model() else {
            return;
        };
        let pending = model.lock().state().pending_mute_updates().to_vec();
        let (now_ms, minute) = notify_rules::local_now();
        let locked = zalor_ui::app_lock_ui::is_locked();
        let post = hub(|h| {
            let mutes =
                mobile_notify::mutes_with_pending(&h.prefs.mutes, &pending, h.prefs.mutes_synced);
            let mut rules = Rules::from_prefs(&h.prefs);
            rules.mutes = &mutes;
            if !notify_rules::notice_wanted(rules.enabled, status, &notice)
                || !rules.notice_allowed(&notice, now_ms, minute)
            {
                return None;
            }
            let preview = notify_rules::shows_preview(&h.prefs.notify, notice.group);
            let silent = !h.prefs.notify.sound;
            Some((
                h.board.push(notice, preview, locked, Instant::now()),
                silent,
            ))
        });
        if let Some((post, silent)) = post {
            show(&post, silent);
        }
    }

    fn withdrawn(&mut self, gone: &[(ConvId, MsgId)]) {
        for (conv, msg) in gone {
            let change = hub(|h| {
                let silent = !h.prefs.notify.sound;
                h.board.withdraw(conv, msg).map(|change| (change, silent))
            });
            match change {
                Some((Withdrawn::Update(post), silent)) => show(&post, silent),
                Some((Withdrawn::Cancel(conv), _)) => take_down(&conv),
                None => {}
            }
        }
    }

    fn call(&mut self, notice: CallNotice, _status: &ShellStatus) {
        let (now_ms, _) = notify_rules::local_now();
        let locked = zalor_ui::app_lock_ui::is_locked();
        let pending = model().map_or_else(Vec::new, |(model, ..)| {
            model.lock().state().pending_mute_updates().to_vec()
        });
        let (allowed, silent) = hub(|h| {
            let mutes =
                mobile_notify::mutes_with_pending(&h.prefs.mutes, &pending, h.prefs.mutes_synced);
            let mut rules = Rules::from_prefs(&h.prefs);
            rules.mutes = &mutes;
            (rules.call_allowed(&notice, now_ms), !h.prefs.notify.sound)
        });
        let (mut title, text) = notify_rules::call_content(&notice);
        if locked {
            "Zalo".clone_into(&mut title);
        }
        match notice {
            CallNotice::Incoming { call_id, .. } if allowed => {
                hub(|h| h.ringing = Some((call_id, title.clone())));
                ring(call_id, &title, &text, silent);
            }
            CallNotice::Over { call_id, text } => {
                let name = hub(|h| {
                    h.answer.take_if(|id| *id == call_id);
                    h.ringing
                        .take_if(|(id, _)| *id == call_id)
                        .map(|(_, name)| name)
                });
                if let Some(name) = name {
                    let missed = if text == t("call.missed") { &text } else { "" };
                    call_over(&name, missed);
                }
            }
            CallNotice::Incoming { .. } => {}
        }
    }

    fn unsent(&mut self, count: usize, status: &ShellStatus) {
        let Some(change) = hub(|h| h.board.unsent(count, status.visible)) else {
            return;
        };
        // No name and no text, so it says the same on a locked screen.
        let line = match change {
            Unsent::Say(count) => i18n::tf("notify.unsent", &[("n", &count.to_string())]),
            Unsent::TakeDown => String::new(),
        };
        call_java("unsent", |env, object| {
            let line = env.new_string(&line)?;
            env.call_method(
                object,
                jni_str!("unsent"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&line)],
            )?;
            Ok(())
        });
    }

    fn batch_applied(&mut self, status: &ShellStatus) {
        apply_status(status);
        sync_call();
        sync_home(false);
    }

    fn account_changed(&mut self) {
        hub(|h| {
            h.board = Board::default();
            h.open = None;
        });
        cancel_all();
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
        cancel_all();
    }
    if let Some((conv, sender)) = open {
        sender.send(ShellRequest::OpenConversation(conv));
    }
    for conv in &seen.cancel {
        cancel(conv);
    }
    let signed_in = status.signed_in;
    set_service(signed_in && mobile_notify::background_delivery());
    if seen.signed_in_changed || seen.locked_now {
        sync_home(true);
    }
    if seen.signed_in_changed {
        if signed_in {
            ask_permission(false);
        } else {
            // The session then reads as not yet known (`Home::pending`), which would leave the
            // names on the home screen.
            give_home(Some((Home::default(), t("home.signed_out").to_owned())));
        }
    }
}

/// Writes the settings the rules need when they differ from the file.
fn save_if_changed() {
    let background = mobile_notify::background_delivery();
    let change = hub(|h| {
        let mut now = StoredPrefs::from_prefs(&h.prefs, background);
        now.extra.clone_from(&h.stored.extra);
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

fn call_java(what: &str, call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>) {
    let Some(java) = hub(|h| h.java.clone()) else {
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

/// The channel names and button labels, in the app's language.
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
}

fn show(post: &Post, silent: bool) {
    call_java("show", |env, object| {
        let conv = env.new_string(post.conv.as_str())?;
        let title = env.new_string(&post.title)?;
        let senders: Vec<&str> = post.lines.iter().map(|l| l.sender.as_str()).collect();
        let texts: Vec<&str> = post.lines.iter().map(|l| l.text.as_str()).collect();
        let senders = strings(env, &senders)?;
        let texts = strings(env, &texts)?;
        let times: Vec<i64> = post.lines.iter().map(|l| l.ts_ms).collect();
        let array = JLongArray::new(env, times.len())?;
        array.set_region(env, 0, &times)?;
        // Only a picture already on disk: a notification fetches nothing.
        let avatar = post
            .avatar_url
            .as_deref()
            .and_then(zalor_backend::real::cached_picture_path)
            .and_then(|path| path.to_str().map(str::to_owned))
            .unwrap_or_default();
        let avatar = env.new_string(avatar)?;
        let channel = match post.channel {
            Channel::Direct => 0,
            Channel::Group => 1,
            Channel::Mention => 2,
            Channel::Other => 3,
        };
        // The system takes it down by itself when all of it has disappeared, app or no app.
        let timeout = post.gone_at().map_or(0, |at| {
            at.saturating_sub(notify_rules::local_now().0).max(1)
        });
        env.call_method(
            object,
            jni_str!("show"),
            jni_sig!(
                "(Ljava/lang/String;Ljava/lang/String;Z[Ljava/lang/String;[Ljava/lang/String;[JZZZILjava/lang/String;ZJ)V"
            ),
            &[
                JValue::Object(&conv),
                JValue::Object(&title),
                JValue::Bool(post.group),
                JValue::Object(&senders),
                JValue::Object(&texts),
                JValue::Object(&array),
                JValue::Bool(post.actions),
                JValue::Bool(post.alert),
                JValue::Bool(silent),
                JValue::Int(channel),
                JValue::Object(&avatar),
                JValue::Bool(post.named),
                JValue::Long(timeout),
            ],
        )?;
        Ok(())
    });
}

fn cancel_all() {
    call_java("cancelAll", |env, object| {
        env.call_method(object, jni_str!("cancelAll"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// Takes a chat's notification away, and its bubble even while it is open.
fn take_down(conv: &ConvId) {
    call_java("gone", |env, object| {
        let conv = env.new_string(conv.as_str())?;
        env.call_method(
            object,
            jni_str!("gone"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&conv)],
        )?;
        Ok(())
    });
}

fn cancel(conv: &ConvId) {
    call_java("cancel", |env, object| {
        let conv = env.new_string(conv.as_str())?;
        env.call_method(
            object,
            jni_str!("cancel"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&conv)],
        )?;
        Ok(())
    });
}

fn ring(call_id: u32, title: &str, text: &str, silent: bool) {
    call_java("call", |env, object| {
        let title = env.new_string(title)?;
        let text = env.new_string(text)?;
        env.call_method(
            object,
            jni_str!("call"),
            jni_sig!("(ILjava/lang/String;Ljava/lang/String;Z)V"),
            &[
                JValue::Int(call_id.cast_signed()),
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Bool(silent),
            ],
        )?;
        Ok(())
    });
}

fn call_over(title: &str, missed: &str) {
    call_java("callOver", |env, object| {
        let title = env.new_string(title)?;
        let missed = env.new_string(missed)?;
        env.call_method(
            object,
            jni_str!("callOver"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
            &[JValue::Object(&title), JValue::Object(&missed)],
        )?;
        Ok(())
    });
}

fn set_call_state(shown: Option<(bool, bool, bool)>) {
    let (muted, video, camera_on) = shown.unwrap_or_default();
    call_java("callState", |env, object| {
        env.call_method(
            object,
            jni_str!("callState"),
            jni_sig!("(ZZZZ)V"),
            &[
                JValue::Bool(shown.is_some()),
                JValue::Bool(muted),
                JValue::Bool(video),
                JValue::Bool(camera_on),
            ],
        )?;
        Ok(())
    });
}

/// A button of the picture-in-picture window: 0 mute, 1 camera, 2 hang up.
fn call_button(button: i32) {
    let Some((model, _, waker)) = model() else {
        return;
    };
    // The lock screen never turns the camera or the microphone on; neither does this window
    // behind it.
    let locked = zalor_ui::app_lock_ui::is_locked();
    model.lock().call_intent(|state| {
        let call = state.call()?;
        let (muted, camera_on) = (call.muted, call.camera_on);
        match button {
            0 if !muted || !locked => state.set_call_muted(!muted),
            1 if camera_on || !locked => state.set_call_camera(!camera_on),
            2 => state.hang_up(),
            _ => None,
        }
    });
    sync_call();
    waker.wake();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallPip_nativeCallButton<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    button: i32,
) {
    call_button(button);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallPip_nativePictureInPicture<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    on: bool,
) {
    zalor_ui::set_picture_in_picture(on);
    if let Some((.., waker)) = model() {
        waker.wake();
    }
}

fn set_call_service(wanted: bool) {
    call_java("callService", |env, object| {
        env.call_method(
            object,
            jni_str!("callService"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(wanted)],
        )?;
        Ok(())
    });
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

/// The conversation, if a notification button may still act on it.
fn actionable(state: &State, conv: &ConvId) -> bool {
    state.account().is_some()
        && !state.switching_accounts()
        && state.conversation(conv).is_some()
        && !state.is_hidden(conv)
        && !zalor_ui::app_lock_ui::is_locked()
}

/// A notification button that acts on the model. Returns whether it did.
fn conversation_request(conv: &ConvId, request: ShellRequest) -> bool {
    let Some((model, sender, _)) = model() else {
        return false;
    };
    if !mobile_notify::actionable(
        model.lock().state(),
        conv,
        zalor_ui::app_lock_ui::is_locked(),
    ) {
        return false;
    }
    sender.send(request);
    hub(|h| h.board.remove(conv));
    true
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
        let java = Java {
            vm: env.get_java_vm()?,
            object: Arc::new(env.new_global_ref(&object)?),
        };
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
        sync_home(true);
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
        answer_if_ready();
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
        if let Some(sender) = now {
            sender.send(ShellRequest::OpenConversation(conv));
        }
    });
}

/// A Zalo link another app opened, or an app shortcut.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorActivity_nativeLink<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    link: JString<'local>,
) {
    with_string(env, &link, |link| {
        let Some(intent) = launch_of(&link) else {
            return;
        };
        let now = hub(|h| {
            let sender = h.model.as_ref().map(|m| m.1.clone());
            if sender.is_none() {
                h.link = Some(intent.clone());
            }
            sender
        });
        if let Some(sender) = now {
            sender.send(ShellRequest::Launch(intent));
        }
    });
}

fn launch_of(link: &str) -> Option<LaunchIntent> {
    if link == "zalor://new" {
        return Some(LaunchIntent::NewMessage);
    }
    link_intent(link)
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeReply<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
    text: JString<'local>,
) -> bool {
    env.with_env(|env| {
        let conv = ConvId::new(conv.try_to_string(env)?);
        let text = text.try_to_string(env)?;
        let request = ShellRequest::Reply {
            conv: conv.clone(),
            text: text.trim().to_owned(),
        };
        Ok::<_, jni::errors::Error>(!text.trim().is_empty() && conversation_request(&conv, request))
    })
    .resolve::<zalor_ui::jni_policy::Quiet>()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeMarkRead<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
) -> bool {
    with_string(env, &conv, |conv| {
        let conv = ConvId::new(conv);
        conversation_request(&conv.clone(), ShellRequest::MarkRead(conv))
    })
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeDismissed<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
) {
    with_string(env, &conv, |conv| {
        hub(|h| h.board.remove(&ConvId::new(conv)));
    });
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeDecline<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    call_id: i32,
) {
    let Some((model, ..)) = model() else {
        return;
    };
    let mut core = model.lock();
    if core.state().call().and_then(|c| c.call_id) == Some(call_id.cast_unsigned()) {
        core.call_intent(State::decline_call);
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeAnswer<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    call_id: i32,
) {
    hub(|h| h.answer = Some(call_id.cast_unsigned()));
    answer_if_ready();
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
