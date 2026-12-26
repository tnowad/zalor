//! The rules for how long the process lives, run on the build machine.

#[path = "../src/lifecycle.rs"]
mod lifecycle;

use lifecycle::{
    Closed, Held, Lifecycle, Next, Stopped, chat_windows, look_again, playback, playback_stopped,
    stopped,
};

const ON: Held = Held {
    signed_in: true,
    delivery: true,
    in_call: false,
    revoked: false,
    windows: false,
    views: false,
};
const DELIVERY_OFF: Held = Held {
    delivery: false,
    ..ON
};
const SIGNED_OUT: Held = Held {
    signed_in: false,
    ..ON
};

fn closing(how: Closed, held: Held) -> Next {
    let mut life = Lifecycle::new();
    let window = life.attach();
    life.closed(window, how, held)
}

#[test]
fn a_swipe_away_keeps_the_connection_while_delivery_is_on() {
    assert_eq!(closing(Closed::Finished, ON), Next::KeepRunning);
    assert_eq!(closing(Closed::Finished, DELIVERY_OFF), Next::EndProcess);
    assert_eq!(closing(Closed::Finished, SIGNED_OUT), Next::EndProcess);
}

#[test]
fn a_call_is_not_cut_by_a_swipe() {
    let call = Held {
        in_call: true,
        ..DELIVERY_OFF
    };
    assert_eq!(closing(Closed::Finished, call), Next::KeepRunning);
}

#[test]
fn an_activity_android_will_remake_keeps_everything() {
    for held in [ON, DELIVERY_OFF, SIGNED_OUT] {
        assert_eq!(closing(Closed::Destroyed, held), Next::KeepRunning);
    }
}

#[test]
fn quitting_ends_the_process() {
    assert_eq!(closing(Closed::Quit, ON), Next::EndProcess);
}

#[test]
fn an_older_window_closing_late_changes_nothing() {
    let mut life = Lifecycle::new();
    let old = life.attach();
    let new = life.attach();
    assert!(!life.is_newest(old));
    for how in [Closed::Finished, Closed::Quit] {
        assert_eq!(life.closed(old, how, SIGNED_OUT), Next::KeepRunning);
    }
    // The new one is still counted as open.
    assert_eq!(life.changed(SIGNED_OUT, false), Next::KeepRunning);
    assert_eq!(life.closed(new, Closed::Quit, ON), Next::EndProcess);
}

#[test]
fn signing_out_with_no_window_ends_the_process_once() {
    let mut life = Lifecycle::new();
    let window = life.attach();
    assert_eq!(
        life.closed(window, Closed::Destroyed, ON),
        Next::KeepRunning
    );
    assert_eq!(life.changed(ON, false), Next::KeepRunning);
    assert_eq!(life.changed(SIGNED_OUT, false), Next::EndProcess);
    assert_eq!(life.changed(SIGNED_OUT, false), Next::KeepRunning);
}

#[test]
fn signing_out_with_a_window_open_keeps_it() {
    let mut life = Lifecycle::new();
    life.attach();
    assert_eq!(life.changed(ON, false), Next::KeepRunning);
    assert_eq!(life.changed(SIGNED_OUT, false), Next::KeepRunning);
}

#[test]
fn a_revoked_session_ends_everything_once_there_is_no_window() {
    let revoked = Held {
        revoked: true,
        in_call: true,
        ..ON
    };
    for how in [Closed::Destroyed, Closed::Finished] {
        assert_eq!(closing(how, revoked), Next::EndProcess);
    }
    let mut life = Lifecycle::new();
    let window = life.attach();
    // With the window open the user is asked there.
    assert_eq!(life.changed(revoked, false), Next::KeepRunning);
    life.attach();
    assert_eq!(
        life.closed(window, Closed::Destroyed, revoked),
        Next::KeepRunning
    );
}

#[test]
fn a_session_revoked_with_no_window_ends_the_process_once() {
    let revoked = Held {
        revoked: true,
        ..ON
    };
    let mut life = Lifecycle::new();
    let window = life.attach();
    life.closed(window, Closed::Destroyed, ON);
    assert_eq!(life.changed(revoked, false), Next::EndProcess);
    assert_eq!(life.changed(revoked, false), Next::KeepRunning);
}

