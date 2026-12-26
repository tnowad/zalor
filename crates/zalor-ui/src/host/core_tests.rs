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
use crate::ui_tests::perf_tests::{Bench, big_conv, model_with};
use crate::ui_tests::support::{painted, texts};
use crate::voice;

const SECRET: &str = "dong tin rieng tu";
const MIN: i64 = 60_000;

struct Surface {
    ctx: egui::Context,
    /// Whether the `Ui` of the last pass drawn was dark.
    dark_frame: bool,
    core: SurfaceCore,
    prefs: HostPrefs,
    time: f64,
    /// The words of the last frame and where each is.
    painted: Vec<(String, Pos2)>,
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
        dark_frame: false,
        core: SurfaceCore::new(model.clone(), big_conv(), None, prefs.clone()),
        prefs: prefs.clone(),
        time: 0.0,
        painted: Vec::new(),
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
        let (core, dark) = (&mut self.core, &mut self.dark_frame);
        let mut output = self.ctx.run_ui(input, |ui| {
            shown = Some(core.frame(ui, in_front));
            *dark = ui.visuals().dark_mode;
        });
        output.textures_delta.clear();
        self.painted = painted(&output);
        (shown.expect("drawn"), texts(&output))
    }

    fn click(&mut self, label: &str) {
        let at = self.painted.iter().find(|(t, _)| t == label);
        let at = at.unwrap_or_else(|| panic!("{label:?} not painted")).1;
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(at), button(true)], true);
        self.frame(vec![button(false)], true);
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
    assert!(
        surface.dark_frame,
        "the first frame was drawn in another style"
    );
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
    second.core = SurfaceCore::new(model.clone(), other.clone(), None, host.clone());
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

#[test]
fn with_an_app_lock_set_no_surface_is_offered() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    assert_eq!(surface.core.blocked(), None);
    // Set now, in the window: the app stays unlocked.
    surface.prefs.publish(&AppPrefs {
        app_lock: std::sync::Arc::new(passcode()),
        ..AppPrefs::default()
    });
    assert_eq!(surface.core.blocked(), Some(Blocked::LockSet));
    assert_nothing(&surface.frame(Vec::new(), true), Blocked::LockSet);
    assert!(Blocked::LockSet.closes());
}

#[test]
fn a_surface_asked_for_one_account_does_not_show_another_s_chat() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.core = SurfaceCore::new(
        model.clone(),
        big_conv(),
        Some("someone-before".to_owned()),
        surface.prefs.clone(),
    );
    assert_nothing(&surface.frame(Vec::new(), true), Blocked::AccountGone);
    assert_eq!(unread(&model), 1);
}

#[test]
fn a_window_left_behind_a_surface_does_not_save_its_older_draft() {
    says_unlocked();
    let (model, _commands) = model();
    model.lock().apply(ClientEvent::DraftsLoaded(Vec::new()));
    let commands = model.lock().state_mut().open_conversation(&big_conv());
    model.lock().dispatch_all(commands);
    let mut window = Bench::new(model.clone(), vec2(1280.0, 800.0));
    window.settle(5);
    window
        .ctx
        .memory_mut(|m| m.request_focus(crate::composer::input_id()));
    window.frame(Vec::new());
    window.frame(vec![Event::Text("cu".into())]);
    let mut bubble = surface(&model, &published(&AppPrefs::default()));
    bubble.types(" moi");
    drop(bubble);
    let newest = saved(&model);
    assert!(newest.contains("moi"), "{newest}");
    window.frame(vec![Event::WindowFocused(false)]);
    assert_eq!(saved(&model), newest);
}

const CLIP: &str = "https://voice.example/clip";

fn voice_message() -> ClientEvent {
    ClientEvent::MessageReceived {
        conv: big_conv(),
        message: IncomingMessage {
            server_id: MsgId::new("voice1"),
            local_id: None,
            sender: UserId::new("u1"),
            ts: Timestamp(1_800_000_000_500),
            body: MessageBody::Attachment(zalor_model::Attachment {
                kind: zalor_model::AttachmentKind::Voice,
                url: Some(CLIP.into()),
                ..Default::default()
            }),
            reactions: zalor_model::Reactions::default(),
        },
    }
}

