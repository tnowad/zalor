use super::*;
use std::sync::{Arc, Mutex, PoisonError};

fn store_with(user: &str, pin: &str) -> LockStore {
    let mut store = LockStore::default();
    store.set(user, LockEntry::with_iterations(pin, [3; SALT_LEN], 20));
    store
}

/// Waits for the background check, like frames would.
fn settle(lock: &mut AppLock) {
    // The count is synced to disk on the way, which a busy disk makes slow.
    for _ in 0..4000 {
        lock.poll_check(tries::now_ms());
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
    lock.submit("42", &entry);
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
        lock.submit("42", &entry);
        settle(&mut lock);
        assert!(lock.is_locked() && lock.wrong && lock.alert, "try {n}");
        assert!(lock.locked_out.is_none());
    }
    lock.input = "0000".into();
    lock.submit("42", &entry);
    settle(&mut lock);
    let (until, multiplier) = lock.locked_out.expect("locked out");
    assert_eq!(multiplier, 1);
    assert!(until - tries::now_ms() > 170_000 && until - tries::now_ms() <= 180_000);
    assert!(lock.input.is_empty(), "the field is cleared and disabled");
    // Nothing is accepted meanwhile, even the right passcode.
    lock.input = "1234".into();
    lock.submit("42", &entry);
    assert!(lock.check.is_none() && lock.is_locked());
    let secs = lock.lockout_secs(tries::now_ms()).expect("counting down");
    assert!((170..=180).contains(&secs));
    // When it ends the field works again.
    lock.locked_out = Some((tries::now_ms() - 1, 1));
    assert!(lock.lockout_secs(tries::now_ms()).is_none());
    assert!(lock.locked_out.is_none());
}

