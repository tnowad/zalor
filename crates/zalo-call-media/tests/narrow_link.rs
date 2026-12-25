//! A link too narrow for sound and video together. The rate controller of the call stops the
//! video, and the sound's gaps and delay are measured before and after. A made-up link on a clock
//! of its own.

mod net;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use net::{Net, Profile};
use zalo_call::bwe::RateController;
use zalo_call::rtcp;
use zalo_call_media::jitter::{JitterBuffer, JitterConfig, Playout};

/// An audio packet on the wire: Opus at 32 kb/s with its headers.
const AUDIO_BYTES: u64 = 130;
const VIDEO_BYTES: u64 = 1000;

struct Heard {
    missing: f64,
    delay_p95: u64,
}

/// `secs` of a call over a link of `kbps`; our video is sent at the controller's rung, and
/// stopped when it says so (`obey`). What is heard from `from` seconds on.
fn call(kbps: u64, secs: u64, from: u64, obey: bool) -> (Heard, bool) {
    let mut net = Net::new(
        Profile {
            delay: 40.0,
            kbps,
            ..Profile::default()
        },
        5,
    );
    let mut bwe = RateController::from_zrtc_config(&serde_json::Value::Null);
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    let mut jitter = JitterBuffer::new(JitterConfig::default());
    let mut flight: BTreeSet<(u64, u32)> = BTreeSet::new();
    let mut seq = 0i64;
    // Arrivals of the last second, by transport-wide sequence.
    let mut arrived: BTreeMap<i64, i64> = BTreeMap::new();
    let mut first_of_window = 0i64;
    let mut video_owed = 0u64;
    let (mut frames, mut missing, mut delays) = (0u64, 0u64, Vec::new());
    for tick in 0..secs * 50 {
        let now = tick * 20;
        let send = |net: &mut Net, bwe: &mut RateController, bytes: u64, seq: &mut i64| {
            *seq += 1;
            let tw = u16::try_from(*seq & 0xffff).unwrap();
            bwe.on_packet_sent(tw, usize::try_from(bytes).unwrap(), at(now));
            net.carry_bytes(now, bytes)
        };
        if let Some(arrival) = send(&mut net, &mut bwe, AUDIO_BYTES, &mut seq) {
            flight.insert((arrival, u32::try_from(tick).unwrap()));
            arrived.insert(seq, i64::try_from(arrival).unwrap() * 4);
        }
        if !(obey && bwe.video_paused()) {
            // The rung's bit rate, in packets.
            video_owed += u64::from(bwe.current().kbps) * 20 / 8;
            while video_owed >= VIDEO_BYTES {
                video_owed -= VIDEO_BYTES;
                if let Some(arrival) = send(&mut net, &mut bwe, VIDEO_BYTES, &mut seq) {
                    arrived.insert(seq, i64::try_from(arrival).unwrap() * 4);
                }
            }
        }
        if tick % 50 == 49 {
            let (lo, hi) = (first_of_window + 1, seq);
            if let Ok(packet) = rtcp::encode_twcc(2, 1, lo, hi, &arrived, 0) {
                bwe.on_twcc(&rtcp::parse_twcc(&packet).unwrap(), at(now));
            }
            bwe.tick(at(now + 20), true);
            first_of_window = seq;
            arrived.clear();
        }
        while let Some(&(arrival, index)) = flight.first() {
            if arrival > now {
                break;
            }
            flight.pop_first();
            jitter.push(index, index.to_le_bytes().to_vec(), at(arrival));
        }
        let out = jitter.pull();
        if now < from * 1000 {
            continue;
        }
        frames += 1;
        match out {
            Playout::Packet(p) => {
                let said = u64::from(u32::from_le_bytes(p.try_into().unwrap())) * 20;
                delays.push(now - said);
            }
            Playout::Fec(_) => {}
            Playout::Conceal | Playout::Silence => missing += 1,
        }
    }
    delays.sort_unstable();
    #[expect(clippy::cast_precision_loss, reason = "a few thousand frames")]
    let missing = 100.0 * missing as f64 / frames.max(1) as f64;
    let delay_p95 = delays.get(delays.len() * 95 / 100).copied().unwrap_or(0);
    (Heard { missing, delay_p95 }, bwe.video_paused())
}

#[test]
fn stopping_the_video_gives_the_link_to_the_sound() {
    for kbps in [70, 90, 120] {
        let (before, _) = call(kbps, 60, 20, false);
        let (after, paused) = call(kbps, 60, 20, true);
        println!(
            "{kbps} kb/s: video on: {:.1}% missing, p95 {} ms; video stopped: {:.1}% missing, p95 {} ms",
            before.missing, before.delay_p95, after.missing, after.delay_p95
        );
        assert!(paused, "{kbps}: video should be off");
        assert!(after.missing < 3.0, "{kbps}: {:.1}% missing", after.missing);
        assert!(after.delay_p95 <= 600, "{kbps}: p95 {}", after.delay_p95);
        assert!(before.missing > after.missing + 5.0, "{kbps}");
    }
}

#[test]
fn a_wide_link_keeps_its_video() {
    let (heard, paused) = call(2_000, 60, 5, true);
    assert!(!paused);
    assert!(heard.missing < 0.5);
}