/// A surface showing its chat while the chat's voice message plays in it.
fn playing(model: &SharedModel) -> Surface {
    says_unlocked();
    model.lock().apply(voice_message());
    let mut surface = surface(model, &published(&AppPrefs::default()));
    surface.settled();
    voice::play_silence(&surface.ctx, &big_conv(), CLIP);
    surface.frame(Vec::new(), true);
    assert!(voice::plays(CLIP), "a frame of its chat stopped it");
    surface
}

fn stops(by: impl FnOnce(&SharedModel, &mut Surface)) {
    let (model, _commands) = model();
    let mut surface = playing(&model);
    by(&model, &mut surface);
    assert!(!voice::plays(CLIP));
}

#[test]
fn voice_stops_when_its_surface_leaves_the_screen_or_is_closed() {
    stops(|_, surface| surface.core.out_of_sight());
    stops(|model, surface| {
        let other = SurfaceCore::new(model.clone(), big_conv(), None, surface.prefs.clone());
        drop(std::mem::replace(&mut surface.core, other));
    });
}

#[test]
fn voice_stops_when_its_chat_may_not_be_shown() {
    // A lock engaged.
    stops(|_, surface| {
        app_lock_ui::cover_from_start(&passcode());
        surface.frame(Vec::new(), true);
    });
    // A lock set, the app still unlocked.
    stops(|_, surface| {
        surface.prefs.publish(&AppPrefs {
            app_lock: std::sync::Arc::new(passcode()),
            ..AppPrefs::default()
        });
        surface.frame(Vec::new(), true);
    });
    // Hidden.
    stops(|model, surface| {
        model
            .lock()
            .apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
        surface.frame(Vec::new(), true);
    });
    // Signed out.
    stops(|model, surface| {
        model.lock().apply(ClientEvent::LoggedOut { reason: None });
        surface.frame(Vec::new(), true);
    });
}

#[test]
fn voice_stops_for_a_recall_and_for_a_call() {
    stops(|model, surface| {
        model.lock().apply(ClientEvent::MessageRecalled {
            conv: big_conv(),
            msg: MsgId::new("voice1"),
        });
        surface.frame(Vec::new(), true);
    });
    stops(|model, surface| {
        let commands = model.lock().state_mut().start_call(&big_conv());
        assert!(model.lock().state().call().is_some(), "{commands:?}");
        surface.frame(Vec::new(), true);
    });
}

#[test]
fn voice_of_another_chat_goes_on() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    voice::play_silence(&surface.ctx, &ConvId::new("elsewhere"), CLIP);
    surface.frame(Vec::new(), true);
    surface.core.out_of_sight();
    assert!(voice::plays(CLIP));
}

#[test]
fn a_surface_frame_leaves_the_window_its_background_audio_signals() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    voice::play_silence(&surface.ctx, &big_conv(), CLIP);
    let before = crate::voice_remote::taken();
    for _ in 0..3 {
        surface.frame(Vec::new(), true);
    }
    assert_eq!(crate::voice_remote::taken(), before);
    voice::forget();
}

