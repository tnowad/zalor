//! The lock after a time without use, in the whole app with a made-up clock.

use std::time::Duration;

use egui::{Context, Event, Pos2, RawInput, ViewportId};
use zalor_model::app_lock::{LockEntry, LockStore};

use super::UiApp;
use crate::idle_lock::{self, MADE_UP_NOW};
use crate::ui_tests::perf_tests::model_with;

const MIN: i64 = 60_000;

struct Window {
    ctx: Context,
    app: UiApp,
}

impl Window {
    fn new() -> Self {
        MADE_UP_NOW.set(Some(0));
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let (model, _commands) = model_with(20);
        let mut app = UiApp::new(model);
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        app.app_prefs.app_lock = std::sync::Arc::new(store);
        app.app_prefs.lock_after_idle = 5;
        Self { ctx, app }
    }

    /// A frame at `now` with `events`.
    fn frame(&mut self, now: i64, events: Vec<Event>) {
        MADE_UP_NOW.set(Some(now));
        #[allow(clippy::cast_precision_loss, reason = "a test's small times")]
        let input = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            time: Some(now as f64 / 1000.0),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| self.app.draw(ui));
        output.textures_delta.clear();
    }

    /// The frames it takes to open.
    fn settle(&mut self, now: i64) {
        for _ in 0..20 {
            self.frame(now, Vec::new());
        }
    }
}

fn moved(x: f32) -> Vec<Event> {
    vec![Event::PointerMoved(Pos2::new(x, 10.0))]
}

#[test]
fn it_locks_after_the_time_without_use() {
    let mut w = Window::new();
    w.settle(0);
    w.frame(4 * MIN, moved(1.0));
    w.frame(8 * MIN, Vec::new());
    assert!(!w.app.lock.is_locked());
    w.frame(9 * MIN, Vec::new());
    assert!(w.app.lock.is_locked());
    assert!(crate::app_lock_ui::is_locked());
}

#[test]
fn input_that_comes_after_a_sleep_does_not_keep_it_open() {
    let mut w = Window::new();
    w.settle(0);
    w.frame(90 * MIN, moved(2.0));
    assert!(w.app.lock.is_locked());
}

/// Closed to the tray or the computer just woken: notifications must not show the text.
#[test]
fn what_hides_behind_the_lock_does_so_when_it_is_due_without_a_frame() {
    let mut w = Window::new();
    w.settle(0);
    assert!(!crate::app_lock_ui::is_locked());
    MADE_UP_NOW.set(Some(5 * MIN));
    assert!(crate::app_lock_ui::is_locked());
}

/// One timer for the moment the lock is due, no polling: with nothing else drawn, the lock's
/// own request is what is left.
#[test]
fn an_idle_window_asks_to_be_woken_when_the_lock_is_due() {
    let ctx = Context::default();
    let mut lock = crate::app_lock_ui::AppLock::new(&LockStore::default());
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    let mut delay = |now: i64| {
        MADE_UP_NOW.set(Some(now));
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            lock.follow_idle(ui.ctx(), Some("me"), &store, 5, false);
        });
        output.textures_delta.clear();
        output.viewport_output[&ViewportId::ROOT].repaint_delay
    };
    // A new context draws a few frames by itself.
    for _ in 0..3 {
        delay(0);
    }
    let next = delay(MIN);
    assert!(
        next > Duration::from_secs(239) && next <= Duration::from_secs(240),
        "{next:?}"
    );
}

#[test]
fn off_or_without_a_passcode_it_does_nothing() {
    let mut w = Window::new();
    w.app.app_prefs.lock_after_idle = 0;
    w.settle(0);
    w.frame(600 * MIN, Vec::new());
    assert!(!w.app.lock.is_locked());
    w.app.app_prefs.lock_after_idle = 1;
    w.app.app_prefs.app_lock = std::sync::Arc::default();
    w.settle(600 * MIN);
    w.frame(700 * MIN, Vec::new());
    assert!(!w.app.lock.is_locked());
}

/// Every window's pass starts with the same listener, so a popout's input counts.
#[test]
fn input_in_another_window_counts() {
    MADE_UP_NOW.set(Some(0));
    let ctx = Context::default();
    let watch = idle_lock::Shared::default();
    idle_lock::listen(&ctx, watch.clone());
    idle_lock::locked(&watch).follow(0, 5 * MIN, false);
    MADE_UP_NOW.set(Some(4 * MIN));
    let popout = ViewportId::from_hash_of("popout");
    let mut input = RawInput {
        viewport_id: popout,
        events: moved(3.0),
        ..Default::default()
    };
    input
        .viewports
        .insert(popout, egui::ViewportInfo::default());
    let mut output = ctx.run_ui(input, |_| {});
    output.textures_delta.clear();
    assert_eq!(idle_lock::locked(&watch).deadline(), Some(9 * MIN));
}

#[test]
fn a_running_call_is_not_locked_away() {
    let mut w = Window::new();
    w.app
        .model
        .lock()
        .apply(zalor_model::ClientEvent::CallStarted {
            call_id: 5,
            conv: zalor_model::ConvId::new("u:u1"),
            peer: zalor_model::UserId::new("u1"),
            video: false,
        });
    assert!(w.app.model.lock().state().call().is_some());
    w.settle(0);
    // The timer comes while the call goes on.
    w.frame(5 * MIN + 500, Vec::new());
    w.frame(10 * MIN, Vec::new());
    assert!(!w.app.lock.is_locked());
    assert!(!crate::app_lock_ui::is_locked());
}

/// Ringing that nobody answers, however often, leaves the time as it was.
#[test]
fn an_unanswered_ring_does_not_put_it_off() {
    let mut w = Window::new();
    w.settle(0);
    w.app
        .model
        .lock()
        .apply(zalor_model::ClientEvent::CallIncoming {
            call_id: 6,
            conv: zalor_model::ConvId::new("u:u1"),
            peer: zalor_model::UserId::new("u1"),
            peer_name: String::new(),
            video: false,
        });
    assert!(w.app.model.lock().state().call().is_some());
    w.frame(4 * MIN + 50_000, Vec::new());
    w.app
        .model
        .lock()
        .apply(zalor_model::ClientEvent::CallEnded {
            call_id: Some(6),
            conv: zalor_model::ConvId::new("u:u1"),
            peer: zalor_model::UserId::new("u1"),
            outgoing: false,
            video: false,
            outcome: zalor_model::CallOutcome::Missed,
            duration_s: 0,
            ts: zalor_model::Timestamp(1),
        });
    assert!(w.app.model.lock().state().call().is_none());
    w.frame(5 * MIN, Vec::new());
    assert!(w.app.lock.is_locked());
}
