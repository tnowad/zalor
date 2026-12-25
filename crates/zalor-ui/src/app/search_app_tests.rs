//! The global search in the whole window: the results stay for the way back and for F3, and
//! nothing of them shows behind the app lock or in another account.

use egui::{Event, Key, Modifiers, Shape};
use zalor_model::app_lock::{LockEntry, SALT_LEN};

use super::back::tests::Screen;

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn texts(screen: &Screen) -> String {
    fn walk(shape: &Shape, out: &mut String) {
        match shape {
            Shape::Text(t) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            Shape::Vec(all) => all.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = String::new();
    screen
        .painted()
        .iter()
        .for_each(|c| walk(&c.shape, &mut out));
    out
}

fn searched(width: f32, words: &str) -> Screen {
    let mut screen = Screen::new(width);
    screen.rig.app.focus_search();
    screen.settle();
    screen.frame(vec![Event::Text(words.to_owned())]);
    screen.settle();
    screen.settle();
    screen
}

#[test]
fn a_result_opens_by_keys_and_the_results_stay_for_the_way_back() {
    for width in [360.0, 1000.0] {
        let mut s = searched(width, "hel");
        assert!(texts(&s).contains("hello"), "{width}: {}", texts(&s));
        s.frame(vec![key(Key::ArrowDown, Modifiers::NONE)]);
        s.frame(vec![key(Key::Enter, Modifiers::NONE)]);
        s.settle();
        assert!(s.chat_open(), "{width}: Enter opens");
        assert!(s.rig.app.chat_list.search_open(), "{width}: still searched");
        s.back();
        assert!(texts(&s).contains("hello"), "{width}: back to the results");
        s.frame(vec![key(Key::F3, Modifiers::NONE)]);
        s.settle();
        assert!(s.chat_open(), "{width}: F3 opens a result again");
    }
}

#[test]
fn nothing_found_says_what_was_looked_for() {
    let s = searched(1000.0, "zzzz from:nobody");
    let shown = texts(&s);
    assert!(shown.contains("zzzz"), "{shown}");
    assert!(shown.contains("no one named"), "{shown}");
}

#[test]
fn a_locked_app_shows_nothing_of_a_search() {
    let mut s = searched(1000.0, "hel");
    let user = s
        .rig
        .app
        .model()
        .lock()
        .state()
        .account()
        .map(|a| a.user_id.as_str().to_owned())
        .unwrap();
    let entry = LockEntry::with_iterations("1234", [3; SALT_LEN], 20);
    std::sync::Arc::make_mut(&mut s.rig.app.app_prefs.app_lock).set(&user, entry);
    assert!(
        s.rig
            .app
            .lock
            .lock_now(&user, &s.rig.app.app_prefs.app_lock)
    );
    s.settle();
    s.frame(vec![key(Key::F3, Modifiers::NONE)]);
    s.settle();
    let shown = texts(&s);
    assert!(!shown.contains("hel"), "{shown}");
}

#[test]
fn another_account_starts_with_an_empty_search() {
    let mut s = searched(1000.0, "hel");
    s.rig.app.forget_previous_account();
    assert!(!s.rig.app.chat_list.search_open());
}
