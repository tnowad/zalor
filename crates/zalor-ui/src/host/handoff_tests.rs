use super::*;

#[test]
fn a_wish_is_for_one_account_and_goes_stale() {
    let at = Instant::now();
    let held = || ("me".to_owned(), Want::NewGroup, at);
    assert_eq!(fresh(held(), "me", at), Some(Want::NewGroup));
    assert!(fresh(held(), "other", at).is_none());
    assert!(fresh(held(), "me", at + STALE).is_none());
}

#[test]
fn a_chat_of_one_account_is_not_opened_in_another() {
    let mut wishes = Wishes::default();
    wishes.put("me", Want::Chat(ConvId::new("u:lan")));
    assert!(wishes.take("other").is_none());
    assert!(wishes.take("me").is_none(), "a refused wish stayed");
}

#[test]
fn a_chat_wished_before_the_app_is_up_reaches_the_core_that_comes() {
    let core = || {
        let (commands, _) = std::sync::mpsc::channel();
        SharedModel::new(Box::new(commands), &crate::model::ModelOptions::default())
    };
    let want = || Some(Want::Chat(ConvId::new("u:lan")));
    let (first, other) = (core(), core());
    open_in_app("me", "u:lan");
    attach(&first);
    assert_eq!(other.lock().wishes.take("me"), None);
    assert_eq!(first.lock().wishes.take("me"), want());
    // With the app up, straight to its core.
    open_in_app("me", "u:lan");
    assert_eq!(first.lock().wishes.take("me"), want());
}

/// Two signed-in windows of one account, each with its own core: the one that was not asked
/// draws first and leaves the wish where it is.
#[test]
fn another_core_s_window_does_not_take_a_wish() {
    use crate::perf_tests::{Bench, model_with};
    crate::app_lock_ui::cover_from_start(&zalor_model::app_lock::LockStore::default());
    let (asked, _asked_commands) = model_with(3);
    let (other, _other_commands) = model_with(3);
    let account = asked.lock().state().account().unwrap().user_id.clone();
    asked.lock().apply(zalor_model::ClientEvent::List(
        zalor_model::ListEvent::HiddenSet(Vec::new()),
    ));
    let mut wrong = Bench::new(other, egui::vec2(1280.0, 800.0));
    let mut right = Bench::new(asked.clone(), egui::vec2(1280.0, 800.0));
    asked.lock().wishes.put(account.as_str(), Want::NewGroup);
    wrong.settle(5);
    assert!(
        asked.lock().wishes.take(account.as_str()) == Some(Want::NewGroup),
        "another window took it"
    );
    asked.lock().wishes.put(account.as_str(), Want::NewGroup);
    right.settle(5);
    assert!(
        asked.lock().wishes.take(account.as_str()).is_none(),
        "its own window left it"
    );
}
