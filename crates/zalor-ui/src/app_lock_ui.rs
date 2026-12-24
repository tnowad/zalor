//! App lock, the official client's "Zalo Lock" (`docs/re/app-lock.md`): the lock screen that
//! replaces the whole window, the passcode dialogs of Settings and the lock shortcut.
//!
//! After `compact-app-pc`'s `app-lock` screen (class `N`, @14720800+), the "set / remove
//! passcode" popup (class `S`, @4152500+) and `_initAppLock` / `_initPassCode` (@5686300+). The
//! credential and the lockout rules are in [`zalor_model::app_lock`]; this module owns the
//! state of the screen and the dialogs. Locking keeps the connection and the model running (as
//! the original does); only what is drawn is replaced, and notifications read [`is_locked`] to
//! hide their text (`STR_PASS_CODE_NOTIFY_MESSAGE`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{Align, Color32, Context, Id, Key, Layout, RichText, Sense, Ui, vec2};
use zalor_model::State;
use zalor_model::app_lock::{
    LockEntry, LockStore, Lockout, PASSCODE_LEN, SALT_LEN, Verdict, countdown_hms, countdown_ms,
    is_well_formed, remaining_secs,
};

use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog, Footer};
use crate::components::scroll::finger_scroll;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::toast::Toast;
use crate::i18n::{t, tf};
use crate::tokens::{space, text};
use crate::{avatar, brand, input_mode, modal, theme};

/// Whether the window is locked now. Read by the notifier, the tray and the desktop search to
/// hide their content; written only by [`AppLock`].
static LOCKED: AtomicBool = AtomicBool::new(false);

/// The app is locked: notifications say only "You have a new message", the tray lists no
/// conversations and the desktop search finds nothing.
pub fn is_locked() -> bool {
    LOCKED.load(Ordering::Relaxed)
}

/// Counts a stored passcode as locked before there is a window to say so: for a platform whose
/// notifications start before its first frame. [`AppLock`] takes over from there.
pub fn cover_from_start(store: &LockStore) {
    publish(!store.is_empty());
}

/// Tells the rest of the process (notifier, tray, search). Tests skip it: they run in parallel in
/// one process and the flag is global.
fn publish(locked: bool) {
    #[cfg(not(test))]
    LOCKED.store(locked, Ordering::Relaxed);
    #[cfg(test)]
    let _ = locked;
}

/// What the lock screen asks the app for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockAction {
    /// The user confirmed "Log out" (the way out when the passcode is forgotten).
    Logout,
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
    /// A passcode was stored when the app started and the account is not known yet.
    awaiting: bool,
    started: Option<f64>,
    /// Shared with the checking job; the screen keeps its own copy of the end of the lock.
    lockout: Arc<Mutex<Lockout>>,
    locked_out: Option<(i64, u32)>,
    input: String,
    /// The red border (`alert` class) and the "wrong passcode" line.
    alert: bool,
    wrong: bool,
    check: Option<Receiver<Verdict>>,
    dialog: Option<Dialog>,
    logout_confirm: bool,
    /// The window just locked: the passcode field takes the keyboard from whatever had it.
    grab_focus: bool,
    toast: Toast,
}

/// The "Do you want to log out?" question, of the lock screen and the expired-session prompt.
pub(crate) fn confirm_logout(ctx: &egui::Context, id: &str) -> Option<Choice> {
    ConfirmDialog::new(id, t("applock.logout"), t("applock.logout_yes"))
        .cancel_label(t("applock.logout_no"))
        .width(360.0)
        .danger()
        .show(ctx, |ui| {
            ui.label(t("applock.logout_confirm"));
        })
        .0
}

