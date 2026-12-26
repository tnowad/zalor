use zalor_model::{Account, ClientEvent, Conversation, ConversationKind, ListEvent, UserId};

use super::*;

pub(super) fn signed_in() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    state
}

pub(super) fn chat(id: &str, direct: bool) -> Conversation {
    let kind = if direct {
        ConversationKind::Direct {
            peer: UserId::new(id),
        }
    } else {
        ConversationKind::Group { member_count: 3 }
    };
    Conversation::new(ConvId::new(id), kind, id.to_owned())
}

#[test]
fn shortcuts_lose_their_names_under_a_passcode_hidden_chats_and_signing_out() {
    assert_eq!(unnamed(&State::new(), false), None, "not restored yet");
    let mut state = signed_in();
    assert_eq!(unnamed(&state, true), Some(Unname::All));
    let others = |hidden: &[&str]| {
        Some(Unname::Others {
            account: "me".to_owned(),
            hidden: hidden.iter().map(|h| (*h).to_owned()).collect(),
        })
    };
    assert_eq!(unnamed(&state, false), others(&[]), "hidden not known");
    state.apply(ClientEvent::ConversationsDiscovered(vec![chat(
        "u:3", true,
    )]));
    state.apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
        "u:3",
    )])));
    assert_eq!(unnamed(&state, false), others(&["u:3"]));
    state.apply(ClientEvent::LoggedOut { reason: None });
    state.start_qr_login();
    assert_eq!(unnamed(&state, false), Some(Unname::All));
}

/// Without a sign-out in between, and before the new account's hidden chats are known: what
/// the other one pinned is not kept. The owner is on the shortcut itself, so a process started
/// anew asks the same.
#[test]
fn another_account_takes_the_names_off_at_once() {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("other"),
        display_name: "Other".into(),
        phone: None,
        avatar_url: None,
    }));
    assert!(!state.hidden_known());
    assert_eq!(
        unnamed(&state, false),
        Some(Unname::Others {
            account: "other".to_owned(),
            hidden: BTreeSet::new(),
        })
    );
    let java = include_str!(
        "../../../../../apps/zalor-android/android/app/src/main/java/io/github/tnowad/zalor/PhoneContacts.java"
    );
    assert!(java.contains("extras.putString(ACCOUNT, account)"));
    assert!(java.contains("keep.equals(account)"));
}

/// Refuses `refuse` times, and remembers what it was asked.
#[derive(Default)]
struct Launcher {
    refuse: Mutex<u32>,
    asked: Mutex<Vec<Option<String>>>,
}

impl Bridge for Launcher {
    fn documents(&self, _: bool, _: Vec<String>) {}
    fn unname_calls(&self, keep: Option<&str>, _: &[String]) -> bool {
        self.asked.lock().unwrap().push(keep.map(str::to_owned));
        let mut refuse = self.refuse.lock().unwrap();
        let done = *refuse == 0;
        *refuse = refuse.saturating_sub(1);
        done
    }
    fn pin_call(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
    fn add_contact(&self, _: &str, _: &str) -> bool {
        false
    }
    fn pick_contact(&self) -> bool {
        false
    }
}

#[test]
fn a_refused_change_is_asked_again_until_it_is_done() {
    let launcher = Launcher::default();
    *launcher.refuse.lock().unwrap() = 2;
    let mut names = Names::default();
    let start = Instant::now();
    let first = names.tell(&launcher, Some(Unname::All), start);
    assert_eq!(first, Some(wait(1)));
    assert!(!names.done);
    // Not every frame.
    assert_eq!(names.tell(&launcher, Some(Unname::All), start), None);
    assert_eq!(launcher.asked.lock().unwrap().len(), 1);
    let second = names.tell(&launcher, None, start + wait(1));
    assert_eq!(second, Some(wait(2)));
    assert!(wait(2) > wait(1) && wait(60) == wait(6));
    assert_eq!(names.tell(&launcher, None, start + wait(1) + wait(2)), None);
    assert!(names.done);
    names.tell(&launcher, Some(Unname::All), start + wait(6));
    assert_eq!(launcher.asked.lock().unwrap().len(), 3, "done: not again");
    // Back in front: looked at once more.
    names.look_again();
    names.tell(&launcher, None, start + wait(6));
    assert_eq!(launcher.asked.lock().unwrap().len(), 4);
    let java = include_str!(
        "../../../../../apps/zalor-android/android/app/src/main/java/io/github/tnowad/zalor/PhoneContacts.java"
    );
    assert!(java.contains("return plain.isEmpty() || manager.updateShortcuts(plain);"));
}

#[test]
fn a_new_rule_does_not_wait_for_the_old_ones_turn() {
    let launcher = Launcher::default();
    *launcher.refuse.lock().unwrap() = 1;
    let mut names = Names::default();
    let start = Instant::now();
    names.tell(&launcher, Some(Unname::All), start);
    let other = Unname::Others {
        account: "other".to_owned(),
        hidden: BTreeSet::new(),
    };
    assert_eq!(names.tell(&launcher, Some(other), start), None);
    assert!(names.done);
    assert_eq!(
        *launcher.asked.lock().unwrap(),
        [None, Some("other".to_owned())]
    );
}

#[test]
fn a_phone_contact_is_one_line_of_text() {
    assert_eq!(contact_line("Lan\n", "0900 000 000"), "Lan: 0900 000 000");
    assert_eq!(contact_line("", "0900"), "0900");
    assert_eq!(contact_line("0900", "0900"), "0900");
}

/// The bridge is kept for the life of the process, which outlives activities: what it holds is
/// the application's context. A kept `AndroidApp` would hold a destroyed activity.
#[test]
fn the_android_bridge_keeps_nothing_of_an_activity() {
    let source = include_str!("../../platform/android_phone.rs");
    let (before, bridge) = source
        .split_once("struct Android {")
        .expect("the bridge is there");
    let (fields, methods) = bridge.split_once('}').expect("its fields end");
    assert!(!fields.contains("AndroidApp"), "no activity is kept");
    // The activity is read once, to get the application's context from it.
    assert_eq!(before.matches("activity_as_ptr").count(), 0);
    assert_eq!(methods.matches("activity_as_ptr").count(), 1);
    assert!(methods.contains("getApplicationContext"));
}

/// The process may end as soon as the model has said "signed out": the names come off on the
/// calling thread, not on one that dies with it.
#[test]
fn the_names_come_off_before_the_call_returns() {
    let bridge = include_str!("../../platform/android_phone.rs");
    assert!(!bridge.contains("thread::"));
}