#[test]
fn what_is_picked_in_a_surface_reaches_the_owner_of_the_settings() {
    use std::sync::{Arc, Mutex};
    says_unlocked();
    let (model, _commands) = model();
    let settings = AppPrefs::default();
    let host = published(&settings);
    let saved: Arc<Mutex<Vec<crate::host::SurfaceChange>>> = Arc::default();
    let into = Arc::clone(&saved);
    host.on_change(move |change| into.lock().unwrap().push(change.clone()));
    let mut surface = surface(&model, &host);
    surface.settled();
    assert_eq!(saved.lock().unwrap().len(), 0, "nothing was picked");
    crate::reactions::choose_quick(&surface.ctx, "/-heart");
    for _ in 0..3 {
        surface.frame(Vec::new(), true);
    }
    let changes = saved.lock().unwrap();
    assert_eq!(changes.len(), 1, "saved once");
    // Only what changed travels: the owner's newer theme stays.
    let mut owner = AppPrefs {
        theme: ThemeChoice::Dark,
        ..settings
    };
    changes[0].apply(&mut owner);
    assert_eq!(owner.quick_reaction, "/-heart");
    assert_eq!(owner.theme, ThemeChoice::Dark);
    let (_, published) = host.read().unwrap();
    assert_eq!(published.quick_reaction, "/-heart", "the other surfaces");
    // And it is in what the phone writes to its file.
    let stored = crate::mobile_notify::StoredPrefs::from_prefs(&owner, false);
    assert_eq!(stored.to_prefs().quick_reaction, "/-heart");
    assert!(stored.to_prefs().sticker_suggest);
}

fn contacts(action: crate::contacts::ContactsAction) -> crate::conversation::ConversationAction {
    crate::conversation::ConversationAction::Contacts(action)
}

#[test]
fn what_only_the_main_window_draws_is_handed_to_it() {
    use crate::app::needs_window;
    use crate::contacts::ContactsAction;
    use crate::conversation::ConversationAction;
    let conv = big_conv();
    for action in [
        ConversationAction::Call,
        ConversationAction::VideoCall,
        ConversationAction::NewGroup,
        ConversationAction::SyncFromPhone,
        contacts(ContactsAction::Report(conv.clone())),
        contacts(ContactsAction::DeleteChat(conv.clone())),
        contacts(ContactsAction::Open(conv.clone())),
    ] {
        assert!(needs_window(&action, &conv).is_some());
    }
    let user = UserId::new("u1");
    for action in [
        ConversationAction::Typing,
        contacts(ContactsAction::Profile(user.clone())),
        contacts(ContactsAction::Unblock(user)),
    ] {
        assert!(needs_window(&action, &conv).is_none());
    }
}

#[test]
fn asked_for_a_call_the_window_asks_before_ringing() {
    use crate::contacts::ContactsAction;
    use crate::host::handoff::Want;
    says_unlocked();
    let (model, commands) = model();
    let mut window = crate::app::UiApp::follower(model.clone());
    window.take_up(
        &mut model.lock(),
        Want::Call {
            conv: big_conv(),
            video: false,
        },
    );
    assert_eq!(model.lock().state().active(), Some(&big_conv()));
    assert!(model.lock().state().call().is_none(), "rang by itself");
    // Something drawn by the list's own dialogs.
    window.take_up(
        &mut model.lock(),
        Want::Contacts(ContactsAction::DeleteChat(big_conv())),
    );
    window.take_up(&mut model.lock(), Want::NewGroup);
    assert!(model.lock().state().call().is_none());
    drop(commands);
}

#[test]
fn a_confirmed_call_shortcut_leaves_no_second_call_question() {
    use crate::host::handoff::Want;
    says_unlocked();
    let (model, commands) = model();
    let mut window = crate::app::UiApp::follower(model.clone());
    window.take_up(
        &mut model.lock(),
        Want::Call {
            conv: big_conv(),
            video: false,
        },
    );
    assert!(window.asks_call());
    window.shortcut_confirmed();
    assert!(!window.asks_call());
    drop(commands);
}

#[test]
fn back_closes_what_is_open_in_the_chat_and_never_the_chat() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    assert!(!surface.core.can_go_back(), "the chat alone");
    egui::Popup::open_id(&surface.ctx, egui::Id::unique("a menu"));
    surface.frame(Vec::new(), true);
    assert!(surface.core.can_go_back(), "a menu is open");
    let ctx = surface.ctx.clone();
    assert!(!surface.core.back(&ctx), "a menu needs no key");
    surface.frame(Vec::new(), true);
    assert!(!surface.core.can_go_back());
    assert_eq!(
        model.lock().state().active(),
        None,
        "the window's chat was touched"
    );
}

