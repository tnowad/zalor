//! App lock, the official client's "Zalo Lock" (`docs/re/app-lock.md`): the lock screen that
//! replaces the whole window, the passcode dialogs of Settings and the lock shortcut.
//!
//! After `compact-app-pc`'s `app-lock` screen (class `N`, @14720800+), the "set / remove
//! passcode" popup (class `S`, @4152500+) and `_initAppLock` / `_initPassCode` (@5686300+). The
//! credential and the lockout rules are in [`zalor_model::app_lock`]; this module owns the
//! state of the screen and the dialogs. Locking keeps the connection and the model running (as
//! the original does); only what is drawn is replaced, and notifications read [`is_locked`] to
//! hide their text (`STR_PASS_CODE_NOTIFY_MESSAGE`).

use crate::tokens::pad;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{Align, Context, Id, Key, Layout, RichText, Sense, Ui, vec2};
use zalor_model::State;
use zalor_model::app_lock::{
    LockEntry, LockStore, PASSCODE_LEN, SALT_LEN, Verdict, countdown_hms, countdown_ms,
    is_well_formed, remaining_secs,
};

use super::app_lock_tries::{self as tries, Tries};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, ConfirmDialog, Footer};
use crate::components::scroll::finger_scroll;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::toast::Toast;
use crate::i18n::{t, tf};
use crate::platform::device::{Biometric, Device};
use crate::tokens::{space, text};
use crate::{avatar, brand, idle_lock, input_mode, modal, theme};

/// Whether the window is locked now. Read by the notifier, the tray and the desktop search to
/// hide their content; written only by [`AppLock`].
static LOCKED: AtomicBool = AtomicBool::new(false);

/// The app is locked: notifications say only "You have a new message", the tray lists no
/// conversations and the desktop search finds nothing.
pub fn is_locked() -> bool {
    #[cfg(test)]
    if TEST_LOCKED.get() {
        return true;
    }
    LOCKED.load(Ordering::Relaxed) || idle_due()
}

/// When the lock after a time without use is due, 0 for never. Due counts as locked even before
/// a window has run again: nothing may show what the lock hides.
#[cfg(not(test))]
static IDLE_DUE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

#[cfg(test)]
thread_local! {
    static IDLE_DUE: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

fn idle_due() -> bool {
    #[cfg(not(test))]
    let at = IDLE_DUE.load(Ordering::Relaxed);
    #[cfg(test)]
    let at = IDLE_DUE.get();
    at != 0 && idle_lock::now_ms() >= at
}

fn publish_idle_due(at: i64) {
    #[cfg(not(test))]
    IDLE_DUE.store(at, Ordering::Relaxed);
    #[cfg(test)]
    IDLE_DUE.set(at);
}

// Tests share one process: each sees only its own window's lock.
#[cfg(test)]
thread_local! {
    static TEST_LOCKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TEST_KNOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether anything has said yet if the app is locked: until then [`is_locked`] answers for
/// nobody, and nothing of an account may be drawn on its word.
static KNOWN: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_known() -> bool {
    #[cfg(test)]
    return TEST_KNOWN.get();
    #[cfg(not(test))]
    KNOWN.load(Ordering::Relaxed)
}

// The idle-lock timer of the window that guards the app, for use seen elsewhere ([`used`]).
#[cfg(not(test))]
static WATCH: Mutex<Option<idle_lock::Shared>> = Mutex::new(None);
#[cfg(test)]
thread_local! {
    static WATCH: std::cell::RefCell<Option<idle_lock::Shared>> =
        const { std::cell::RefCell::new(None) };
}

fn keep_watch(watch: &idle_lock::Shared) {
    #[cfg(not(test))]
    {
        *WATCH.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(watch));
    }
    #[cfg(test)]
    WATCH.set(Some(Arc::clone(watch)));
}

fn kept_watch() -> Option<idle_lock::Shared> {
    #[cfg(not(test))]
    return WATCH.lock().unwrap_or_else(PoisonError::into_inner).clone();
    #[cfg(test)]
    WATCH.with_borrow(Clone::clone)
}

/// A surface beside the main window was used: the time without use starts again. Too late if it
/// had run out, which then counts as locked ([`is_locked`]).
pub(crate) fn used() {
    let Some(watch) = kept_watch() else {
        return;
    };
    let mut watch = idle_lock::locked(&watch);
    watch.used(idle_lock::now_ms());
    publish_idle_due(watch.hide_from().unwrap_or(0));
}

/// How long until the idle lock is due, for what has to cover itself then.
pub(crate) fn idle_wait() -> Option<Duration> {
    let at = idle_lock::locked(&kept_watch()?).hide_from()?;
    let wait = at.saturating_sub(idle_lock::now_ms()).max(0);
    Some(Duration::from_millis(u64::try_from(wait).unwrap_or(0)))
}

/// Where the apps said to keep the wrong tries; every window of the process shares it.
static TRIES: Mutex<Option<(std::path::PathBuf, tries::Shared)>> = Mutex::new(None);

/// Keeps the count of wrong tries in `dir`, so that a restart gives no new ones. Call it before
/// the window is made; without it (the web, which keeps no passcode either) it is in memory.
pub fn keep_tries_in(dir: &std::path::Path) {
    let path = dir.join(tries::FILE);
    let mut kept = TRIES.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.as_ref().is_none_or(|(at, _)| *at != path) {
        let opened = Tries::open(path.clone(), tries::now_ms());
        *kept = Some((path, Arc::new(Mutex::new(opened))));
    }
}

fn kept_tries() -> tries::Shared {
    let kept = TRIES.lock().unwrap_or_else(PoisonError::into_inner);
    kept.as_ref()
        .map(|(_, tries)| Arc::clone(tries))
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) fn set_test_locked(locked: bool) {
    TEST_LOCKED.set(locked);
}

/// Counts a stored passcode as locked before there is a window to say so: for a platform whose
/// notifications start before its first frame. [`AppLock`] takes over from there.
pub fn cover_from_start(store: &LockStore) {
    crate::restored_lock::note_all(store);
    publish(!store.is_empty());
}

/// Tells the rest of the process (notifier, tray, search). Tests skip it: they run in parallel in
/// one process and the flag is global.
fn publish(locked: bool) {
    #[cfg(not(test))]
    let changed = LOCKED.swap(locked, Ordering::Relaxed) != locked;
    #[cfg(test)]
    let changed = TEST_LOCKED.get() != locked;
    #[cfg(test)]
    TEST_LOCKED.set(locked);
    KNOWN.store(true, Ordering::Relaxed);
    #[cfg(test)]
    TEST_KNOWN.set(true);
    if changed {
        crate::host::poke();
    }
}

/// What the lock screen asks the app for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockAction {
    /// The user confirmed "Log out" (the way out when the passcode is forgotten).
    /// `imported`: the imported messages are to go too.
    Logout { imported: bool },
}

