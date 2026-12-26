use std::sync::mpsc::Receiver;

use egui::{Event, PointerButton, Pos2, Theme, Vec2, pos2, vec2};
use zalor_model::app_lock::{LockEntry, LockStore};
use zalor_model::{
    ClientEvent, Command, ConvId, IncomingMessage, ListEvent, MessageBody, MsgId, Timestamp, UserId,
};

use super::*;
use crate::app_lock_ui::{self, AppLock};
use crate::app_prefs::{AppPrefs, ThemeChoice};
use crate::idle_lock::MADE_UP_NOW;
use crate::model::SharedModel;
use crate::ui_tests::perf_tests::{big_conv, model_with};
use crate::ui_tests::support::texts;

const SECRET: &str = "dong tin rieng tu";
const MIN: i64 = 60_000;

struct Surface {
    ctx: egui::Context,
    core: SurfaceCore,
    prefs: HostPrefs,
    time: f64,
}

/// A model with a chat whose newest message is [`SECRET`], unread.
fn model() -> (SharedModel, Receiver<Command>) {
    let (model, commands) = model_with(20);
    model
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    // The main window is elsewhere.
    model.lock().state_mut().close_conversation();
    arrive(&model, 1);
    let _ = commands.try_iter().count();
    (model, commands)
}

fn arrive(model: &SharedModel, n: i64) {
    arrive_at(model, &big_conv(), n);
}

fn arrive_at(model: &SharedModel, conv: &ConvId, n: i64) {
    model.lock().apply(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: IncomingMessage {
            server_id: MsgId::new(format!("new{n}")),
            local_id: None,
            sender: UserId::new("u1"),
            ts: Timestamp(1_800_000_000_000 + n),
            body: MessageBody::Text(SECRET.into()),
            reactions: zalor_model::Reactions::default(),
        },
    });
}

fn unread(model: &SharedModel) -> u32 {
    let core = model.lock();
    core.state().conversation(&big_conv()).unwrap().unread
}

fn surface(model: &SharedModel, prefs: &HostPrefs) -> Surface {
    Surface {
        ctx: egui::Context::default(),
        core: SurfaceCore::new(model.clone(), big_conv(), prefs.clone()),
        prefs: prefs.clone(),
        time: 0.0,
    }
}

impl Surface {
    fn frame(&mut self, events: Vec<Event>, in_front: bool) -> (Shown, Vec<String>) {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, size())),
            time: Some(self.time),
            ..Default::default()
        };
        let mut shown = None;
        let core = &mut self.core;
        let mut output = self
            .ctx
            .run_ui(input, |ui| shown = Some(core.frame(ui, in_front)));
        output.textures_delta.clear();
        (shown.expect("drawn"), texts(&output))
    }

    /// The last of a few frames, the chat's rows measured.
    fn settled(&mut self) -> (Shown, Vec<String>) {
        for _ in 0..3 {
            self.frame(Vec::new(), false);
        }
        self.frame(Vec::new(), false)
    }
}

fn size() -> Vec2 {
    vec2(420.0, 760.0)
}

fn published(prefs: &AppPrefs) -> HostPrefs {
    let host = HostPrefs::default();
    host.publish(prefs);
    host
}

/// What the window with the lock screen does at its start.
fn says_unlocked() {
    app_lock_ui::cover_from_start(&LockStore::default());
}

fn passcode() -> LockStore {
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [7; 16], 1));
    store
}

fn has_secret(texts: &[String]) -> bool {
    texts.iter().any(|t| t.contains(SECRET))
}

fn assert_nothing(got: &(Shown, Vec<String>), why: Blocked) {
    assert_eq!(got.0, Shown::Blank(why));
    assert_eq!(got.1, Vec::<String>::new());
}

#[test]
fn the_chat_shows_and_is_read_only_in_front() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    let (shown, texts) = surface.settled();
    assert_eq!(shown, Shown::Chat);
    assert!(has_secret(&texts), "{texts:?}");
    assert_eq!(unread(&model), 1);
    assert_eq!(model.lock().state().active(), None);
    surface.frame(Vec::new(), true);
    assert_eq!(unread(&model), 0);
    surface.core.out_of_sight();
    arrive(&model, 2);
    assert_eq!(unread(&model), 1);
}

#[test]
fn nothing_is_drawn_before_the_settings_and_the_lock_are_known() {
    let (model, _commands) = model();
    let mut early = surface(&model, &published(&AppPrefs::default()));
    // Nothing has said yet whether the app is locked.
    assert_nothing(&early.frame(Vec::new(), true), Blocked::NotReady);
    says_unlocked();
    let host = HostPrefs::default();
    let mut without = surface(&model, &host);
    assert_nothing(&without.frame(Vec::new(), true), Blocked::NotReady);
    assert_eq!(unread(&model), 1);
}