#[test]
fn where_the_microphone_cannot_be_asked_for_recording_opens_the_app() {
    use crate::host::handoff;
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    surface.core.set_mic_elsewhere();
    surface.frame(Vec::new(), true);
    assert!(crate::host::mic_elsewhere(&surface.ctx));
    crate::host::ask_for_mic(&surface.ctx);
    surface.frame(Vec::new(), true);
    assert!(surface.core.take_open_app());
    let account = model.lock().state().account().unwrap().user_id.clone();
    // A window of another core, signed in to the same account, leaves it alone.
    let mut other = Bench::new(self::model().0, vec2(1280.0, 800.0));
    other.settle(5);
    let want = model.lock().wishes.take(account.as_str());
    assert_eq!(want, Some(handoff::Want::Chat(big_conv())));
}

#[test]
fn a_video_of_a_surface_goes_when_the_surface_may_not_show_its_chat() {
    use crate::video_viewer;
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    let open = |surface: &Surface| {
        let mut core = model.lock();
        let before = core.state_mut().swap_active(Some(big_conv()));
        let ctx = surface.ctx.clone();
        let command = video_viewer::open(&ctx, core.state_mut(), "https://v.example/a", "a.mp4");
        core.state_mut().swap_active(before);
        drop(command);
    };
    open(&surface);
    surface.frame(Vec::new(), true);
    assert!(video_viewer::of(&big_conv()));
    model
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
    surface.frame(Vec::new(), true);
    assert!(!video_viewer::of(&big_conv()));
}