/// A request from elsewhere in the UI (the Settings row).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Open the set dialog, or the remove dialog while a passcode is set.
    Manage,
}

const BUS: &str = "zalor-app-lock-requests";

/// Asks [`AppLock`] to open the passcode dialog (Settings > Security > Zalo Lock).
pub fn request(ctx: &Context, request: Request) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Request>>(Id::NULL.with(BUS))
            .push(request);
    });
}

fn take_requests(ctx: &Context) -> Vec<Request> {
    ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<Request>>(Id::NULL.with(BUS))))
}

/// "Ctrl", or "Cmd" on macOS (`getCmdOrCtrlTxt`).
pub(crate) fn cmd_name(ctx: &Context) -> &'static str {
    if ctx.os().is_mac() { "Cmd" } else { "Ctrl" }
}

/// How long a start with a stored passcode waits for the account to be known before it gives up
/// covering the window (the login screen has nothing to hide).
const AWAIT_SECS: f64 = 5.0;

/// Who the window shows, for [`AppLock::sync`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who<'a> {
    /// Nobody yet: the session is still being restored.
    Unknown,
    /// The login screen is up.
    LoginScreen,
    SignedIn(&'a str),
}

/// Runs `job` off the UI thread: the key derivation takes a moment.
fn spawn<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::spawn(move || {
            let _ = tx.send(job());
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tx.send(job());
    }
    rx
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 16 random bytes for a new credential's salt.
fn fresh_salt() -> [u8; SALT_LEN] {
    let mut salt = [0u8; SALT_LEN];
    #[cfg(not(target_arch = "wasm32"))]
    if getrandom::getrandom(&mut salt).is_ok() {
        return salt;
    }
    // No system randomness (the web build): the clock, spread over the bytes. The lock is a
    // native-desktop feature; this only keeps the salt from repeating.
    let mut x = u64::try_from(now_ms()).unwrap_or(1) | 1;
    for byte in &mut salt {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *byte = x.to_le_bytes()[0];
    }
    salt
}

/// What a finished dialog job came to.
enum Job {
    /// A new credential was derived.
    Derived(LockEntry),
    /// The current passcode was checked, to remove it.
    Checked(Verdict),
}

/// The set or remove dialog.
struct Dialog {
    /// A passcode is set, so this removes it.
    remove: bool,
    first: String,
    again: String,
    /// The red line under the fields.
    alert: Option<Alert>,
    job: Option<Receiver<Job>>,
    focus: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Alert {
    /// "Passcode are different" (`STR_PASS_CODE_ALERT_1`).
    Different,
    /// "Wrong passcode" (`STR_PASS_CODE_ALERT_2`).
    Wrong,
}

/// The app lock's state: the lock screen, the dialogs and the lockout.
#[expect(clippy::struct_excessive_bools, reason = "independent screen flags")]
pub struct AppLock {
    locked: bool,
    /// The lock of a surface beside the main window: it reads the app's lock and changes
    /// nothing ([`AppLock::follower`]).
    follower: bool,
    /// A passcode was stored when the app started and the account is not known yet.
    awaiting: bool,
    started: Option<f64>,
    /// The wrong tries, shared with the checking job; the screen keeps its own copy of the end
    /// of the wait, on the monotonic clock.
    tries: tries::Shared,
    locked_out: Option<(i64, u32)>,
    /// Whose wait `locked_out` is.
    followed: String,
    input: String,
    /// The red border (`alert` class) and the "wrong passcode" line.
    alert: bool,
    wrong: bool,
    check: Option<Receiver<Verdict>>,
    dialog: Option<Dialog>,
    logout_confirm: bool,
    /// The box of that question: the imported messages go too.
    logout_imported: bool,
    /// The window just locked: the passcode field takes the keyboard from whatever had it.
    grab_focus: bool,
    toast: Toast,
    /// The phone's biometric unlock and screen guard.
    device: Option<Arc<dyn Device>>,
    /// Counts the times the window locked, so that a late answer of the system's prompt opens
    /// nothing later.
    ticket: u64,
    /// The lock whose prompt was shown by itself.
    prompted: u64,
    /// Whether the signed-in account had a passcode when the device was last told.
    told_passcode: Option<(String, bool)>,
    /// The lock after a time without use.
    idle: idle_lock::Shared,
    idle_listening: bool,
}

/// The "Do you want to log out?" question, of every way of signing out.
/// `unsent`: messages still waiting to be sent, which signing out deletes. `imported`: whether
/// the imported messages, which signing out keeps, are to go too.
pub(crate) fn confirm_logout(
    ctx: &egui::Context,
    id: &str,
    unsent: usize,
    imported: &mut bool,
) -> Option<Choice> {
    ConfirmDialog::new(id, t("applock.logout"), t("applock.logout_yes"))
        .cancel_label(t("applock.logout_no"))
        .width(360.0)
        .danger()
        .show(ctx, |ui| {
            ui.label(t("applock.logout_confirm"));
            if unsent > 0 {
                ui.label(crate::i18n::tf(
                    "outbox.logout_unsent",
                    &[("n", &unsent.to_string())],
                ));
            }
            ui.label(t("applock.logout_keeps"));
            let box_id = egui::Id::unique((id, "imported"));
            let label = t("applock.logout_imported");
            if Checkbox::new(box_id, *imported, label).show(ui).clicked() {
                *imported = !*imported;
            }
        })
        .0
}

impl AppLock {
    /// At start a stored passcode locks the window (`_initAppLock(!0, 0)`) as soon as the account
    /// it belongs to is known; until then the window is covered.
    pub fn new(store: &LockStore) -> Self {
        let lock = Self::unpublished(!store.is_empty());
        publish(lock.locked);
        lock
    }

    /// For a second [`crate::UiApp`] in the process: it follows the lock of the one that has
    /// the lock screen, and can neither lock nor unlock.
    pub(crate) fn follower() -> Self {
        Self {
            follower: true,
            ..Self::unpublished(false)
        }
    }

    fn unpublished(awaiting: bool) -> Self {
        Self {
            locked: awaiting,
            follower: false,
            awaiting,
            started: None,
            tries: kept_tries(),
            locked_out: None,
            followed: String::new(),
            input: String::new(),
            alert: false,
            wrong: false,
            check: None,
            dialog: None,
            logout_confirm: false,
            logout_imported: false,
            grab_focus: true,
            toast: Toast::default(),
            device: crate::platform::device::device(),
            ticket: 1,
            prompted: 0,
            told_passcode: None,
            idle: idle_lock::Shared::default(),
            idle_listening: false,
        }
    }

    pub fn is_locked(&self) -> bool {
        if self.follower {
            return is_locked();
        }
        self.locked
    }

    /// Whether the lock screen's "Log out?" question is open.
    #[cfg(any(target_os = "android", target_arch = "wasm32", test))]
    pub(crate) fn asking_logout(&self) -> bool {
        self.logout_confirm
    }

    fn set_locked(&mut self, locked: bool) {
        if self.follower {
            return;
        }
        self.locked = locked;
        publish(locked);
        self.input.clear();
        self.alert = false;
        self.wrong = false;
        self.check = None;
        self.logout_confirm = false;
        if locked {
            self.ticket += 1;
            self.grab_focus = true;
            self.dialog = None;
        }
    }

    /// Locks now. Returns false when there is no passcode (the shortcut then opens the set
    /// dialog instead, `SHOW_SET_PASS_CODE`).
    pub fn lock_now(&mut self, user: &str, store: &LockStore) -> bool {
        if store.get(user).is_none() {
            return false;
        }
        self.set_locked(true);
        true
    }

    /// Locks when zalor was not used for `minutes` (0: never), and asks for one repaint at the
    /// moment that is due. `busy`: a call runs or a video plays.
    pub(crate) fn follow_idle(
        &mut self,
        ctx: &Context,
        user: Option<&str>,
        store: &LockStore,
        minutes: u16,
        busy: bool,
    ) {
        if self.follower {
            return;
        }
        keep_watch(&self.idle);
        if !self.idle_listening {
            self.idle_listening = true;
            idle_lock::listen(ctx, Arc::clone(&self.idle));
        }
        let guarded = !self.locked && user.is_some_and(|u| store.get(u).is_some());
        let limit = if guarded {
            i64::from(minutes) * 60_000
        } else {
            0
        };
        let now = idle_lock::now_ms();
        let mut watch = idle_lock::locked(&self.idle);
        let due = watch.follow(now, limit, busy);
        let (at, hide) = (watch.deadline(), watch.hide_from());
        drop(watch);
        if due {
            log::info!("app lock engaged after a time without use");
            // Published first: nothing sees it unlocked in between.
            self.set_locked(true);
            publish_idle_due(0);
            idle_lock::locked(&self.idle).follow(now, 0, false);
            return;
        }
        publish_idle_due(hide.unwrap_or(0));
        if let Some(at) = at {
            let wait = u64::try_from(at - now).unwrap_or(0);
            ctx.request_repaint_after_for(Duration::from_millis(wait), egui::ViewportId::ROOT);
        }
    }

    /// Opens the dialog for the account: remove while a passcode is set, else set.
    pub fn open_dialog(&mut self, user: &str, store: &LockStore) {
        self.dialog = Some(Dialog {
            remove: store.get(user).is_some(),
            first: String::new(),
            again: String::new(),
            alert: None,
            job: None,
            focus: true,
        });
    }

    /// Follows the session: ends the start-up cover once the account is known, and unlocks when
    /// the passcode is gone or the account signed out.
    pub fn sync(&mut self, who: Who<'_>, store: &LockStore, time: f64) {
        if self.follower {
            return;
        }
        let started = *self.started.get_or_insert(time);
        self.tell_device(who, store);
        match who {
            Who::SignedIn(user) => {
                let has = store.get(user).is_some();
                if !has {
                    tries::locked(&self.tries).clear(user, tries::now_ms());
                }
                if self.awaiting {
                    self.awaiting = false;
                    self.set_locked(has);
                } else if self.locked && !has {
                    self.set_locked(false);
                }
            }
            Who::LoginScreen => {
                self.awaiting = false;
                if self.locked {
                    self.set_locked(false);
                }
            }
            Who::Unknown => {
                // Still restoring the session (wait a little), or signed out (nothing to hide).
                // Still awaited after the wait: an account that turns up late is locked too.
                if self.locked && (!self.awaiting || time - started > AWAIT_SECS) {
                    self.set_locked(false);
                }
            }
        }
    }

    /// Tells the phone when the account or its passcode changed: without one, biometric unlock
    /// goes and the screen is no longer guarded.
    fn tell_device(&mut self, who: Who<'_>, store: &LockStore) {
        let Some(device) = &self.device else {
            return;
        };
        let (user, has) = match who {
            Who::SignedIn(user) => (user, store.get(user).is_some()),
            Who::LoginScreen => ("", false),
            Who::Unknown => return,
        };
        let same = self
            .told_passcode
            .as_ref()
            .is_some_and(|(u, h)| u == user && *h == has);
        if same {
            return;
        }
        // Whatever the phone says now: with every finger removed it offers nothing, but what was
        // sealed and its key are still there.
        if !has && !user.is_empty() {
            device.set_biometric(user, false);
        }
        device.passcode_set(has);
        self.told_passcode = Some((user.to_owned(), has));
    }

    /// The system's prompt: shown once by itself for each lock, then by the button. Returns
    /// what the lock screen should offer.
    fn biometric(&mut self, user: &str) -> Biometric {
        let Some(device) = self.device.clone() else {
            return Biometric::Unavailable;
        };
        let state = device.biometric(user);
        if device.take_unlocked() == Some(self.ticket) && state == Biometric::On {
            tries::locked(&self.tries).clear(user, tries::now_ms());
            self.locked_out = None;
            self.set_locked(false);
            return state;
        }
        if state == Biometric::On
            && self.prompted != self.ticket
            && device.ask_biometric(user, self.ticket)
        {
            self.prompted = self.ticket;
        }
        state
    }

    /// The button under the passcode field, or why it is gone.
    fn biometric_row(&mut self, ui: &mut Ui, user: &str, state: Biometric, p: &theme::Palette) {
        match state {
            Biometric::On => {
                if Button::secondary(t("applock.biometric_use"))
                    .show(ui)
                    .clicked()
                    && let Some(device) = &self.device
                {
                    device.ask_biometric(user, self.ticket);
                }
            }
            Biometric::Changed => {
                ui.label(RichText::new(t("applock.biometric_changed")).color(p.text_secondary));
            }
            Biometric::Off | Biometric::Unavailable => {}
        }
    }

    // ---- unlocking ----------------------------------------------------------------------

    /// Takes up the wait of `user`, which an earlier run of the app may have started, and writes
    /// down how much of it is left.
    fn follow(&mut self, user: &str) {
        let now = tries::now_ms();
        let mut kept = tries::locked(&self.tries);
        let held = kept.locked_until(user, now);
        if held.is_some() || self.followed != user {
            self.locked_out = held;
            user.clone_into(&mut self.followed);
        }
        if held.is_some() && kept.due(now) {
            drop(kept);
            let tries = Arc::clone(&self.tries);
            drop(spawn(move || tries::locked(&tries).keep_wait(now)));
        }
    }

    /// Starts checking the typed passcode (`_handleOnSubmit`).
    fn submit(&mut self, user: &str, entry: &LockEntry) {
        if self.check.is_some() || self.locked_out.is_some() || !is_well_formed(&self.input) {
            return;
        }
        let entry = entry.clone();
        let passcode = self.input.clone();
        let (tries, user) = (Arc::clone(&self.tries), user.to_owned());
        self.check = Some(spawn(move || {
            tries::verify(&tries, &user, &entry, &passcode)
        }));
    }

    /// Takes a finished check: unlocks, or shows what went wrong.
    fn poll_check(&mut self, now: i64) {
        let Some(rx) = &self.check else {
            return;
        };
        match rx.try_recv() {
            Ok(Verdict::Ok) => self.set_locked(false),
            Ok(Verdict::Wrong) => {
                self.check = None;
                self.alert = true;
                self.wrong = true;
            }
            Ok(Verdict::Locked {
                until_ms,
                multiplier,
            }) => {
                self.check = None;
                self.locked_out = (until_ms > now).then_some((until_ms, multiplier));
                self.input.clear();
                self.alert = true;
                self.wrong = false;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.check = None,
        }
    }

    /// The lock screen's seconds left, while locked out.
    fn lockout_secs(&mut self, now: i64) -> Option<u64> {
        let (until, _) = self.locked_out?;
        if now >= until {
            // Typing is possible again; the red mark and the message go (`_resetTimer`).
            self.locked_out = None;
            self.alert = false;
            return None;
        }
        Some(remaining_secs(until, now))
    }

    // ---- drawing ------------------------------------------------------------------------

    /// Draws the lock screen over the whole window. `entry` is the passcode of the signed-in
    /// account; without an account (the start-up cover) only the logo shows.
    pub fn screen(
        &mut self,
        ui: &mut Ui,
        state: &State,
        entry: Option<&LockEntry>,
    ) -> Option<LockAction> {
        let now = tries::now_ms();
        if let Some(account) = state.account() {
            self.follow(account.user_id.as_str());
        }
        self.poll_check(now);
        let p = theme::palette(ui);
        let mut action = None;
        let secs = self.lockout_secs(now);
        let signed_in = state.account().map(|a| a.user_id.as_str().to_owned());
        let biometric = match (&signed_in, entry) {
            (Some(user), Some(entry)) if self.locked && entry.can_be_checked() => {
                self.biometric(user)
            }
            _ => Biometric::Unavailable,
        };
        // The passcode field, while it can be typed into.
        let mut field = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.page_bg))
            .show(ui, |ui| {
                // The logo, top left.
                if let Some(icon) = brand::icon(ui.ctx()) {
                    let pos = ui.max_rect().left_top() + vec2(24.0, 20.0);
                    ui.painter().image(
                        icon.id(),
                        egui::Rect::from_min_size(pos, vec2(32.0, 32.0)),
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        crate::tokens::overlay::UNTINTED,
                    );
                }
                let (Some(entry), Some(account)) = (entry, state.account()) else {
                    return;
                };
                if !entry.can_be_checked() {
                    let shown = damaged(ui, &account.display_name, p);
                    self.logout_confirm |= shown;
                    return;
                }
                // It scrolls in a short window, and with the soft keyboard up.
                let scrolled = egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let top = (ui.available_height() * 0.5 - 150.0).max(40.0);
                        ui.add_space(top);
                        ui.vertical_centered(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(96.0, 96.0), Sense::hover());
                            avatar::Avatar::user(state, &account.user_id).paint(
                                ui,
                                state,
                                rect.center(),
                                96.0,
                            );
                            ui.add_space(space::M);
                            ui.label(
                                RichText::new(&account.display_name)
                                    .font(theme::semibold(text::HEADLINE))
                                    .color(p.text),
                            );
                            ui.add_space(space::XL);
                            let user = account.user_id.as_str();
                            field = self.input_row(ui, user, entry, secs.is_some());
                            ui.add_space(space::M);
                            self.alert_line(ui, secs, p);
                            if let Some(user) = &signed_in {
                                self.biometric_row(ui, user, biometric, p);
                            }
                            // At the foot of the window where there is room.
                            let link = input_mode::target(ui.ctx(), 24.0);
                            let gap = ui.available_height() - link - space::XL;
                            ui.add_space(gap.max(space::XL));
                            if Button::text(t("applock.logout")).show(ui).clicked() {
                                self.logout_confirm = true;
                                self.logout_imported = false;
                            }
                        });
                    });
                finger_scroll(ui, &scrolled);
            });
        if self.logout_confirm {
            action = self.ask_logout(ui.ctx(), state);
        }
        // The field has the keyboard after locking and whenever no control has it; Tab moves
        // between the lock screen's controls, which are all there is to focus.
        if let Some(field) = field
            && !self.logout_confirm
            && (self.grab_focus || ui.memory(egui::Memory::focused).is_none())
        {
            self.grab_focus = false;
            ui.memory_mut(|m| m.request_focus(field));
            ui.ctx().request_repaint();
        }
        if self.check.is_some() || self.locked_out.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        action
    }

    /// The lock screen's "Log out?" question; confirmed, the wrong tries go with the passcode.
    fn ask_logout(&mut self, ctx: &Context, state: &State) -> Option<LockAction> {
        let unsent = state.outbox().len();
        let imported = &mut self.logout_imported;
        match confirm_logout(ctx, "zalor-lock-logout-confirm", unsent, imported)? {
            Choice::Confirm => {
                self.logout_confirm = false;
                if let Some(account) = state.account() {
                    let user = account.user_id.as_str();
                    tries::locked(&self.tries).clear(user, tries::now_ms());
                    self.locked_out = None;
                }
                Some(LockAction::Logout {
                    imported: self.logout_imported,
                })
            }
            Choice::Cancel => {
                self.logout_confirm = false;
                None
            }
        }
    }

    /// The passcode field with the "Unlock" button beside it. Returns the field's id while it
    /// takes input.
    fn input_row(
        &mut self,
        ui: &mut Ui,
        user: &str,
        entry: &LockEntry,
        locked_out: bool,
    ) -> Option<Id> {
        let busy = self.check.is_some();
        let enabled = !locked_out && !busy;
        let mut submit = false;
        let mut id = None;
        let width = ui.available_width().min(320.0 + 2.0 * space::L) - 2.0 * space::L;
        let height = input_mode::target(ui.ctx(), 32.0);
        ui.allocate_ui_with_layout(
            vec2(width, height),
            Layout::left_to_right(Align::Center),
            |ui| {
                let field = TextField::new("zalor-lock-passcode", &mut self.input)
                    .password()
                    .char_limit(PASSCODE_LEN)
                    .hint(t("applock.ph_unlock"))
                    .style(FieldStyle::Filled)
                    .enabled(enabled)
                    .width(width - UNLOCK_WIDTH - ui.spacing().item_spacing.x)
                    .show(ui);
                if field.changed() {
                    self.alert = false;
                }
                // A one-line field gives the focus up on Enter.
                if (field.has_focus() || field.lost_focus())
                    && ui.input(|i| i.key_pressed(Key::Enter))
                {
                    submit = true;
                }
                id = enabled.then_some(field.id);
                let ready = enabled && is_well_formed(&self.input);
                if Button::primary(t("applock.unlock"))
                    .enabled(ready)
                    .show(ui)
                    .clicked()
                {
                    submit = true;
                }
            },
        );
        if submit {
            self.submit(user, entry);
        }
        id
    }

    /// The line under the field: the lockout and its countdown, or "Wrong passcode".
    fn alert_line(&self, ui: &mut Ui, secs: Option<u64>, p: &theme::Palette) {
        if let Some(secs) = secs {
            crate::components::note::error(ui, t("applock.many_tries"));
            ui.label(
                RichText::new(countdown_hms(secs))
                    .font(theme::semibold(text::LARGE))
                    .color(p.error),
            );
        } else if self.wrong {
            crate::components::note::error(ui, t("applock.wrong"));
        }
    }

    // ---- the passcode dialogs -----------------------------------------------------------

    /// One frame of the dialogs and the toast: opens what was asked for, draws the dialog and
    /// stores the result in `store` (Settings keeps it). Does nothing while locked.
    pub fn show_dialogs(
        &mut self,
        ctx: &Context,
        user: Option<&str>,
        store: &mut Arc<LockStore>,
        time: f64,
    ) {
        let requests = take_requests(ctx);
        let Some(user) = user.filter(|_| !self.locked) else {
            self.dialog = None;
            return;
        };
        if requests.contains(&Request::Manage) {
            self.open_dialog(user, store);
        }
        self.show_dialog(ctx, user, store, time);
        self.toast.show(ctx, "app-lock");
    }

    fn show_dialog(&mut self, ctx: &Context, user: &str, store: &mut Arc<LockStore>, time: f64) {
        let now = tries::now_ms();
        if self.dialog.as_ref().is_some_and(|d| d.remove) {
            self.follow(user);
        }
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let removing = dialog.remove;
        // The passcode vanished (another window) or appeared since the dialog opened.
        if removing != store.get(user).is_some() {
            self.dialog = None;
            return;
        }
        let mut finished = None;
        if let Some(rx) = &dialog.job {
            match rx.try_recv() {
                Ok(job) => {
                    dialog.job = None;
                    finished = Some(job);
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => dialog.job = None,
            }
        }
        let busy = dialog.job.is_some();
        if let Some(job) = finished {
            match job {
                Job::Derived(entry) => {
                    Arc::make_mut(store).set(user, entry);
                    self.dialog = None;
                    let done = tf("applock.installed", &[("key", cmd_name(ctx))]);
                    self.toast.say(done, time);
                    return;
                }
                Job::Checked(Verdict::Ok) => {
                    Arc::make_mut(store).remove(user);
                    self.dialog = None;
                    self.toast.say(t("applock.removed"), time);
                    return;
                }
                Job::Checked(Verdict::Wrong) => {
                    dialog.alert = Some(Alert::Wrong);
                    dialog.first.clear();
                }
                Job::Checked(Verdict::Locked {
                    until_ms,
                    multiplier,
                }) => {
                    self.locked_out = (until_ms > now).then_some((until_ms, multiplier));
                    dialog.alert = Some(Alert::Wrong);
                    dialog.first.clear();
                }
            }
        }
        let locked_secs = self.lockout_secs(now);
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let (title, width) = if removing {
            (t("applock.title_remove"), 356.0)
        } else {
            (t("applock.title_set"), 404.0)
        };
        let (out, closed) = modal::show_form(
            ctx,
            "zalor-app-lock",
            title,
            width,
            true,
            &mut *dialog,
            |ui, dialog| dialog.body(ui, locked_secs),
            |ui, dialog| dialog.footer(ui, locked_secs, busy),
        );
        if out.submit {
            self.submit_dialog(user, store);
        }
        if closed || out.cancel {
            self.dialog = None;
        }
        if locked_secs.is_some() || self.dialog.as_ref().is_some_and(|d| d.job.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// The dialog's button (`_handleOnSubmit`): set needs the two fields to agree; remove checks
    /// the current passcode against the vault (and its lockout).
    fn submit_dialog(&mut self, user: &str, store: &Arc<LockStore>) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        if dialog.job.is_some() {
            return;
        }
        if dialog.remove {
            let (Some(entry), true) = (store.get(user), is_well_formed(&dialog.first)) else {
                return;
            };
            if self.locked_out.is_some() {
                return;
            }
            let entry = entry.clone();
            let passcode = dialog.first.clone();
            let (tries, user) = (Arc::clone(&self.tries), user.to_owned());
            dialog.job = Some(spawn(move || {
                Job::Checked(tries::verify(&tries, &user, &entry, &passcode))
            }));
        } else {
            if !is_well_formed(&dialog.first) || !is_well_formed(&dialog.again) {
                return;
            }
            if dialog.first != dialog.again {
                dialog.alert = Some(Alert::Different);
                return;
            }
            let passcode = dialog.first.clone();
            dialog.job = Some(spawn(move || {
                Job::Derived(LockEntry::new(&passcode, fresh_salt()))
            }));
        }
    }
}

/// The lock screen when no passcode can be checked, for the file that holds it is damaged:
/// what happened, and the way out. Returns whether "Log out" was pressed.
fn damaged(ui: &mut Ui, name: &str, p: &theme::Palette) -> bool {
    let mut pressed = false;
    let scrolled = egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            // Below the logo where the window is short.
            let top = (ui.available_height() * 0.5 - 180.0).max(64.0);
            ui.add_space(top);
            ui.vertical_centered(|ui| {
                ui.set_max_width(ui.available_width().min(DAMAGED_WIDTH) - 2.0 * space::L);
                ui.label(
                    RichText::new(name)
                        .font(theme::semibold(text::HEADLINE))
                        .color(p.text),
                );
                ui.add_space(space::L);
                ui.label(
                    RichText::new(t("applock.damaged_title"))
                        .font(theme::semibold(text::TITLE))
                        .color(p.text),
                );
                ui.add_space(space::M);
                ui.label(RichText::new(t("applock.damaged_body")).color(p.text));
                ui.add_space(space::M);
                ui.label(RichText::new(t("applock.damaged_removes")).color(p.text_secondary));
                ui.add_space(space::XL);
                pressed = Button::primary(t("applock.logout")).show(ui).clicked();
                ui.add_space(space::XL);
            });
        });
    finger_scroll(ui, &scrolled);
    pressed
}

