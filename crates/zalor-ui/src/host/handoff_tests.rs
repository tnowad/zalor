use super::*;

#[test]
fn a_wish_is_for_one_account_and_goes_stale() {
    let at = Instant::now();
    let held = || ("me".to_owned(), Want::NewGroup, at);
    assert_eq!(fresh(held(), "me", at), Some(Want::NewGroup));
    assert!(fresh(held(), "other", at).is_none());
    assert!(fresh(held(), "me", at + STALE).is_none());
}
