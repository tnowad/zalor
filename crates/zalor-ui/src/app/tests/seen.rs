//! When "seen" goes to the sender: only for a chat that somebody can be reading. The made-up
//! server is the command channel, whose read receipts are counted.

use zalor_model::app_lock::{LockEntry, LockStore};

use super::*;
use crate::app_lock_ui::Who;

/// A chat with its history loaded, open in a window that is looked at.
fn reading() -> (Rig, Headless) {
    let mut rig = Rig::new();
    rig.signed_in();
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 0)]));
    rig.events.send(nothing_hidden());
    rig.pump();
    open(&rig);
    history(&rig);
    let mut h = Headless::new();
    rig.app.model().lock().set_presence(true, true);
    h.frame(&mut rig, Vec::new());
    seen(&rig);
    (rig, h)
}

fn nothing_hidden() -> ClientEvent {
    ClientEvent::List(zalor_model::ListEvent::HiddenSet(Vec::new()))
}

fn open(rig: &Rig) {
    let model = rig.app.model();
    let mut core = model.lock();
    let commands = core.state_mut().open_conversation(&ConvId::new("a"));
    core.dispatch_all(commands);
}

fn message(id: &str, ts: i64) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new("lan"),
        ts: Timestamp(ts),
        body: MessageBody::Text("chào".into()),
        reactions: zalor_model::Reactions::default(),
    }
}

fn history(rig: &Rig) {
    rig.events.send(ClientEvent::HistoryLoaded {
        conv: ConvId::new("a"),
        messages: vec![message("1", 1_700_000_000_000)],
        has_older: false,
    });
    rig.pump();
}

fn arrives(rig: &Rig, id: &str) {
    rig.events.send(ClientEvent::MessageReceived {
        conv: ConvId::new("a"),
        message: message(id, 1_700_000_100_000),
    });
    rig.pump();
}

/// The "seen" receipts sent since the last call.
fn seen(rig: &Rig) -> usize {
    rig.commands
        .try_iter()
        .filter(|c| matches!(c, Command::MarkRead { .. }))
        .count()
}

fn unread(rig: &Rig) -> u32 {
    let model = rig.app.model();
    let core = model.lock();
    core.state()
        .conversation(&ConvId::new("a"))
        .expect("the chat")
        .unread
}

fn passcode() -> LockStore {
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    store
}

fn unlock(rig: &mut Rig) {
    rig.app
        .lock
        .sync(Who::SignedIn("me"), &LockStore::default(), 1.0);
    rig.app.app_prefs.app_lock = std::sync::Arc::default();
}

#[test]
fn a_chat_that_is_looked_at_says_seen() {
    let (rig, _h) = reading();
    arrives(&rig, "2");
    assert_eq!((seen(&rig), unread(&rig)), (1, 0));
}

/// A lock over the open chat, also before any frame has drawn it (an idle lock).
#[test]
fn nothing_is_seen_behind_the_lock() {
    for drawn in [false, true] {
        let (mut rig, mut h) = reading();
        rig.app.app_prefs.app_lock = passcode().into();
        assert!(rig.app.lock.lock_now("me", &rig.app.app_prefs.app_lock));
        if drawn {
            h.frame(&mut rig, Vec::new());
        }
        arrives(&rig, "2");
        assert_eq!((seen(&rig), unread(&rig)), (0, 1), "drawn: {drawn}");
        // The window reporting itself again changes nothing.
        rig.app.model().lock().set_presence(true, true);
        assert_eq!(seen(&rig), 0);

        unlock(&mut rig);
        h.frame(&mut rig, Vec::new());
        h.frame(&mut rig, Vec::new());
        assert_eq!((seen(&rig), unread(&rig)), (1, 0), "drawn: {drawn}");
    }
}