#[test]
fn the_user_is_told_why_messages_stopped_unless_they_signed_out() {
    assert_eq!(stopped(true, false, None), None);
    assert_eq!(stopped(true, false, Some(true)), Some(Stopped::TakenOver));
    assert_eq!(stopped(true, false, Some(false)), Some(Stopped::Lost));
    assert_eq!(stopped(true, true, None), Some(Stopped::Expired));
    assert_eq!(stopped(false, false, None), None);
    assert_eq!(stopped(false, true, Some(true)), None);
}

#[test]
fn a_headless_start_stays_only_while_delivery_is_wanted() {
    let mut life = Lifecycle::new();
    life.headless();
    // The account is not there yet.
    let starting = Held {
        signed_in: false,
        ..ON
    };
    assert_eq!(life.changed(starting, false), Next::KeepRunning);
    assert_eq!(life.changed(ON, false), Next::KeepRunning);
    let off = Held {
        delivery: false,
        ..ON
    };
    assert_eq!(life.changed(off, false), Next::Wait);
    assert_eq!(life.changed(off, true), Next::EndProcess);
}

#[test]
fn a_window_over_a_headless_start_behaves_as_any_other() {
    let off = Held {
        delivery: false,
        ..ON
    };
    let mut life = Lifecycle::new();
    life.headless();
    let window = life.attach();
    assert_eq!(life.changed(off, false), Next::KeepRunning);
    assert_eq!(
        life.closed(window, Closed::Destroyed, off),
        Next::KeepRunning
    );
}

#[test]
fn a_swiped_away_app_that_stayed_for_a_call_ends_with_it() {
    let mut life = Lifecycle::new();
    let window = life.attach();
    let call = Held {
        in_call: true,
        ..DELIVERY_OFF
    };
    assert_eq!(
        life.closed(window, Closed::Finished, call),
        Next::KeepRunning
    );
    assert_eq!(life.changed(call, false), Next::KeepRunning);
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::EndProcess);
}

#[test]
fn opening_again_forgets_the_swipe() {
    let mut life = Lifecycle::new();
    let window = life.attach();
    life.closed(window, Closed::Finished, ON);
    let window = life.attach();
    life.closed(window, Closed::Destroyed, DELIVERY_OFF);
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::KeepRunning);
}

#[test]
fn after_disconnect_whatever_closes_ends_the_process() {
    let mut life = Lifecycle::new();
    let window = life.attach();
    life.disconnect();
    assert_eq!(life.closed(window, Closed::Destroyed, ON), Next::EndProcess);
}

#[test]
fn chat_windows_keep_the_process_until_the_last_one_closes() {
    let open = Held {
        windows: true,
        ..DELIVERY_OFF
    };
    let mut life = Lifecycle::new();
    let window = life.attach();
    assert_eq!(
        life.closed(window, Closed::Finished, open),
        Next::KeepRunning
    );
    assert_eq!(life.changed(open, false), Next::KeepRunning);
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::EndProcess);
}

#[test]
fn the_last_chat_window_closing_cuts_off_no_bubble_or_head() {
    let window = Held {
        windows: true,
        ..DELIVERY_OFF
    };
    let views = Held {
        views: true,
        ..DELIVERY_OFF
    };
    let mut life = Lifecycle::new();
    let main = life.attach();
    assert_eq!(
        life.closed(main, Closed::Finished, window),
        Next::KeepRunning
    );
    assert_eq!(life.changed(views, false), Next::KeepRunning);
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::EndProcess);
    // With no window there to begin with, a swipe stays for neither.
    let mut life = Lifecycle::new();
    let main = life.attach();
    assert_eq!(life.closed(main, Closed::Finished, views), Next::EndProcess);
}

#[test]
fn android_is_asked_about_chat_windows_only_when_it_can_matter() {
    // (main window attached, a window opened here): asked in one case of the four.
    for (attached, opened, asks) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (false, true, true),
    ] {
        for kept in [false, true] {
            let mut asked = false;
            let answer = chat_windows(attached, opened, kept, || {
                asked = true;
                !kept
            });
            assert_eq!(asked, asks, "{attached} {opened}");
            assert_eq!(answer, if asks { !kept } else { kept });
        }
    }
}

#[test]
fn a_main_window_is_attached_until_the_newest_closes() {
    let mut life = Lifecycle::new();
    assert!(!life.attached());
    let old = life.attach();
    let new = life.attach();
    life.closed(old, Closed::Destroyed, ON);
    assert!(life.attached());
    life.closed(new, Closed::Destroyed, ON);
    assert!(!life.attached());
}