impl AppLock {
    /// At start a stored passcode locks the window (`_initAppLock(!0, 0)`) as soon as the account
    /// it belongs to is known; until then the window is covered.
    pub fn new(store: &LockStore) -> Self {
        let awaiting = !store.is_empty();
        let lock = Self {
            locked: awaiting,
            awaiting,
            started: None,
            lockout: Arc::new(Mutex::new(Lockout::default())),
            locked_out: None,
            input: String::new(),
            alert: false,
            wrong: false,
            check: None,
            dialog: None,
            logout_confirm: false,
            grab_focus: true,
            toast: Toast::default(),
        };
        publish(lock.locked);
        lock
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Whether the lock screen's "Log out?" question is open.
    #[cfg(any(target_os = "android", target_arch = "wasm32", test))]
    pub(crate) fn asking_logout(&self) -> bool {
        self.logout_confirm
    }

    fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
        publish(locked);
        self.input.clear();
        self.alert = false;
        self.wrong = false;
        self.check = None;
        self.logout_confirm = false;
        if locked {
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
        let started = *self.started.get_or_insert(time);
        match who {
            Who::SignedIn(user) => {
                let has = store.get(user).is_some();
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

    // ---- unlocking ----------------------------------------------------------------------

    /// Starts checking the typed passcode (`_handleOnSubmit`).
    fn submit(&mut self, entry: &LockEntry) {
        if self.check.is_some() || self.locked_out.is_some() || !is_well_formed(&self.input) {
            return;
        }
        let entry = entry.clone();
        let passcode = self.input.clone();
        let lockout = Arc::clone(&self.lockout);
        self.check = Some(spawn(move || {
            lockout
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .verify(&entry, &passcode, now_ms())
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
        let now = now_ms();
        self.poll_check(now);
        let p = theme::palette(ui);
        let mut action = None;
        let secs = self.lockout_secs(now);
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
                        Color32::WHITE,
                    );
                }
                let (Some(entry), Some(account)) = (entry, state.account()) else {
                    return;
                };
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
                            field = self.input_row(ui, entry, secs.is_some());
                            ui.add_space(space::M);
                            self.alert_line(ui, secs, p);
                            // At the foot of the window where there is room.
                            let link = input_mode::target(ui.ctx(), 24.0);
                            let gap = ui.available_height() - link - space::XL;
                            ui.add_space(gap.max(space::XL));
                            if Button::text(t("applock.logout")).show(ui).clicked() {
                                self.logout_confirm = true;
                            }
                        });
                    });
                finger_scroll(ui, &scrolled);
            });
        if self.logout_confirm {
            match confirm_logout(ui.ctx(), "zalor-lock-logout-confirm") {
                Some(Choice::Confirm) => {
                    self.logout_confirm = false;
                    action = Some(LockAction::Logout);
                }
                Some(Choice::Cancel) => self.logout_confirm = false,
                None => {}
            }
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

    /// The passcode field with the "Unlock" button beside it. Returns the field's id while it
    /// takes input.
    fn input_row(&mut self, ui: &mut Ui, entry: &LockEntry, locked_out: bool) -> Option<Id> {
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
            self.submit(entry);
        }
        id
    }

    /// The line under the field: the lockout and its countdown, or "Wrong passcode".
    fn alert_line(&self, ui: &mut Ui, secs: Option<u64>, p: &theme::Palette) {
        if let Some(secs) = secs {
            ui.label(RichText::new(t("applock.many_tries")).color(p.error));
            ui.label(
                RichText::new(countdown_hms(secs))
                    .font(theme::semibold(22.0))
                    .color(p.error),
            );
        } else if self.wrong {
            ui.label(RichText::new(t("applock.wrong")).color(p.error));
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
        let now = now_ms();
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
        let (out, closed) = modal::show(ctx, "zalor-app-lock", title, width, true, |ui| {
            dialog.body(ui, locked_secs, busy)
        });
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
            let lockout = Arc::clone(&self.lockout);
            dialog.job = Some(spawn(move || {
                Job::Checked(
                    lockout
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .verify(&entry, &passcode, now_ms()),
                )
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

/// About what the Unlock button takes.
const UNLOCK_WIDTH: f32 = 100.0;

/// What the dialog's body asks for.
#[derive(Default)]
struct DialogOut {
    submit: bool,
    cancel: bool,
}

impl Dialog {
    fn body(&mut self, ui: &mut Ui, locked_secs: Option<u64>, busy: bool) -> DialogOut {
        let p = theme::palette(ui);
        let mut out = DialogOut::default();
        egui::Frame::new()
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(if self.remove {
                        t("applock.heading_remove")
                    } else {
                        t("applock.heading_set")
                    })
                    .font(theme::semibold(14.0))
                    .color(p.text),
                );
                ui.add_space(12.0);
                let width = ui.available_width();
                if self.remove {
                    self.field(ui, 0, t("applock.label_enter"), t("applock.ph_new"), width);
                } else {
                    self.field(ui, 0, t("applock.label_new"), t("applock.ph_new"), width);
                    ui.add_space(8.0);
                    self.field(
                        ui,
                        1,
                        t("applock.label_verify"),
                        t("applock.ph_verify"),
                        width,
                    );
                }
                ui.add_space(6.0);
                if let Some(secs) = locked_secs {
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            t("applock.many_tries"),
                            countdown_ms(secs)
                        ))
                        .color(p.error),
                    );
                } else if let Some(alert) = self.alert {
                    ui.label(
                        RichText::new(match alert {
                            Alert::Different => t("applock.different"),
                            Alert::Wrong => t("applock.wrong_dialog"),
                        })
                        .color(p.error),
                    );
                }
                ui.add_space(12.0);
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
            });
        out
    }