/// Coming back to a chat the app was ended in: not while the lock is up.
#[test]
fn a_restored_chat_waits_for_the_unlock() {
    use crate::resume::{Place, restore, saved};
    let mut rig = Rig::new();
    rig.signed_in();
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 2)]));
    rig.events.send(nothing_hidden());
    rig.pump();
    rig.app.app_prefs.app_lock = passcode().into();
    assert!(rig.app.lock.lock_now("me", &rig.app.app_prefs.app_lock));
    let place = Place {
        account: "me".into(),
        conv: "a".into(),
        at: None,
    };
    restore(place.write());
    let ctx = egui::Context::default();
    rig.app.resume_frame(&ctx);
    assert_eq!(rig.app.model().lock().state().active(), None);
    assert_eq!((seen(&rig), unread(&rig)), (0, 2));
    assert_ne!(rig.app.resume, None, "kept for after the unlock");
    assert!(!saved().is_empty(), "and should the app be ended again");

    unlock(&mut rig);
    rig.app.resume_frame(&ctx);
    assert_eq!(
        rig.app.model().lock().state().active(),
        Some(&ConvId::new("a"))
    );
    assert!(!saved().is_empty());
}

/// A chat opened with nobody at the window: started behind other windows, the screen off, or
/// the app in the background (also while a bubble or a small call window is all there is).
#[test]
fn a_chat_opened_while_away_is_seen_on_coming_back() {
    for background in [false, true] {
        let rig = Rig::new();
        rig.signed_in();
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![conv("a", 0)]));
        rig.events.send(nothing_hidden());
        rig.pump();
        open(&rig);
        history(&rig);
        rig.app.model().lock().state_mut().close_conversation();
        if background {
            rig.app.model().lock().set_background(true);
        } else {
            rig.app.model().lock().set_presence(true, false);
        }
        arrives(&rig, "2");
        open(&rig);
        arrives(&rig, "3");
        assert_eq!((seen(&rig), unread(&rig)), (0, 2), "{background}");

        let model = rig.app.model();
        model.lock().set_background(false);
        model.lock().set_presence(true, true);
        assert_eq!((seen(&rig), unread(&rig)), (1, 0), "{background}");
    }
}

/// Another page in place of the chat, and a viewer as large as the window.
#[test]
fn a_covered_chat_is_not_seen() {
    let (mut rig, mut h) = reading();
    rig.app.section = Section::Contacts;
    h.frame(&mut rig, Vec::new());
    arrives(&rig, "2");
    assert_eq!((seen(&rig), unread(&rig)), (0, 1));
    rig.app.section = Section::Messages;
    h.frame(&mut rig, Vec::new());
    assert_eq!((seen(&rig), unread(&rig)), (1, 0));

    rig.app.model().lock().set_in_view(false);
    arrives(&rig, "3");
    assert_eq!(seen(&rig), 0);
}

/// A chat in its own window is read there; the lock closes that window.
#[test]
fn the_lock_ends_the_reading_of_a_chat_in_its_own_window() {
    let (mut rig, mut h) = reading();
    rig.app.model().lock().state_mut().close_conversation();
    rig.app.model().lock().set_watched(Some(ConvId::new("a")));
    arrives(&rig, "2");
    assert_eq!(seen(&rig), 1);
    rig.app.app_prefs.app_lock = passcode().into();
    assert!(rig.app.lock.lock_now("me", &rig.app.app_prefs.app_lock));
    arrives(&rig, "3");
    assert_eq!((seen(&rig), unread(&rig)), (0, 1), "before any frame");
    h.frame(&mut rig, Vec::new());
    arrives(&rig, "4");
    assert_eq!(seen(&rig), 0);
}

/// "Mark as unread" on the chat that is open: looking away and back does not undo it.
#[test]
fn a_hand_set_mark_stays_after_looking_away() {
    let (rig, _h) = reading();
    let model = rig.app.model();
    model
        .lock()
        .state_mut()
        .mark_unread(&ConvId::new("a"), true);
    model.lock().set_presence(true, false);
    model.lock().set_presence(true, true);
    assert!(
        model
            .lock()
            .state()
            .conversation(&ConvId::new("a"))
            .expect("the chat")
            .marked_unread
    );
    assert_eq!(seen(&rig), 0);
}
