//! The rules of src/gate.rs, which the Android library cannot test on the host.

#[path = "../src/gate.rs"]
mod gate;

use gate::{Cause, Gate, MOST_STARTS, Refused, WINDOW_SECS};

fn on() -> Gate {
    Gate {
        delivery: true,
        ..Gate::default()
    }
}

const ALL: [Cause; 3] = [Cause::Restart, Cause::Boot, Cause::Wake];

#[test]
fn nothing_starts_until_a_window_has_said_it_may() {
    for cause in ALL {
        assert_eq!(
            Gate::default().allows(cause, 0),
            Err(Refused::DeliveryOff),
            "{cause:?}"
        );
    }
}

#[test]
fn disconnect_and_a_takeover_hold_against_every_cause_until_zalor_is_opened() {
    for cause in ALL {
        let mut gate = Gate {
            disconnected: true,
            at_boot: true,
            ..on()
        };
        assert_eq!(gate.allows(cause, 100), Err(Refused::Disconnected));
        gate.disconnected = false;
        gate.stopped = true;
        assert_eq!(gate.allows(cause, 100), Err(Refused::Stopped));
        gate.opened();
        assert_eq!(gate.allows(cause, 100), Ok(()));
    }
}

#[test]
fn a_reboot_starts_zalor_only_with_the_setting() {
    let mut gate = on();
    assert_eq!(gate.allows(Cause::Boot, 0), Err(Refused::NotAtBoot));
    assert_eq!(gate.allows(Cause::Restart, 0), Ok(()));
    gate.at_boot = true;
    assert_eq!(gate.allows(Cause::Boot, 0), Ok(()));
}

#[test]
fn a_crash_at_start_cannot_loop() {
    let mut gate = on();
    for n in 0..MOST_STARTS as u64 {
        assert_eq!(gate.allows(Cause::Restart, 1000 + n), Ok(()));
        gate.record(1000 + n);
    }
    assert_eq!(gate.allows(Cause::Restart, 1010), Err(Refused::TooOften));
    // It passes with time, and the old ones are forgotten.
    let later = 1010 + WINDOW_SECS;
    assert_eq!(gate.allows(Cause::Restart, later), Ok(()));
    gate.record(later);
    assert_eq!(gate.starts, [later]);
}

#[test]
fn a_clock_set_far_back_does_not_block_for_good() {
    let mut gate = on();
    for _ in 0..MOST_STARTS {
        gate.record(1_000_000);
    }
    assert_eq!(gate.allows(Cause::Restart, 500), Ok(()));
}

#[test]
fn the_file_reads_back_and_a_damaged_one_does_not() {
    let gate = Gate {
        disconnected: true,
        stopped: false,
        delivery: true,
        at_boot: true,
        starts: vec![5, 9],
    };
    assert_eq!(Gate::parse(&gate.text()), Some(gate));
    assert_eq!(Gate::parse(&on().text()), Some(on()));
    for damaged in ["", "disconnected=1\n", "disconnected=yes\n", "nonsense"] {
        assert_eq!(Gate::parse(damaged), None, "{damaged:?}");
    }
}