/// The widest the explanation of a damaged lock is set.
const DAMAGED_WIDTH: f32 = 480.0;

/// About what the Unlock button takes.
const UNLOCK_WIDTH: f32 = 100.0;

/// What the dialog's body asks for.
#[derive(Default)]
struct DialogOut {
    submit: bool,
    cancel: bool,
}

impl Dialog {
    fn body(&mut self, ui: &mut Ui, locked_secs: Option<u64>) {
        let p = theme::palette(ui);
        egui::Frame::new()
            .inner_margin(egui::Margin::same(pad::XL))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(if self.remove {
                        t("applock.heading_remove")
                    } else {
                        t("applock.heading_set")
                    })
                    .font(theme::semibold(text::BODY))
                    .color(p.text),
                );
                ui.add_space(space::L);
                let width = ui.available_width();
                if self.remove {
                    self.field(ui, 0, t("applock.label_enter"), t("applock.ph_new"), width);
                } else {
                    self.field(ui, 0, t("applock.label_new"), t("applock.ph_new"), width);
                    ui.add_space(space::M);
                    self.field(
                        ui,
                        1,
                        t("applock.label_verify"),
                        t("applock.ph_verify"),
                        width,
                    );
                }
                ui.add_space(space::S);
                if let Some(secs) = locked_secs {
                    crate::components::note::error(
                        ui,
                        format!("{} {}", t("applock.many_tries"), countdown_ms(secs)),
                    );
                } else if let Some(alert) = self.alert {
                    crate::components::note::error(
                        ui,
                        match alert {
                            Alert::Different => t("applock.different"),
                            Alert::Wrong => t("applock.wrong_dialog"),
                        },
                    );
                }
            });
    }

    fn footer(&mut self, ui: &mut Ui, locked_secs: Option<u64>, busy: bool) -> DialogOut {
        let mut out = DialogOut::default();
        let ready = !busy
            && locked_secs.is_none()
            && is_well_formed(&self.first)
            && (self.remove || is_well_formed(&self.again));
        let label = if self.remove {
            t("applock.btn_remove")
        } else {
            t("applock.btn_set")
        };
        let mut footer = Footer::new(label).enabled(ready);
        if self.remove {
            footer = footer.danger();
        }
        match footer.show(ui) {
            Some(Choice::Confirm) => out.submit = true,
            Some(Choice::Cancel) => out.cancel = true,
            None => {}
        }
        // Enter confirms, as `_onKeyPress` does when the button is enabled.
        if ready && ui.input(|i| i.key_pressed(Key::Enter)) {
            out.submit = true;
        }
        out
    }

    /// One masked field of four characters.
    fn field(&mut self, ui: &mut Ui, index: usize, label: &str, hint: &str, width: f32) {
        let p = theme::palette(ui);
        ui.label(
            RichText::new(label)
                .size(crate::theme::scaled(text::CAPTION))
                .color(p.text_secondary),
        );
        let value = if index == 0 {
            &mut self.first
        } else {
            &mut self.again
        };
        let response = TextField::new(label, value)
            .password()
            .char_limit(PASSCODE_LEN)
            .hint(hint)
            .style(FieldStyle::Filled)
            .width(width)
            .show(ui);
        if index == 0 && self.focus {
            response.request_focus();
            self.focus = false;
        }
        if response.changed() {
            self.alert = None;
        }
    }
}

#[cfg(test)]
mod tests;
