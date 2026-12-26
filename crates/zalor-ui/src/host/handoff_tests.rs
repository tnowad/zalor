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
    open_in_app("me", "u:lan");
    assert!(take("other").is_none());
    assert!(take("me").is_none(), "a refused wish stayed");
    open_in_app("me", "u:lan");
    assert_eq!(take("me"), Some(Want::Chat(ConvId::new("u:lan"))));
}
