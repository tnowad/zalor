//! What a listener gets out of a bad network: how much of the speech is missing, how long after
//! it was said it is heard, and whether the call comes back after nothing got through. Run with
//! `--nocapture` for the table.

mod net;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use net::{Net, Profile};
use zalo_call_media::jitter::{JitterBuffer, JitterConfig, Playout};

#[derive(Debug, Default)]
struct Heard {
    frames: u64,
    /// Played from their own packet, or rebuilt from the next one.
    good: u64,
    fec: u64,
    /// Holes: concealed or silent while the other side was talking.
    missing: u64,
    /// Longest run of holes, in frames.
    longest_gap: u64,
    /// Mouth to ear, ms: the mean and the 95th percentile.
    delay: u64,
    delay95: u64,
    /// Mouth to ear over the last five seconds.
    delay_end: u64,
}

/// `secs` of one talker through `profile`; holes are counted only outside `ignore` (ms).
fn listen(profile: &Profile, secs: u64, ignore: &[(u64, u64)]) -> Heard {
    let mut net = Net::new(profile.clone(), 7);
    let mut jitter = JitterBuffer::new(JitterConfig::default());
    let t0 = Instant::now();
    let mut flight: BTreeMap<(u64, u32), ()> = BTreeMap::new();
    let mut heard = Heard::default();
    let mut delays = Vec::new();
    let mut run = 0;
    let first = 2_000; // let the buffer settle
    for tick in 0..secs * 50 {
        let now = tick * 20;
        let index = u32::try_from(tick).unwrap();
        if let Some(at) = net.carry(now) {
            flight.insert((at, index), ());
        }
        while let Some((&(at, i), ())) = flight.first_key_value() {
            if at > now {
                break;
            }
            flight.pop_first();
            jitter.push(i, i.to_le_bytes().to_vec(), t0 + Duration::from_millis(at));
        }
        let out = jitter.pull();
        if now < first || ignore.iter().any(|&(a, b)| (a..b).contains(&now)) {
            run = 0;
            continue;
        }
        heard.frames += 1;
        let said = |p: &[u8]| u64::from(u32::from_le_bytes(p.try_into().unwrap())) * 20;
        match out {
            Playout::Packet(p) => {
                heard.good += 1;
                delays.push((now, now - said(&p)));
                run = 0;
            }
            Playout::Fec(_) => {
                heard.fec += 1;
                run = 0;
            }
            Playout::Conceal | Playout::Silence => {
                heard.missing += 1;
                run += 1;
                heard.longest_gap = heard.longest_gap.max(run);
            }
        }
    }
    let end: Vec<u64> = delays
        .iter()
        .filter(|d| d.0 >= secs * 1000 - 5_000)
        .map(|d| d.1)
        .collect();
    heard.delay_end = end.iter().sum::<u64>() / end.len().max(1) as u64;
    let mut all: Vec<u64> = delays.iter().map(|d| d.1).collect();
    all.sort_unstable();
    heard.delay = all.iter().sum::<u64>() / all.len().max(1) as u64;
    heard.delay95 = all.get(all.len() * 95 / 100).copied().unwrap_or(0);
    heard
}

fn percent(part: u64, of: u64) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "a few thousand frames")]
    let p = 100.0 * part as f64 / of.max(1) as f64;
    p
}

fn profiles() -> Vec<(&'static str, Profile)> {
    let base = Profile {
        delay: 40.0,
        jitter: 10.0,
        ..Profile::default()
    };
    vec![
        ("clean", base.clone()),
        (
            "loss 10%",
            Profile {
                loss: 0.10,
                ..base.clone()
            },
        ),
        (
            "bursts",
            Profile {
                burst_in: 0.01,
                burst_out: 0.25,
                ..base.clone()
            },
        ),
        (
            "jitter 150",
            Profile {
                jitter: 150.0,
                ..base.clone()
            },
        ),
        (
            "jitter 300",
            Profile {
                jitter: 300.0,
                ..base.clone()
            },
        ),
        (
            "spikes 250",
            Profile {
                spike_every: 3_000,
                spike_for: 250,
                ..base.clone()
            },
        ),
        (
            "far away",
            Profile {
                delay: 300.0,
                jitter: 60.0,
                loss: 0.03,
                ..base
            },
        ),
    ]
}

#[test]
fn speech_survives_a_bad_network() {
    for (name, profile) in profiles() {
        let h = listen(&profile, 120, &[]);
        println!(
            "{name:>12}: missing {:5.2}% (longest {} ms), fec {:5.2}%, delay {} ms, p95 {} ms",
            percent(h.missing, h.frames),
            h.longest_gap * 20,
            percent(h.fec, h.frames),
            h.delay,
            h.delay95
        );
        // What the network itself lost cannot be played; FEC rebuilds single losses.
        let limit = match name {
            "clean" => 0.1,
            "loss 10%" => 2.5,
            "bursts" => 5.0,
            "jitter 150" | "spikes 250" => 1.5,
            "jitter 300" => 4.0,
            _ => 1.5,
        };
        assert!(
            percent(h.missing, h.frames) <= limit,
            "{name}: {:.2}% missing",
            percent(h.missing, h.frames)
        );
        let worst = if name == "far away" { 600 } else { 450 };
        assert!(h.delay95 <= worst, "{name}: {} ms", h.delay95);
    }
}

/// A dead minute, then the network is back: the sound is back at once and the delay is what it
/// was.
#[test]
fn a_dead_minute_is_recovered_from() {
    let profile = Profile {
        delay: 40.0,
        jitter: 20.0,
        outages: vec![(20_000, 80_000)],
        ..Profile::default()
    };
    let h = listen(&profile, 100, &[(19_900, 80_400)]);
    println!("dead minute: {h:?}");
    assert!(h.missing <= 5, "{h:?}");
    assert!(h.delay_end <= 200, "{h:?}");
}

/// A network change that holds packets back and then delivers three seconds of them at once: the
/// backlog is skipped, not played three seconds late.
#[test]
fn a_backlog_is_not_played_late() {
    let profile = Profile {
        delay: 40.0,
        jitter: 20.0,
        spike_every: 30_000,
        spike_for: 3_000,
        ..Profile::default()
    };
    // The first spike is at 0; the second at 30 s.
    let h = listen(&profile, 59, &[(29_900, 33_500)]);
    println!("backlog: {h:?}");
    assert!(h.delay_end <= 200, "{h:?}");
}