    /// One masked field of four characters.
    fn field(&mut self, ui: &mut Ui, index: usize, label: &str, hint: &str, width: f32) {
        let p = theme::palette(ui);
        ui.label(
            RichText::new(label)
                .size(text::CAPTION)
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
mod tests {
    use super::*;

    fn store_with(user: &str, pin: &str) -> LockStore {
        let mut store = LockStore::default();
        store.set(user, LockEntry::with_iterations(pin, [3; SALT_LEN], 20));
        store
    }

    /// Waits for the background check, like frames would.
    fn settle(lock: &mut AppLock) {
        for _ in 0..200 {
            lock.poll_check(now_ms());
            if lock.check.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the check did not finish");
    }

    #[test]
    fn a_stored_passcode_locks_at_start_once_the_account_is_known() {
        let store = store_with("42", "1234");
        let mut lock = AppLock::new(&store);
        assert!(lock.is_locked(), "covered from the first frame");
        lock.sync(Who::Unknown, &store, 0.0);
        assert!(lock.is_locked());
        lock.sync(Who::SignedIn("42"), &store, 0.5);
        assert!(lock.is_locked());
        // Another account without a passcode is not locked.
        let mut other = AppLock::new(&store);
        other.sync(Who::SignedIn("43"), &store, 0.5);
        assert!(!other.is_locked());
    }

    #[test]
    fn no_passcode_means_no_lock() {
        let store = LockStore::default();
        let mut lock = AppLock::new(&store);
        assert!(!lock.is_locked());
        lock.sync(Who::SignedIn("42"), &store, 0.0);
        assert!(!lock.is_locked());
        assert!(!lock.lock_now("42", &store), "the shortcut asks to set one");
    }

    #[test]
    fn the_start_cover_ends_at_the_login_screen_or_after_a_wait() {
        let store = store_with("42", "1234");
        let mut lock = AppLock::new(&store);
        lock.sync(Who::LoginScreen, &store, 0.0);
        assert!(!lock.is_locked());
        let mut lock = AppLock::new(&store);
        lock.sync(Who::Unknown, &store, 10.0);
        assert!(lock.is_locked());
        lock.sync(Who::Unknown, &store, 10.0 + AWAIT_SECS + 1.0);
        assert!(!lock.is_locked());
        // A session that takes longer to restore than that still comes up locked.
        lock.sync(Who::SignedIn("42"), &store, 100.0);
        assert!(lock.is_locked());
    }

    #[test]
    fn the_shortcut_locks_and_the_right_passcode_unlocks() {
        let store = store_with("42", "1234");
        let entry = store.get("42").cloned().expect("stored");
        let mut lock = AppLock::new(&LockStore::default());
        assert!(lock.lock_now("42", &store));
        assert!(lock.is_locked());
        lock.input = "1234".into();
        lock.submit(&entry);
        settle(&mut lock);
        assert!(!lock.is_locked());
    }

    #[test]
    fn a_wrong_passcode_shows_the_message_and_six_lock_out() {
        let store = store_with("42", "1234");
        let entry = store.get("42").cloned().expect("stored");
        let mut lock = AppLock::new(&LockStore::default());
        lock.lock_now("42", &store);
        for n in 1..=5 {
            lock.input = "0000".into();
            lock.submit(&entry);
            settle(&mut lock);
            assert!(lock.is_locked() && lock.wrong && lock.alert, "try {n}");
            assert!(lock.locked_out.is_none());
        }
        lock.input = "0000".into();
        lock.submit(&entry);
        settle(&mut lock);
        let (until, multiplier) = lock.locked_out.expect("locked out");
        assert_eq!(multiplier, 1);
        assert!(until - now_ms() > 170_000 && until - now_ms() <= 180_000);
        assert!(lock.input.is_empty(), "the field is cleared and disabled");
        // Nothing is accepted meanwhile, even the right passcode.
        lock.input = "1234".into();
        lock.submit(&entry);
        assert!(lock.check.is_none() && lock.is_locked());
        let secs = lock.lockout_secs(now_ms()).expect("counting down");
        assert!((170..=180).contains(&secs));
        // When it ends the field works again.
        lock.locked_out = Some((now_ms() - 1, 1));
        assert!(lock.lockout_secs(now_ms()).is_none());
        assert!(lock.locked_out.is_none());
    }

    #[test]
    fn a_malformed_passcode_is_not_submitted() {
        let store = store_with("42", "1234");
        let entry = store.get("42").cloned().expect("stored");
        let mut lock = AppLock::new(&LockStore::default());
        lock.lock_now("42", &store);
        lock.input = "12".into();
        lock.submit(&entry);
        assert!(lock.check.is_none());
    }

    #[test]
    fn removing_the_passcode_elsewhere_unlocks() {
        let store = store_with("42", "1234");
        let mut lock = AppLock::new(&store);
        lock.sync(Who::SignedIn("42"), &store, 0.0);
        assert!(lock.is_locked());
        lock.sync(Who::SignedIn("42"), &LockStore::default(), 1.0);
        assert!(!lock.is_locked());
    }

    #[test]
    fn the_set_dialog_wants_two_matching_passcodes() {
        let mut store = Arc::new(LockStore::default());
        let mut lock = AppLock::new(&store);
        lock.open_dialog("42", &store);
        let d = lock.dialog.as_mut().expect("open");
        assert!(!d.remove);
        d.first = "1234".into();
        d.again = "1235".into();
        lock.submit_dialog("42", &store);
        let d = lock.dialog.as_ref().expect("open");
        assert_eq!(d.alert, Some(Alert::Different));
        assert!(d.job.is_none());
        assert!(store.is_empty());
        // Matching passcodes derive a credential.
        let d = lock.dialog.as_mut().expect("open");
        d.again = "1234".into();
        lock.submit_dialog("42", &store);
        let rx = lock
            .dialog
            .as_mut()
            .and_then(|d| d.job.take())
            .expect("job");
        let Ok(Job::Derived(entry)) = rx.recv_timeout(Duration::from_secs(30)) else {
            panic!("no credential");
        };
        assert!(entry.matches("1234") && !entry.matches("1235"));
        assert_eq!(entry.iterations, zalor_model::app_lock::ITERATIONS);
        // The stored form never holds the passcode.
        Arc::make_mut(&mut store).set("42", entry);
        let json = serde_json::to_string(&*store).expect("serializes");
        assert!(!json.contains("1234"));
    }

    #[test]
    fn the_remove_dialog_checks_the_current_passcode_against_the_lockout() {
        let store = Arc::new(store_with("42", "1234"));
        let mut lock = AppLock::new(&LockStore::default());
        lock.open_dialog("42", &store);
        assert!(lock.dialog.as_ref().expect("open").remove);
        for n in 0..5 {
            lock.dialog.as_mut().expect("open").first = "9999".into();
            lock.submit_dialog("42", &store);
            let rx = lock
                .dialog
                .as_mut()
                .and_then(|d| d.job.take())
                .expect("job");
            let Ok(Job::Checked(verdict)) = rx.recv_timeout(Duration::from_secs(30)) else {
                panic!("no verdict");
            };
            assert_eq!(verdict, Verdict::Wrong, "try {n}");
        }
        lock.dialog.as_mut().expect("open").first = "9999".into();
        lock.submit_dialog("42", &store);
        let rx = lock
            .dialog
            .as_mut()
            .and_then(|d| d.job.take())
            .expect("job");
        let Ok(Job::Checked(Verdict::Locked { multiplier: 1, .. })) =
            rx.recv_timeout(Duration::from_secs(30))
        else {
            panic!("not locked out");
        };
    }

    /// The lock screen as drawn frame after frame.
    struct Screen {
        ctx: Context,
        state: State,
        entry: LockEntry,
        time: f64,
    }

    impl Screen {
        fn new() -> Self {
            let ctx = Context::default();
            crate::fonts::install(&ctx);
            let mut state = State::new();
            state.apply(zalor_model::ClientEvent::LoggedIn(zalor_model::Account {
                user_id: zalor_model::UserId::new("42"),
                display_name: "Lan".into(),
                phone: None,
                avatar_url: None,
            }));
            let entry = LockEntry::with_iterations("1234", [3; SALT_LEN], 20);
            Self {
                ctx,
                state,
                entry,
                time: 0.0,
            }
        }

        fn frame(&mut self, lock: &mut AppLock, events: Vec<egui::Event>) {
            self.time += 0.05;
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(800.0, 600.0),
                )),
                time: Some(self.time),
                ..Default::default()
            };
            let (state, entry) = (&self.state, &self.entry);
            let mut output = self.ctx.run_ui(input, |ui| {
                lock.screen(ui, state, Some(entry));
            });
            output.textures_delta.clear();
        }

        fn press(&mut self, lock: &mut AppLock, key: Key, modifiers: egui::Modifiers) {
            for pressed in [true, false] {
                self.frame(
                    lock,
                    vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    }],
                );
            }
        }