#[test]
fn a_locked_app_shows_nothing_and_reads_nothing() {
    app_lock_ui::cover_from_start(&passcode());
    let (model, commands) = model();
    let prefs = AppPrefs {
        app_lock: std::sync::Arc::new(passcode()),
        ..AppPrefs::default()
    };
    let mut surface = surface(&model, &published(&prefs));
    for _ in 0..3 {
        assert_nothing(&surface.frame(Vec::new(), true), Blocked::Locked);
    }
    assert_eq!(unread(&model), 1);
    let asked: Vec<Command> = commands.try_iter().collect();
    assert!(
        !asked
            .iter()
            .any(|c| matches!(c, Command::MarkRead { .. } | Command::LoadHistory { .. })),
        "{asked:?}"
    );
}

#[test]
fn making_a_surface_does_not_change_the_lock() {
    let (model, _commands) = model();
    let with_passcode = published(&AppPrefs {
        app_lock: std::sync::Arc::new(passcode()),
        ..AppPrefs::default()
    });
    app_lock_ui::cover_from_start(&passcode());
    surface(&model, &with_passcode).frame(Vec::new(), true);
    assert!(app_lock_ui::is_locked(), "a surface unlocked the app");
    says_unlocked();
    surface(&model, &with_passcode).frame(Vec::new(), true);
    assert!(!app_lock_ui::is_locked(), "a surface locked the app");
    // Nor can its lock be told to.
    let mut follower = AppLock::follower();
    assert!(follower.lock_now("me", &passcode()));
    follower.sync(app_lock_ui::Who::SignedIn("me"), &passcode(), 0.0);
    assert!(!app_lock_ui::is_locked());
}

#[test]
fn a_hidden_chat_or_an_unknown_hidden_list_shows_nothing() {
    says_unlocked();
    let (withheld, _commands) = model_with(20);
    arrive(&withheld, 1);
    let prefs = published(&AppPrefs::default());
    withheld
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenPending));
    assert!(withheld.lock().state().hidden_withheld());
    let mut early = surface(&withheld, &prefs);
    assert_nothing(&early.frame(Vec::new(), true), Blocked::Withheld);
    let (model, _commands) = model();
    model
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
    let mut surface = surface(&model, &prefs);
    assert_nothing(&surface.frame(Vec::new(), true), Blocked::Hidden);
    assert!(Blocked::Hidden.closes() && !Blocked::Withheld.closes());
    assert_eq!(unread(&model), 1);
}

#[test]
fn locking_or_hiding_while_shown_blanks_the_next_frame() {
    for lock in [true, false] {
        says_unlocked();
        let (model, _commands) = model();
        let mut surface = surface(&model, &published(&AppPrefs::default()));
        surface.settled();
        surface.frame(Vec::new(), true);
        assert_eq!(unread(&model), 0);
        let why = if lock {
            app_lock_ui::cover_from_start(&passcode());
            Blocked::Locked
        } else {
            model
                .lock()
                .apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
            Blocked::Hidden
        };
        assert_nothing(&surface.frame(Vec::new(), true), why);
        assert!(why.closes());
        arrive(&model, 2);
        assert_eq!(unread(&model), 1, "still read after {why:?}");
    }
}

#[test]
fn the_first_frame_has_the_stored_theme_and_mutes_and_follows_changes() {
    says_unlocked();
    let (model, _commands) = model();
    let mut prefs = AppPrefs {
        theme: ThemeChoice::Dark,
        ..AppPrefs::default()
    };
    let conv: ConvId = big_conv();
    prefs.switch_account(Some("me"));
    std::sync::Arc::make_mut(&mut prefs.mutes).mute(conv.as_str(), i64::MAX);
    let mut surface = surface(&model, &published(&prefs));
    assert_eq!(surface.frame(Vec::new(), false).0, Shown::Chat);
    assert_eq!(surface.ctx.theme(), Theme::Dark);
    assert!(crate::mute::is_muted(&surface.ctx, conv.as_str(), 0));
    prefs.theme = ThemeChoice::Light;
    std::sync::Arc::make_mut(&mut prefs.mutes).unmute(conv.as_str());
    surface.prefs.publish(&prefs);
    surface.frame(Vec::new(), false);
    assert_eq!(surface.ctx.theme(), Theme::Light);
    assert!(!crate::mute::is_muted(&surface.ctx, conv.as_str(), 0));
}

/// A window whose passcode was entered, locking after five minutes without use.
fn guarded() -> AppLock {
    let mut lock = AppLock::new(&LockStore::default());
    MADE_UP_NOW.set(Some(0));
    lock.follow_idle(&egui::Context::default(), Some("me"), &passcode(), 5, false);
    lock
}

fn tap() -> Vec<Event> {
    let at = pos2(200.0, 400.0);
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![Event::PointerMoved(at), button(true), button(false)]
}

#[test]
fn use_of_a_surface_puts_the_idle_lock_off() {
    let (model, _commands) = model();
    let _window = guarded();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    MADE_UP_NOW.set(Some(4 * MIN));
    assert_eq!(surface.frame(tap(), true).0, Shown::Chat);
    MADE_UP_NOW.set(Some(8 * MIN));
    assert!(!app_lock_ui::is_locked());
    // A frame without input is not use.
    assert_eq!(surface.frame(Vec::new(), true).0, Shown::Chat);
    MADE_UP_NOW.set(Some(9 * MIN));
    assert!(app_lock_ui::is_locked());
    // Too late now.
    assert_nothing(&surface.frame(tap(), true), Blocked::Locked);
    MADE_UP_NOW.set(None);
}

