use super::*;

#[test]
fn a_surface_that_cannot_present_is_retried_a_few_times_and_then_given_up() {
    let mut failures = 0;
    let mut waited = Duration::ZERO;
    let mut tries = 0;
    loop {
        match after_present(&mut failures, Present::Failed) {
            Next::Retry(wait) => {
                assert!(wait > waited, "no backing off");
                waited = wait;
                tries += 1;
            }
            Next::GiveUp => break,
            Next::Wait => panic!("left black"),
        }
        assert!(tries < FAILURES, "no end to it");
    }
    assert_eq!(tries, FAILURES - 1);
    // Still nothing but giving up, however long it goes on.
    failures = u32::MAX;
    assert_eq!(after_present(&mut failures, Present::Failed), Next::GiveUp);
}

#[test]
fn a_frame_on_screen_starts_the_count_again_and_one_off_screen_waits() {
    let mut failures = 4;
    assert_eq!(after_present(&mut failures, Present::Away), Next::Wait);
    assert_eq!(failures, 4);
    assert_eq!(after_present(&mut failures, Present::Shown), Next::Wait);
    assert_eq!(failures, 0);
}

#[test]
fn only_a_surface_off_screen_with_textures_frees_them_by_hand() {
    assert!(frees_by_hand(false, true));
    assert!(!frees_by_hand(true, true));
    assert!(!frees_by_hand(false, false));
}

#[test]
fn a_late_frame_is_asked_for_again_without_being_counted() {
    let mut failures = 5;
    assert!(matches!(
        after_present(&mut failures, Present::Late),
        Next::Retry(_)
    ));
    assert_eq!(failures, 5);
}

#[test]
fn nothing_brings_a_held_back_draw_forward() {
    let now = Instant::now();
    let held = now + Duration::from_secs(1);
    // A repaint asked for at once, as input, a wake or egui itself does.
    assert_eq!(draw_at(Some(now), Some(held)), Some(held));
    assert_eq!(draw_at(Some(held), Some(now)), Some(held));
    assert_eq!(draw_at(Some(now), None), Some(now));
    assert_eq!(draw_at(None, Some(held)), None);
}