        fn typed(&mut self, lock: &mut AppLock, text: &str) {
            self.frame(lock, vec![egui::Event::Text(text.to_owned())]);
        }

        fn focused(&self) -> Option<Id> {
            self.ctx.memory(egui::Memory::focused)
        }
    }

    fn locked_screen() -> (Screen, AppLock) {
        let mut screen = Screen::new();
        let mut lock = AppLock::new(&LockStore::default());
        assert!(lock.lock_now("42", &store_with("42", "1234")));
        screen.frame(&mut lock, vec![]);
        screen.frame(&mut lock, vec![]);
        (screen, lock)
    }

    #[test]
    fn typing_after_locking_goes_to_the_passcode_even_if_something_else_had_the_keyboard() {
        let mut screen = Screen::new();
        let mut lock = AppLock::new(&LockStore::default());
        let behind = Id::unique("behind");
        screen.ctx.memory_mut(|m| m.request_focus(behind));
        assert!(lock.lock_now("42", &store_with("42", "1234")));
        screen.frame(&mut lock, vec![]);
        assert_ne!(screen.focused(), Some(behind));
        screen.typed(&mut lock, "12");
        assert_eq!(lock.input, "12");
    }

    #[test]
    fn tab_reaches_unlock_and_log_out_and_comes_back() {
        let (mut screen, mut lock) = locked_screen();
        let field = screen.focused().expect("the passcode field");
        screen.typed(&mut lock, "1234");
        let mut seen = vec![field];
        for _ in 0..6 {
            screen.press(&mut lock, Key::Tab, egui::Modifiers::NONE);
            let now = screen.focused().expect("something on the lock screen");
            if !seen.contains(&now) {
                seen.push(now);
            }
        }
        assert_eq!(seen.len(), 3, "the field, Unlock and Log out");
        // Backwards too.
        for _ in 0..3 {
            screen.press(&mut lock, Key::Tab, egui::Modifiers::SHIFT);
            assert!(seen.contains(&screen.focused().expect("focus")));
        }
    }

    #[test]
    fn enter_unlocks_and_log_out_asks_first() {
        let (mut screen, mut lock) = locked_screen();
        screen.typed(&mut lock, "1234");
        screen.press(&mut lock, Key::Enter, egui::Modifiers::NONE);
        for _ in 0..200 {
            if !lock.is_locked() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            screen.frame(&mut lock, vec![]);
        }
        assert!(!lock.is_locked());

        // Log out from the keyboard opens the question; one key press never logs out.
        let (mut screen, mut lock) = locked_screen();
        screen.press(&mut lock, Key::Tab, egui::Modifiers::NONE);
        screen.press(&mut lock, Key::Enter, egui::Modifiers::NONE);
        assert!(lock.logout_confirm, "asked");
        screen.press(&mut lock, Key::Escape, egui::Modifiers::NONE);
        screen.frame(&mut lock, vec![]);
        assert!(!lock.logout_confirm);
        screen.typed(&mut lock, "7");
        assert_eq!(lock.input, "7", "the keyboard is back in the field");
    }

    #[test]
    fn the_key_is_named_for_the_platform() {
        let ctx = Context::default();
        ctx.set_os(egui::os::OperatingSystem::Mac);
        assert_eq!(cmd_name(&ctx), "Cmd");
        ctx.set_os(egui::os::OperatingSystem::Nix);
        assert_eq!(cmd_name(&ctx), "Ctrl");
    }
}