#[test]
fn a_surface_loads_the_emoji_sheet_as_the_window_does() {
    says_unlocked();
    let (model, _commands) = model();
    let cells = std::collections::HashMap::from([(":d".to_owned(), (0, 0))]);
    let sheet = zalor_model::EmojiSheet {
        width: 2,
        height: 2,
        rgba: vec![200; 16].into(),
        columns: 1,
        cells: std::sync::Arc::new(cells),
    };
    model.lock().apply(ClientEvent::EmojiSheetLoaded(
        zalor_model::EmojiSheetSource::new(move || Ok(sheet.clone())),
    ));
    // Another context has it already, as the main window does.
    let window = egui::Context::default();
    crate::emoji_art::keep(&window, model.lock().state());
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while crate::emoji_art::installed(&surface.ctx).is_none() {
        assert!(std::time::Instant::now() < end, "no sheet on the surface");
        surface.frame(Vec::new(), true);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

struct Windows(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl crate::host::ChatWindows for Windows {
    fn offered(&self) -> bool {
        true
    }
    fn open(&self, account: &str, conv: &str) -> bool {
        self.0.lock().unwrap().push(format!("{account} {conv}"));
        true
    }
}

#[test]
fn a_chat_window_stays_with_a_lock_set_and_closes_when_it_engages() {
    says_unlocked();
    let (model, _commands) = model();
    let settings = AppPrefs {
        app_lock: std::sync::Arc::new(passcode()),
        ..AppPrefs::default()
    };
    let host = published(&settings);
    let mut window = surface(&model, &host);
    window.core.set_window();
    window.settled();
    assert_eq!(window.core.blocked(), None, "not offered with a lock set");
    assert_eq!(window.core.title(), "", "named while a passcode is set");
    app_lock_ui::cover_from_start(&passcode());
    assert_eq!(window.core.blocked(), Some(Blocked::Locked));
    assert!(Blocked::Locked.closes());
}

#[test]
fn a_chat_window_is_named_and_never_shows_a_hidden_chat() {
    says_unlocked();
    let (model, _commands) = model();
    let mut window = surface(&model, &published(&AppPrefs::default()));
    window.core.set_window();
    window.settled();
    assert!(!window.core.title().is_empty());
    model
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
    assert_eq!(window.core.blocked(), Some(Blocked::Hidden));
}

#[test]
fn open_in_new_window_passes_the_ids_and_leaves_the_chat_to_it() {
    says_unlocked();
    let (model, _commands) = model();
    let asked = std::sync::Arc::<std::sync::Mutex<Vec<String>>>::default();
    crate::host::set_chat_windows(Box::new(Windows(asked.clone())));
    assert!(crate::app::shortcuts::offered(
        crate::app::shortcuts::Action::OpenWindow,
        true
    ));
    let mut app = crate::app::UiApp::follower(model.clone());
    let account = model.lock().state().account().unwrap().user_id.clone();
    {
        let mut core = model.lock();
        let commands = core.state_mut().open_conversation(&big_conv());
        core.dispatch_all(commands);
        app.pop_out(&mut core, &big_conv());
        assert_eq!(core.state().active(), None);
        // A hidden chat stays behind its PIN.
        core.apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
        app.pop_out(&mut core, &big_conv());
    }
    assert_eq!(
        *asked.lock().unwrap(),
        [format!("{} {}", account.as_str(), big_conv().as_str())]
    );
}

#[test]
fn a_chat_with_a_window_is_not_opened_again_in_the_app() {
    says_unlocked();
    let (model, _commands) = model();
    let asked = std::sync::Arc::<std::sync::Mutex<Vec<String>>>::default();
    crate::host::set_chat_windows(Box::new(Windows(asked.clone())));
    let mut app = crate::app::UiApp::follower(model.clone());
    let account = model.lock().state().account().unwrap().user_id.clone();
    crate::host::windows::holds(1, account.as_str(), &big_conv());
    let open_here = |app: &mut crate::app::UiApp| {
        let mut core = model.lock();
        let commands = core.state_mut().open_conversation(&big_conv());
        core.dispatch_all(commands);
        app.keep_popouts_apart(&mut core);
        core.state().active().cloned()
    };
    assert_eq!(open_here(&mut app), None, "a second message box");
    assert_eq!(asked.lock().unwrap().len(), 1, "its window comes forward");
    crate::host::windows::dropped(1);
    assert_eq!(open_here(&mut app), Some(big_conv()));
}

/// A sheet of one cell, counting the decodes running at once.
fn counted_sheet(
    running: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
    most: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> ClientEvent {
    use std::sync::atomic::Ordering::SeqCst;
    let cells = std::collections::HashMap::from([(":d".to_owned(), (0, 0))]);
    let sheet = zalor_model::EmojiSheet {
        width: 2,
        height: 2,
        rgba: vec![200; 16].into(),
        columns: 1,
        cells: std::sync::Arc::new(cells),
    };
    let (running, most) = (running.clone(), most.clone());
    ClientEvent::EmojiSheetLoaded(zalor_model::EmojiSheetSource::new(move || {
        most.fetch_max(running.fetch_add(1, SeqCst) + 1, SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(20));
        running.fetch_sub(1, SeqCst);
        Ok(sheet.clone())
    }))
}

fn until(what: &str, surface: &mut Surface, done: impl Fn(&mut Surface) -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !done(surface) {
        assert!(
            std::time::Instant::now() < end,
            "timed out waiting for {what}"
        );
        surface.frame(Vec::new(), true);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn a_surface_gives_its_emoji_sheet_back_and_loads_it_again_one_at_a_time() {
    says_unlocked();
    let (model, _commands) = model();
    let (running, most) = (std::sync::Arc::default(), std::sync::Arc::default());
    model.lock().apply(counted_sheet(&running, &most));
    let host = published(&AppPrefs::default());
    let mut first = surface(&model, &host);
    let mut second = surface(&model, &host);
    let loaded = |s: &mut Surface| crate::emoji_art::installed(&s.ctx).is_some();
    // Both ask before either has it.
    first.frame(Vec::new(), true);
    second.frame(Vec::new(), true);
    until("the first's sheet", &mut first, loaded);
    until("the second's sheet", &mut second, loaded);
    assert_eq!(most.load(std::sync::atomic::Ordering::SeqCst), 1);

    let texture = crate::emoji_art::installed(&first.ctx)
        .unwrap()
        .texture_id();
    // What the render thread does when the surface leaves the screen.
    first.core.out_of_sight();
    crate::emoji_art::forget(&first.ctx);
    let delta = first.ctx.tex_manager().write().take_delta();
    assert!(delta.free.contains(&texture), "the sheet was not freed");
    let mut delta = delta;
    delta.clear();
    assert!(!loaded(&mut first));
    until("the sheet again", &mut first, loaded);
}

#[test]
fn back_asks_about_a_kept_recording_while_a_call_runs() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    surface
        .core
        .app()
        .composer_mut()
        .click_record_for_test(&big_conv());
    surface.frame(Vec::new(), true);
    model.lock().state_mut().start_call(&big_conv());
    assert!(model.lock().state().call().is_some());
    surface.frame(Vec::new(), true);
    assert!(!surface.core.app().composer_mut().mic_live());
    assert!(surface.core.can_go_back(), "nothing for Back");
    let ctx = surface.ctx.clone();
    surface.core.back(&ctx);
    let mut shown = Vec::new();
    for _ in 0..3 {
        shown = surface.frame(Vec::new(), true).1;
    }
    let asked = crate::i18n::t("voice_rec.discard_title");
    assert!(shown.iter().any(|t| t == asked), "{shown:?}");
}

#[test]
fn a_preview_of_a_kept_recording_is_sound_and_can_be_silenced() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    assert!(!surface.core.sounds());
    let composer = surface.core.app().composer_mut();
    composer.click_record_for_test(&big_conv());
    composer.play_preview_for_test();
    assert!(surface.core.sounds());
    surface.core.silence();
    assert!(!surface.core.sounds());
    assert!(
        surface.core.app().composer_mut().has_recording(),
        "the recording is kept"
    );
}

#[test]
fn a_call_stops_the_preview_of_a_kept_recording() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    let composer = surface.core.app().composer_mut();
    composer.click_record_for_test(&big_conv());
    composer.play_preview_for_test();
    assert!(composer.preview_playing());
    model.lock().state_mut().start_call(&big_conv());
    surface.frame(Vec::new(), true);
    assert!(!surface.core.app().composer_mut().preview_playing());
}

#[test]
fn text_typed_on_a_surface_is_not_saved_into_another_account_s_draft() {
    says_unlocked();
    let (model, _commands) = model();
    model.lock().apply(ClientEvent::DraftsLoaded(Vec::new()));
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    surface.types("secret");
    model.lock().apply(ClientEvent::LoggedOut { reason: None });
    model
        .lock()
        .apply(ClientEvent::LoggedIn(zalor_model::Account {
            user_id: UserId::new("other"),
            display_name: "Other".into(),
            phone: None,
            avatar_url: None,
        }));
    surface.core.out_of_sight();
    assert!(!saved(&model).contains("secret"), "{}", saved(&model));
}

#[test]
fn back_on_a_surface_has_nothing_to_close_just_because_a_video_call_runs() {
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    model.lock().state_mut().start_video_call(&big_conv());
    assert!(model.lock().state().call().is_some());
    surface.frame(Vec::new(), true);
    surface.frame(Vec::new(), true);
    assert!(!surface.core.can_go_back());
}

#[test]
fn a_collapsed_surface_gives_up_its_video_player_and_makes_it_again() {
    use crate::video_viewer;
    use zalor_video::testing::{TempClip, sample_clip};
    says_unlocked();
    video_viewer::use_output(|| Box::new(zalor_audio::FakeOutput::default()));
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    let url = "https://v.example/a";
    {
        let mut core = model.lock();
        let before = core.state_mut().swap_active(Some(big_conv()));
        drop(video_viewer::open(
            &surface.ctx,
            core.state_mut(),
            url,
            "a.mp4",
        ));
        core.state_mut().swap_active(before);
    }
    let clip = TempClip::new(&sample_clip(10, 20, 5, true));
    model.lock().apply(ClientEvent::VideoReady {
        url: url.into(),
        path: clip.path().display().to_string(),
    });
    let player = |_: &mut Surface| video_viewer::with_player(|_| ()).is_some();
    until("a player", &mut surface, player);
    surface.core.out_of_sight();
    assert!(
        video_viewer::with_player(|_| ()).is_none(),
        "the player stayed"
    );
    assert!(clip.path().exists(), "the file went");
    until("a player again", &mut surface, player);
    assert!(!surface.core.sounds());
}

/// The phone's small window and the audio focus that goes with it are the app window's.
#[test]
fn a_video_of_a_surface_tells_the_phone_nothing() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::video_viewer;
    use crate::video_viewer::float::{VideoHost, VideoShown, test_host};
    use zalor_video::testing::{TempClip, sample_clip};

    struct Told(std::sync::Arc<AtomicUsize>);
    impl VideoHost for Told {
        fn show(&self, _video: &VideoShown) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn enter(&self) {}
        fn keeps(&self) -> bool {
            true
        }
        fn set_keeps(&self, _on: bool) {}
    }

    says_unlocked();
    video_viewer::use_output(|| Box::new(zalor_audio::FakeOutput::default()));
    let told = std::sync::Arc::new(AtomicUsize::new(0));
    test_host::use_host(std::rc::Rc::new(Told(told.clone())));
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    surface.settled();
    let url = "https://v.example/a";
    {
        let mut core = model.lock();
        let before = core.state_mut().swap_active(Some(big_conv()));
        drop(video_viewer::open(
            &surface.ctx,
            core.state_mut(),
            url,
            "a.mp4",
        ));
        core.state_mut().swap_active(before);
    }
    let clip = TempClip::new(&sample_clip(10, 20, 5, true));
    model.lock().apply(ClientEvent::VideoReady {
        url: url.into(),
        path: clip.path().display().to_string(),
    });
    until("a sounding video", &mut surface, |s| s.core.sounds());
    surface.frame(Vec::new(), true);
    assert_eq!(told.load(Ordering::SeqCst), 0);
}

#[test]
fn a_surface_says_only_its_own_notices_and_dismisses_only_those() {
    use crate::platform::{Notice, deliver_notice, notices_of, take_notices};
    says_unlocked();
    let (model, _commands) = model();
    let mut surface = surface(&model, &published(&AppPrefs::default()));
    model
        .lock()
        .state_mut()
        .set_info("Lan sent you a friend request".into());
    let other = ConvId::new("other");
    deliver_notice(Some(big_conv()), Notice::SaveFailed);
    deliver_notice(Some(other.clone()), Notice::NoApp);
    deliver_notice(None, Notice::Saved);
    let (_, texts) = surface.settled();
    let says = |texts: &[String], what: &str| texts.iter().any(|t| t.contains(what));
    assert!(says(&texts, Notice::SaveFailed.text()), "{texts:?}");
    for not_here in [Notice::NoApp.text(), Notice::Saved.text(), "friend request"] {
        assert!(!says(&texts, not_here), "{texts:?}");
    }
    // Dismissed here: the main window and the other chat keep theirs.
    surface.click(crate::i18n::t("common.dismiss"));
    assert!(notices_of(&big_conv()).is_empty());
    assert_eq!(notices_of(&other), [Notice::NoApp]);
    assert_eq!(
        take_notices(),
        [Notice::SaveFailed, Notice::NoApp, Notice::Saved]
    );
}

/// A file whose location details cannot be removed, so that it is asked about.
fn uncleanable_file(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("zalor-surface-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("clip.mkv");
    std::fs::write(&path, b"not really a video").unwrap();
    path
}

fn send(surface: &mut Surface, model: &SharedModel, path: std::path::PathBuf) {
    let mut core = model.lock();
    let attach = surface.core.app().attach_mut();
    attach.send_paths(&mut core, &big_conv(), vec![path]);
}

#[test]
fn a_video_still_looked_into_when_its_surface_goes_is_said_to_be_not_attached() {
    use crate::platform::{Notice, notices_of, take_notices};
    says_unlocked();
    let (model, commands) = model();
    let host = published(&AppPrefs::default());
    let mut first = surface(&model, &host);
    first.settled();
    let _ = commands.try_iter().count();
    send(&mut first, &model, uncleanable_file("probing"));
    drop(first);
    assert_eq!(notices_of(&big_conv()), [Notice::NotAttached]);
    assert_eq!(take_notices(), [Notice::NotAttached]);
    assert!(!commands.try_iter().any(|c| matches!(c, Command::Attach(_))));
}

#[test]
fn an_unanswered_details_question_waits_for_the_chat_s_next_surface() {
    says_unlocked();
    let (model, _commands) = model();
    let host = published(&AppPrefs::default());
    let mut first = surface(&model, &host);
    first.settled();
    send(&mut first, &model, uncleanable_file("asking"));
    let title = crate::i18n::t("attach.ask_title");
    let asks = |texts: &[String]| texts.iter().any(|t| t == title);
    let until_asked = |surface: &mut Surface| {
        (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            asks(&surface.frame(Vec::new(), true).1)
        })
    };
    assert!(until_asked(&mut first));
    drop(first);
    let mut second = surface(&model, &host);
    assert!(until_asked(&mut second));
}

/// What a chat window hands to the app is done in the app: the chat does not go back to its
/// window under the question's feet.
#[test]
fn what_a_window_hands_over_stays_in_the_app_until_the_user_leaves_it() {
    use crate::host::handoff::Want;
    says_unlocked();
    for (want, question) in [
        (
            Want::Call {
                conv: big_conv(),
                video: false,
            },
            Some(crate::i18n::t("call.start")),
        ),
        (Want::Sync(big_conv()), None),
        (Want::Chat(big_conv()), None),
    ] {
        let (model, _commands) = model();
        let asked = std::sync::Arc::<std::sync::Mutex<Vec<String>>>::default();
        crate::host::set_chat_windows(Box::new(Windows(asked.clone())));
        let account = model.lock().state().account().unwrap().user_id.clone();
        crate::host::windows::holds(7, account.as_str(), &big_conv());
        let mut app = Bench::new(model.clone(), vec2(1280.0, 800.0));
        app.settle(5);
        model.lock().wishes.put(account.as_str(), want);
        for _ in 0..4 {
            app.frame(Vec::new());
        }
        let shown = texts(&app.run(Vec::new()).0);
        assert_eq!(model.lock().state().active(), Some(&big_conv()));
        assert!(asked.lock().unwrap().is_empty(), "back to the window");
        if let Some(question) = question {
            assert!(shown.iter().any(|t| t == question), "{shown:?}");
        }
        // Left, then opened again: now it is the window's.
        model.lock().state_mut().close_conversation();
        app.frame(Vec::new());
        {
            let mut core = model.lock();
            let commands = core.state_mut().open_conversation(&big_conv());
            core.dispatch_all(commands);
        }
        app.frame(Vec::new());
        assert_eq!(model.lock().state().active(), None);
        assert_eq!(asked.lock().unwrap().len(), 1);
        crate::host::windows::dropped(7);
    }
}

#[test]
fn a_window_of_another_account_or_a_hidden_chat_is_not_followed() {
    use crate::host::handoff::Want;
    says_unlocked();
    let (model, _commands) = model();
    crate::host::windows::holds(8, "someone-else", &big_conv());
    let account = model.lock().state().account().unwrap().user_id.clone();
    assert!(!crate::host::windows::has(account.as_str(), &big_conv()));
    model
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
    let mut app = crate::app::UiApp::follower(model.clone());
    app.take_up(&mut model.lock(), Want::Chat(big_conv()));
    assert_eq!(
        model.lock().state().active(),
        None,
        "a hidden chat was opened"
    );
}