#[test]
fn a_malformed_passcode_is_not_submitted() {
    let store = store_with("42", "1234");
    let entry = store.get("42").cloned().expect("stored");
    let mut lock = AppLock::new(&LockStore::default());
    lock.lock_now("42", &store);
    lock.input = "12".into();
    lock.submit("42", &entry);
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
    d.first = "wxyz".into();
    d.again = "wxyv".into();
    lock.submit_dialog("42", &store);
    let d = lock.dialog.as_ref().expect("open");
    assert_eq!(d.alert, Some(Alert::Different));
    assert!(d.job.is_none());
    assert!(store.is_empty());
    // Matching passcodes derive a credential.
    let d = lock.dialog.as_mut().expect("open");
    d.again = "wxyz".into();
    lock.submit_dialog("42", &store);
    let rx = lock
        .dialog
        .as_mut()
        .and_then(|d| d.job.take())
        .expect("job");
    let Ok(Job::Derived(entry)) = rx.recv_timeout(Duration::from_secs(30)) else {
        panic!("no credential");
    };
    assert!(entry.matches("wxyz") && !entry.matches("wxyv"));
    assert_eq!(entry.iterations, zalor_model::app_lock::ITERATIONS);
    // The stored form never holds the passcode. It is letters past `f`: the salt is random and
    // written as hex, so digits could turn up in it by chance.
    Arc::make_mut(&mut store).set("42", entry);
    let json = serde_json::to_string(&*store).expect("serializes");
    assert!(!json.contains("wxyz"));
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

/// A phone whose prompt the test answers.
#[derive(Default)]
struct Phone(Mutex<PhoneState>);

#[derive(Default)]
struct PhoneState {
    biometric: Biometric,
    asked: Vec<u64>,
    passed: Option<u64>,
    front: bool,
    passcode: Vec<bool>,
}

impl Phone {
    fn state(&self) -> std::sync::MutexGuard<'_, PhoneState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Device for Phone {
    fn biometric(&self, _account: &str) -> Biometric {
        self.state().biometric
    }
    fn set_biometric(&self, _account: &str, on: bool) {
        self.state().biometric = if on { Biometric::On } else { Biometric::Off };
    }
    fn ask_biometric(&self, _account: &str, ticket: u64) -> bool {
        let mut state = self.state();
        if state.front {
            state.asked.push(ticket);
        }
        state.front
    }
    fn take_unlocked(&self) -> Option<u64> {
        self.state().passed.take()
    }
    fn hides_screen(&self) -> bool {
        true
    }
    fn set_hides_screen(&self, _on: bool) {}
    fn passcode_set(&self, set: bool) {
        self.state().passcode.push(set);
    }
    fn on_lock_screen(&self) -> bool {
        true
    }
    fn set_on_lock_screen(&self, _on: bool) {}
}

fn with_phone(store: &LockStore) -> (AppLock, Arc<Phone>) {
    let phone = Arc::new(Phone::default());
    let mut lock = AppLock::new(store);
    lock.device = Some(phone.clone());
    phone.state().biometric = Biometric::On;
    (lock, phone)
}

#[test]
fn the_prompt_shows_once_a_lock_and_only_its_answer_unlocks() {
    let store = store_with("42", "1234");
    let (mut lock, phone) = with_phone(&LockStore::default());
    lock.lock_now("42", &store);
    // Not in front: asked again later.
    lock.biometric("42");
    assert!(phone.state().asked.is_empty());
    phone.state().front = true;
    lock.biometric("42");
    lock.biometric("42");
    assert_eq!(phone.state().asked.len(), 1);
    let first = phone.state().asked[0];
    phone.state().passed = Some(first);
    lock.biometric("42");
    assert!(!lock.is_locked());
    // The next lock asks anew, and the old answer opens nothing.
    lock.lock_now("42", &store);
    phone.state().passed = Some(first);
    lock.biometric("42");
    assert!(lock.is_locked());
    assert_eq!(phone.state().asked.len(), 2);
}

#[test]
fn a_changed_enrolment_does_not_unlock() {
    let store = store_with("42", "1234");
    let (mut lock, phone) = with_phone(&LockStore::default());
    lock.lock_now("42", &store);
    phone.state().biometric = Biometric::Changed;
    phone.state().front = true;
    phone.state().passed = Some(lock.ticket);
    lock.biometric("42");
    assert!(lock.is_locked());
    assert!(phone.state().asked.is_empty());
}

#[test]
fn removing_the_passcode_turns_the_finger_off_and_tells_the_phone() {
    let store = store_with("42", "1234");
    let (mut lock, phone) = with_phone(&store);
    lock.sync(Who::SignedIn("42"), &store, 0.0);
    lock.sync(Who::SignedIn("42"), &store, 1.0);
    assert_eq!(phone.state().passcode, [true]);
    lock.sync(Who::SignedIn("42"), &LockStore::default(), 2.0);
    assert_eq!(phone.state().passcode, [true, false]);
    assert_eq!(phone.state().biometric, Biometric::Off);
}

#[test]
fn removing_the_passcode_forgets_the_key_even_with_no_finger_left() {
    let store = store_with("42", "1234");
    let (mut lock, phone) = with_phone(&store);
    lock.sync(Who::SignedIn("42"), &store, 0.0);
    phone.state().biometric = Biometric::Unavailable;
    lock.sync(Who::SignedIn("42"), &LockStore::default(), 1.0);
    assert_eq!(phone.state().biometric, Biometric::Off);
}

#[test]
fn a_restart_keeps_the_wait_and_removing_the_passcode_ends_it() {
    let dir = std::env::temp_dir().join(format!("zalor-lock-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = store_with("42", "1234");
    let entry = store.get("42").cloned().expect("stored");
    let start = || {
        let mut lock = AppLock::new(&store);
        let kept = Tries::open(dir.join(tries::FILE), tries::now_ms());
        lock.tries = Arc::new(Mutex::new(kept));
        lock.sync(Who::SignedIn("42"), &store, 0.0);
        lock
    };
    for _ in 0..6 {
        let mut lock = start();
        lock.input = "0000".into();
        lock.submit("42", &entry);
        settle(&mut lock);
    }
    let mut lock = start();
    lock.follow("42");
    assert!(lock.lockout_secs(tries::now_ms()).is_some());
    lock.sync(Who::SignedIn("42"), &LockStore::default(), 1.0);
    let mut lock = start();
    lock.follow("42");
    assert!(lock.lockout_secs(tries::now_ms()).is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}
