//! An hour of a call in fast time: a 1-1 call both ways through the relay session over a bad
//! network, then seven people of a group call mixed. Memory must not grow with the call's
//! length. Ignored by default (it encodes a lot); run with
//! `cargo test --release -p zalo-call-media --test long_call -- --ignored --nocapture`.

mod fake_relay;
mod net;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use fake_relay::{connect, relay_addr, session};
use net::{Net, Profile};
use zalo_call::relay::{RelayEvent, RelaySession};
use zalo_call::zrtp::{self, Packet, Role, msg_type};
use zalo_call_media::codec::EncoderConfig;
use zalo_call_media::jitter::JitterConfig;
use zalo_call_media::{AudioReceiver, AudioSender, FRAME_SAMPLES, Frame};

/// Twenty-millisecond ticks in an hour.
const HOUR: u64 = 180_000;

/// Resident memory, KiB (Linux only; 0 elsewhere, and then nothing is checked).
fn resident() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.split_whitespace().next()?.parse().ok())
        })
        .unwrap_or(0)
}

fn voice(tick: u64) -> Frame {
    std::array::from_fn(|i| {
        let t = tick * FRAME_SAMPLES as u64 + i as u64;
        if (t / 40) % 2 == 0 { 6000 } else { -6000 }
    })
}

struct End {
    session: RelaySession,
    sender: AudioSender,
    receiver: AudioReceiver,
    net: Net,
    /// What is on its way to the other end.
    flight: BTreeMap<(u64, u64), Vec<u8>>,
}

fn end(role: Role, local: u32, peer: u32, seed: u64, t0: Instant) -> End {
    let mut s = session(role, local, peer);
    connect(&mut s, 0x1111 * u32::try_from(seed).unwrap(), t0);
    let profile = Profile {
        loss: 0.05,
        delay: 60.0,
        jitter: 120.0,
        spike_every: 20_000,
        spike_for: 400,
        outages: vec![(600_000, 660_000)],
        ..Profile::default()
    };
    End {
        session: s,
        sender: AudioSender::new(EncoderConfig::default()).unwrap(),
        receiver: AudioReceiver::new(JitterConfig::default()).unwrap(),
        net: Net::new(profile, seed),
        flight: BTreeMap::new(),
    }
}

#[test]
#[ignore = "an hour of audio: run with --release"]
fn an_hour_of_a_call_does_not_grow() {
    let t0 = Instant::now();
    let mut ends = vec![
        end(Role::Caller, 111_222_333, 444_555_666, 1, t0),
        end(Role::Callee, 444_555_666, 111_222_333, 2, t0),
    ];
    let mut after_five_minutes = 0;
    for tick in 0..HOUR {
        let ms = tick * 20;
        let now = t0 + Duration::from_millis(ms);
        for e in &mut ends {
            let opus = e.sender.encode(&voice(tick)).unwrap();
            e.session.send_audio(&opus).unwrap();
            e.session.handle_timeout(now);
            let mut n = 0;
            while let Some(t) = e.session.poll_transmit() {
                let Some(Packet::Media {
                    msg_type: msg_type::AUDIO_RTP,
                    payload,
                    ..
                }) = zrtp::unwrap_packet(&t.data)
                else {
                    continue;
                };
                if let Some(at) = e.net.carry(ms) {
                    let mut down = vec![msg_type::AUDIO_RTP_DOWN];
                    down.extend_from_slice(payload);
                    e.flight.insert((at, tick * 8 + n), down);
                    n += 1;
                }
            }
        }
        for i in 0..2 {
            while let Some((&(at, _), _)) = ends[i].flight.first_key_value() {
                if at > ms {
                    break;
                }
                let (_, data) = ends[i].flight.pop_first().unwrap();
                ends[1 - i]
                    .session
                    .handle_datagram(relay_addr(), &data, now);
            }
        }
        for e in &mut ends {
            while let Some(ev) = e.session.poll_event() {
                if let RelayEvent::Audio(a) = ev {
                    e.receiver.push(a.index, a.payload, now);
                }
            }
            let _ = e.receiver.pull();
        }
        if tick == HOUR / 12 {
            after_five_minutes = resident();
        }
    }
    let end_kib = resident();
    let took = t0.elapsed();
    let s = ends[0].receiver.stats();
    println!(
        "1-1: an hour in {took:?} ({:.2} % of one core); memory {after_five_minutes} -> {end_kib} KiB; {s:?}",
        took.as_secs_f64() / 36.0
    );
    assert!(s.played > HOUR * 8 / 10, "{s:?}");
    assert!(
        end_kib <= after_five_minutes + 4096,
        "grew {after_five_minutes} -> {end_kib} KiB"
    );
}

/// Someone in a group call: their jitter buffer, their network, what is on the way.
type Member = (AudioReceiver, Net, BTreeSet<(u64, u32)>);

#[test]
#[ignore = "an hour of audio: run with --release"]
fn an_hour_of_a_group_call_does_not_grow() {
    let t0 = Instant::now();
    let mut sender = AudioSender::new(EncoderConfig::default()).unwrap();
    let packets: Vec<Vec<u8>> = (0..500)
        .map(|i| sender.encode(&voice(i)).unwrap())
        .collect();
    let mut members: Vec<Member> = (0..7)
        .map(|k: u32| {
            let profile = Profile {
                loss: 0.01 * f64::from(k),
                delay: 40.0,
                jitter: 30.0 * f64::from(k),
                ..Profile::default()
            };
            (
                AudioReceiver::new(JitterConfig::default()).unwrap(),
                Net::new(profile, u64::from(k) + 3),
                BTreeSet::new(),
            )
        })
        .collect();
    let mut after_five_minutes = 0;
    for tick in 0..HOUR {
        let ms = tick * 20;
        let now = t0 + Duration::from_millis(ms);
        let index = u32::try_from(tick).unwrap();
        for (receiver, net, flight) in &mut members {
            if let Some(at) = net.carry(ms) {
                flight.insert((at, index));
            }
            while let Some(&(at, i)) = flight.first() {
                if at > ms {
                    break;
                }
                flight.pop_first();
                receiver.push(i, packets[i as usize % packets.len()].clone(), now);
            }
            let _ = receiver.pull();
        }
        if tick == HOUR / 12 {
            after_five_minutes = resident();
        }
    }
    let end_kib = resident();
    let took = t0.elapsed();
    println!(
        "group of 7: an hour in {took:?} ({:.2} % of one core); memory {after_five_minutes} -> {end_kib} KiB",
        took.as_secs_f64() / 36.0
    );
    assert!(
        end_kib <= after_five_minutes + 4096,
        "grew {after_five_minutes} -> {end_kib} KiB"
    );
}
