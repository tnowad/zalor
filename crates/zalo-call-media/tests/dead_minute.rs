//! A 1-1 call through the relay session while the network is gone for a minute and comes back on
//! another address: nothing is torn down, and the sound returns by itself.

mod fake_relay;

use std::time::{Duration, Instant};

use fake_relay::{connect, relay_addr, session};
use zalo_call::relay::{RelayEvent, RelaySession};
use zalo_call::zrtp::{self, Packet, Role, msg_type};
use zalo_call_media::codec::EncoderConfig;
use zalo_call_media::jitter::JitterConfig;
use zalo_call_media::{AudioReceiver, AudioSender, FRAME_SAMPLES};

/// Sends what `from` has for the relay on to `to`, or loses it when the network is down.
fn carry(from: &mut RelaySession, to: &mut RelaySession, up: bool, now: Instant) {
    while let Some(t) = from.poll_transmit() {
        let Some(Packet::Media {
            msg_type: msg_type::AUDIO_RTP,
            payload,
            ..
        }) = zrtp::unwrap_packet(&t.data)
        else {
            continue;
        };
        if up {
            let mut down = vec![msg_type::AUDIO_RTP_DOWN];
            down.extend_from_slice(payload);
            to.handle_datagram(relay_addr(), &down, now);
        }
    }
}

#[test]
fn a_dead_minute_and_a_new_network_do_not_end_the_call() {
    let t0 = Instant::now();
    let mut a = session(Role::Caller, 111_222_333, 444_555_666);
    let mut b = session(Role::Callee, 444_555_666, 111_222_333);
    connect(&mut a, 0x1111, t0);
    connect(&mut b, 0x2222, t0);
    let mut sender = AudioSender::new(EncoderConfig::default()).unwrap();
    let mut receiver = AudioReceiver::new(JitterConfig::default()).unwrap();
    let frame = [4000i16; FRAME_SAMPLES];
    // Ticks of 20 ms: 5 s of call, 60 s of nothing, 5 s of call.
    let (down_from, down_to, end) = (250, 3250, 3500);
    let mut heard_after = None;
    for tick in 0..end {
        let now = t0 + Duration::from_millis(tick * 20);
        let up = !(down_from..down_to).contains(&tick);
        if tick == down_to {
            a.network_changed(now);
        }
        let opus = sender.encode(&frame).unwrap();
        a.send_audio(&opus).unwrap();
        a.handle_timeout(now);
        b.handle_timeout(now);
        carry(&mut a, &mut b, up, now);
        carry(&mut b, &mut a, up, now);
        while let Some(ev) = b.poll_event() {
            match ev {
                RelayEvent::Audio(p) => receiver.push(p.index, p.payload, now),
                RelayEvent::Media(m) => {
                    assert!(
                        !format!("{m:?}").contains("Timeout"),
                        "tick {tick}: {m:?}"
                    );
                }
                _ => {}
            }
        }
        let got = receiver.pull();
        if tick > down_to && heard_after.is_none() && got.iter().any(|&s| s.abs() > 500) {
            heard_after = Some((tick - down_to) * 20);
        }
    }
    let ms = heard_after.expect("sound again");
    assert!(ms <= 600, "sound came back after {ms} ms");
}