#[test]
fn a_headless_process_is_not_ended_under_a_chat_window_the_system_brought_back() {
    let window = Held {
        windows: true,
        ..DELIVERY_OFF
    };
    let views = Held {
        views: true,
        ..DELIVERY_OFF
    };
    let mut life = Lifecycle::new();
    life.headless();
    assert_eq!(life.changed(window, false), Next::KeepRunning);
    // The last window closed with a bubble or a head still there.
    assert_eq!(life.changed(views, false), Next::KeepRunning);
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::EndProcess);
}

#[test]
fn a_headless_process_with_delivery_on_is_never_ended_for_want_of_anything_else() {
    // Also before the account is there.
    let starting = Held {
        signed_in: false,
        ..ON
    };
    let mut life = Lifecycle::new();
    life.headless();
    for held in [starting, ON, ON] {
        assert_eq!(life.changed(held, false), Next::KeepRunning);
        assert_eq!(life.changed(held, true), Next::KeepRunning);
    }
}

#[test]
fn what_was_found_with_a_main_window_is_not_applied_once_it_has_closed() {
    let mut life = Lifecycle::new();
    let main = life.attach();
    // Found while attached: the chat windows were not asked about.
    let stale = DELIVERY_OFF;
    let windows = Held {
        windows: true,
        ..DELIVERY_OFF
    };
    assert_eq!(
        life.closed(main, Closed::Finished, windows),
        Next::KeepRunning
    );
    assert_eq!(life.changed_if(true, stale, false), None);
    // Found again, and nothing was done with the stale answer.
    assert_eq!(
        life.changed_if(false, windows, false),
        Some(Next::KeepRunning)
    );
    assert_eq!(
        life.changed_if(false, DELIVERY_OFF, false),
        Some(Next::Wait)
    );
    assert_eq!(
        life.changed_if(false, DELIVERY_OFF, true),
        Some(Next::EndProcess)
    );
}

#[test]
fn a_bubble_head_or_sound_ending_is_looked_at_only_when_it_can_matter() {
    assert!(look_again(false, true));
    assert!(!look_again(true, true));
    assert!(!look_again(false, false));
    assert!(playback_stopped(true, false));
    assert!(!playback_stopped(true, true));
    assert!(!playback_stopped(false, false));
    assert!(!playback_stopped(false, true));
}

/// Swiped away while something held it, with nothing doing so now.
fn left_with_nothing() -> Lifecycle {
    let call = Held {
        in_call: true,
        ..DELIVERY_OFF
    };
    let mut life = Lifecycle::new();
    let main = life.attach();
    assert_eq!(life.closed(main, Closed::Finished, call), Next::KeepRunning);
    life
}

#[test]
fn nothing_left_ends_the_process_only_after_a_second_look() {
    let mut life = left_with_nothing();
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    // One wait, however often it is looked at meanwhile.
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::KeepRunning);
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::EndProcess);
}

#[test]
fn what_starts_during_the_wait_keeps_the_process() {
    let playing = Held {
        windows: true,
        ..DELIVERY_OFF
    };
    let mut life = left_with_nothing();
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    assert_eq!(life.changed(playing, true), Next::KeepRunning);
    // It came and went during the wait: that one's time starts over.
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    assert_eq!(life.changed(playing, false), Next::KeepRunning);
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::KeepRunning);
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::Wait);
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::EndProcess);
    // A window that opens is not ended under.
    let mut life = left_with_nothing();
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    life.attach();
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::KeepRunning);
}

#[test]
fn the_users_own_ways_to_stop_do_not_wait() {
    let mut life = left_with_nothing();
    assert_eq!(life.changed(DELIVERY_OFF, false), Next::Wait);
    life.disconnect();
    assert_eq!(life.changed(DELIVERY_OFF, true), Next::KeepRunning);
    let mut life = left_with_nothing();
    assert_eq!(life.changed(SIGNED_OUT, false), Next::EndProcess);
}

#[test]
fn the_controls_or_the_frames_say_what_is_heard() {
    assert!(playback(true, true, false));
    assert!(playback(false, false, true));
    // With the controls on their own, a word left from before is not kept up.
    assert!(!playback(false, true, true));
    assert!(!playback(false, false, false));
}