#[test]
fn every_surface_and_a_popout_keep_their_own_chat_watched() {
    says_unlocked();
    let (model, _commands) = model();
    let other = {
        let core = model.lock();
        let found = core.state().conversations().map(|c| c.id.clone());
        found.into_iter().find(|c| *c != big_conv()).unwrap()
    };
    let host = published(&AppPrefs::default());
    let mut first = surface(&model, &host);
    let mut second = surface(&model, &host);
    second.core = SurfaceCore::new(model.clone(), other.clone(), host.clone());
    let unread_of = |conv: &ConvId| model.lock().state().conversation(conv).unwrap().unread;
    let mut n = 10;
    let mut arrive_in = |conv: &ConvId| {
        n += 1;
        arrive_at(&model, conv, n);
        unread_of(conv)
    };
    first.frame(Vec::new(), true);
    second.frame(Vec::new(), true);
    // A pop-out pass of the main window, with none of its windows in front.
    model.lock().set_watched(None);
    model.lock().set_background(true);
    assert_eq!(arrive_in(&big_conv()), 0);
    assert_eq!(arrive_in(&other), 0);
    let status = model.lock().status();
    assert!(status.attended());
    assert_eq!(status.active, Some(other.clone()));
    drop(second);
    assert_eq!(arrive_in(&other), 1);
    assert_eq!(arrive_in(&big_conv()), 0);
    first.core.out_of_sight();
    assert_eq!(arrive_in(&big_conv()), 1);
    assert!(!model.lock().status().attended());
}

#[test]
fn signing_out_closes_every_surface_and_is_cleaned_up_once() {
    says_unlocked();
    let (model, _commands) = model();
    let host = published(&AppPrefs::default());
    let mut first = surface(&model, &host);
    let mut second = surface(&model, &host);
    first.settled();
    assert!(!model.lock().take_departed());
    model.lock().apply(ClientEvent::LoggedOut { reason: None });
    let departed = model.lock().take_departed();
    assert!(departed);
    assert!(!model.lock().take_departed());
    // The one that never drew was made for that account too.
    for surface in [&mut first, &mut second] {
        let (shown, texts) = surface.frame(Vec::new(), true);
        assert_eq!(texts, Vec::<String>::new());
        assert!(
            matches!(shown, Shown::Blank(Blocked::AccountGone)),
            "{shown:?}"
        );
    }
    assert!(Blocked::AccountGone.closes());
}

impl Surface {
    fn types(&mut self, text: &str) {
        self.settled();
        // The box is the focused one of a chat just shown.
        self.ctx
            .memory_mut(|m| m.request_focus(crate::composer::input_id()));
        self.frame(Vec::new(), true);
        self.frame(vec![Event::Text(text.into())], true);
    }

    fn typed(&mut self) -> String {
        let conv = self.core.conv().clone();
        self.core.app().composer().typed(&conv).to_owned()
    }
}

fn saved(model: &SharedModel) -> String {
    let core = model.lock();
    let draft = core.state().draft(&big_conv());
    draft.map(|d| d.text.text.clone()).unwrap_or_default()
}

#[test]
fn a_draft_follows_the_surface_in_front_and_is_never_doubled() {
    says_unlocked();
    let (model, _commands) = model();
    model.lock().apply(ClientEvent::DraftsLoaded(Vec::new()));
    let host = published(&AppPrefs::default());
    let mut first = surface(&model, &host);
    let mut second = surface(&model, &host);
    first.types("mot");
    assert_eq!(first.typed(), "mot");
    // Taken over before any pause in the typing, and with no further frame of the first.
    second.settled();
    second.frame(Vec::new(), true);
    second.frame(Vec::new(), true);
    assert_eq!(second.typed(), "mot");
    second.types(" hai");
    let both = second.typed();
    assert!(both.contains("mot") && both.contains("hai"), "{both}");
    // The one behind writes nothing over it.
    // It shows what was last saved.
    first.frame(Vec::new(), false);
    assert_eq!(first.typed(), "mot");
    drop(second);
    assert_eq!(saved(&model), both);
    first.frame(Vec::new(), true);
    first.frame(Vec::new(), true);
    assert_eq!(first.typed(), both);
    drop(first);
    assert_eq!(saved(&model), both);
}

#[test]
fn going_out_of_sight_saves_the_draft() {
    says_unlocked();
    let (model, _commands) = model();
    model.lock().apply(ClientEvent::DraftsLoaded(Vec::new()));
    let mut shown = surface(&model, &published(&AppPrefs::default()));
    shown.types("chua gui");
    shown.core.out_of_sight();
    assert_eq!(saved(&model), "chua gui");
}
