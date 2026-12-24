//! The whole audio path without a sound card: a fake 48 kHz stereo
//! microphone, Opus, the SRTP relay session of `zalo-call` through a lossy,
//! reordering fake relay, the jitter buffer, and a fake 44.1 kHz speaker.

// Signal maths over a few seconds of samples.
#![allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]

use std::f64::consts::PI;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use zalo_call::call::MediaParams;
use zalo_call::relay::{RelayConfig, RelayEvent, RelaySession};
use zalo_call::signal::{CallKind, RelayServer};
use zalo_call::zrtp::{self, ControlHeader, Packet, Role, command, msg_type};
use zalo_call_media::codec::{Decoder, Encoder, EncoderConfig};
use zalo_call_media::device::FakeDevice;
use zalo_call_media::jitter::JitterConfig;
use zalo_call_media::{AudioReceiver, AudioSender, FRAME_SAMPLES, Frame, PcmQueue, SAMPLE_RATE};

fn tone_frame(hz: f64, start: usize, rate: u32, n: usize, amp: f64) -> Vec<f64> {
    (start..start + n)
        .map(|i| (2.0 * PI * hz * i as f64 / f64::from(rate)).sin() * amp)
        .collect()
}

/// Power of `hz` in `x` (Goertzel), normalised by length.
fn power(x: &[f64], hz: f64, rate: u32) -> f64 {
    let w = 2.0 * PI * hz / f64::from(rate);
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0, 0.0);
    for &v in x {
        let s = v + c * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    (s1 * s1 + s2 * s2 - c * s1 * s2) / (x.len() as f64).powi(2)
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}

fn frame_of(samples: &[f64]) -> Frame {
    let mut f = [0i16; FRAME_SAMPLES];
    for (d, s) in f.iter_mut().zip(samples) {
        *d = (s * 32767.0).round() as i16;
    }
    f
}

#[test]
fn opus_round_trip_keeps_a_tone() {
    let mut enc = Encoder::new(EncoderConfig::default()).unwrap();
    let mut dec = Decoder::new().unwrap();
    let mut out = Vec::new();
    for k in 0..50 {
        let f = frame_of(&tone_frame(
            440.0,
            k * FRAME_SAMPLES,
            SAMPLE_RATE,
            FRAME_SAMPLES,
            0.3,
        ));
        let pkt = enc.encode(&f).unwrap();
        // 32 kb/s is 80 bytes per 20 ms.
        assert!(!pkt.is_empty() && pkt.len() < 200, "{}", pkt.len());
        let pcm = dec.decode(&pkt).unwrap();
        assert_eq!(pcm.len(), FRAME_SAMPLES);
        out.extend(pcm.iter().map(|&s| f64::from(s) / 32768.0));
    }
    let tail = &out[out.len() / 2..];
    assert!(rms(tail) > 0.15, "rms {}", rms(tail));
    assert!(power(tail, 440.0, SAMPLE_RATE) > 50.0 * power(tail, 1000.0, SAMPLE_RATE));

    // A lost frame: FEC from the next packet, or concealment, keeps sound.
    let f = frame_of(&tone_frame(
        440.0,
        50 * FRAME_SAMPLES,
        SAMPLE_RATE,
        FRAME_SAMPLES,
        0.3,
    ));
    let next = enc.encode(&f).unwrap();
    let fec: Vec<f64> = dec
        .decode_fec(&next)
        .unwrap()
        .iter()
        .map(|&s| f64::from(s) / 32768.0)
        .collect();
    assert_eq!(fec.len(), FRAME_SAMPLES);
    assert!(rms(&fec) > 0.05, "fec rms {}", rms(&fec));
    let plc: Vec<f64> = dec
        .conceal()
        .unwrap()
        .iter()
        .map(|&s| f64::from(s) / 32768.0)
        .collect();
    assert!(rms(&plc) > 0.01);
}

#[test]
fn muted_sender_sends_silence() {
    let mut s = AudioSender::new(EncoderConfig::default()).unwrap();
    let mut dec = Decoder::new().unwrap();
    s.set_muted(true);
    assert!(s.is_muted());
    let f = frame_of(&tone_frame(440.0, 0, SAMPLE_RATE, FRAME_SAMPLES, 0.5));
    for _ in 0..5 {
        let pkt = s.encode(&f).unwrap();
        let pcm = dec.decode(&pkt).unwrap();
        assert!(pcm.iter().all(|&x| x.abs() < 64));
    }
}

const SESS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCD";
const CALL_ID: u32 = 1_234_567_890;

fn relay_addr() -> SocketAddr {
    "203.0.113.7:4200".parse().unwrap()
}

fn session(role: Role, local: u32, peer: u32) -> RelaySession {
    let p = MediaParams {
        role,
        call_id: CALL_ID,
        kind: CallKind::Voice,
        local_uid: local,
        peer_uid: peer,
        sess_id: SESS.into(),
        alt_sess_ids: vec![],
        servers: vec![RelayServer {
            rtp_addr: relay_addr().to_string(),
            rtcp_addr: relay_addr().to_string(),
            ..RelayServer::default()
        }],
        zrtc_config: serde_json::Value::Null,
        peer_p2p: vec![],
        muted: false,
    };
    RelaySession::new(&p, RelayConfig::default(), 1000, 0).unwrap()
}

/// Answer `InitZRTP` with a token; `None` for anything else.
fn init_answer(data: &[u8], token: u32) -> Option<Vec<u8>> {
    let Some(Packet::Control(cp)) = zrtp::unwrap_packet(data) else {
        return None;
    };
    if cp.header.cmd != command::INIT_CALL_CALLER && cp.header.cmd != command::INIT_CALL_CALLEE {
        return None;
    }
    let mut b = ControlHeader {
        msg_type: msg_type::SERVER_REPLY,
        ..ControlHeader::new(cp.header.cmd)
    }
    .build()
    .to_vec();
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&CALL_ID.to_le_bytes());
    b.extend_from_slice(&token.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    Some(b)
}

fn connect(s: &mut RelaySession, token: u32, now: Instant) {
    s.prepare(now);
    while let Some(t) = s.poll_transmit() {
        if let Some(reply) = init_answer(&t.data, token) {
            s.handle_datagram(relay_addr(), &reply, now);
        }
    }
    assert!(matches!(
        s.poll_event(),
        Some(RelayEvent::Prepared(Some(_)))
    ));
    s.start(None, now);
    while s.poll_transmit().is_some() {}
}

#[test]
fn loopback_through_fake_devices_and_relay() {
    let t0 = Instant::now();
    let mut alice = session(Role::Caller, 111_222_333, 444_555_666);
    let mut bob = session(Role::Callee, 444_555_666, 111_222_333);
    connect(&mut alice, 0x1111, t0);
    connect(&mut bob, 0x2222, t0);

    // Alice's sound card: 48 kHz stereo. Bob's: 44.1 kHz mono.
    let mut mic_dev = FakeDevice::new(48_000, 2, PcmQueue::new(10), PcmQueue::new(10));
    let mut spk_dev = FakeDevice::new(44_100, 1, PcmQueue::new(10), PcmQueue::new(10));
    let mut sender = AudioSender::new(EncoderConfig::default()).unwrap();
    let mut receiver = AudioReceiver::new(JitterConfig {
        min_delay: Duration::from_millis(60),
        ..JitterConfig::default()
    })
    .unwrap();

    let ticks = 150; // 3 s
    let mut played = Vec::new();
    let mut held: Option<Vec<u8>> = None;
    let mut sent = 0usize;
    for tick in 0..ticks {
        let now = t0 + Duration::from_millis(20 * tick as u64);
        // Mic callback: 20 ms of a 440 Hz tone on both channels.
        let mono = tone_frame(440.0, tick * 960, 48_000, 960, 0.3);
        let stereo: Vec<f32> = mono.iter().flat_map(|&v| [v as f32, v as f32]).collect();
        mic_dev.capture(&stereo);
        while let Some(frame) = mic_dev.mic.pop_frame() {
            let opus = sender.encode(&frame).unwrap();
            alice.send_audio(&opus).unwrap();
        }
        // The relay: forward type 3 as type 4, drop every 17th, swap pairs.
        while let Some(t) = alice.poll_transmit() {
            let Some(Packet::Media {
                msg_type: msg_type::AUDIO_RTP,
                payload,
                ..
            }) = zrtp::unwrap_packet(&t.data)
            else {
                continue;
            };
            sent += 1;
            if sent.is_multiple_of(17) {
                continue;
            }
            let mut down = vec![msg_type::AUDIO_RTP_DOWN];
            down.extend_from_slice(payload);
            if sent.is_multiple_of(5) {
                held = Some(down);
                continue;
            }
            bob.handle_datagram(relay_addr(), &down, now);
            if let Some(h) = held.take() {
                bob.handle_datagram(relay_addr(), &h, now);
            }
        }
        while let Some(e) = bob.poll_event() {
            if let RelayEvent::Audio(p) = e {
                assert_eq!(p.ssrc, 111_222_333);
                receiver.push(p.index, p.payload, now);
            }
        }
        // Speaker callback: one decoded frame in, 20 ms at 44.1 kHz out.
        spk_dev.speaker.push(&receiver.pull());
        played.extend(spk_dev.play(882).into_iter().map(f64::from));
    }

    let stats = receiver.stats();
    assert!(stats.played > 120, "{stats:?}");
    assert!(stats.fec + stats.concealed > 0, "{stats:?}");
    assert_eq!(receiver.decode_errors(), 0);
    assert_eq!(bob.stats().rx_bad, 0);

    // The last second is the tone, at the speaker's rate.
    let tail = &played[played.len() - 44_100..];
    assert!(rms(tail) > 0.1, "rms {}", rms(tail));
    let p440 = power(tail, 440.0, 44_100);
    assert!(p440 > 30.0 * power(tail, 1000.0, 44_100), "{p440}");
    assert!(p440 > 30.0 * power(tail, 220.0, 44_100), "{p440}");
}

/// One end of a call with its own socket.
struct Peer {
    session: RelaySession,
    socket: std::net::UdpSocket,
    sender: AudioSender,
    receiver: AudioReceiver,
    /// Its voice, so each side can tell it hears the other.
    hz: f64,
    sent: usize,
    heard: Vec<f64>,
}

fn local_socket() -> std::net::UdpSocket {
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    // Every read below follows a send over loopback; the limit is for a broken machine only.
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s
}

/// Two peers talk at once over local UDP sockets through a relay that loses, delays and
/// reorders: both still hear each other.
#[test]
fn two_peers_over_local_sockets_hear_each_other_on_a_bad_network() {
    let t0 = Instant::now();
    let relay = local_socket();
    let relay_at = relay.local_addr().unwrap();
    let mut peers = [
        (Role::Caller, 111_222_333, 444_555_666, 0x1111, 440.0),
        (Role::Callee, 444_555_666, 111_222_333, 0x2222, 660.0),
    ]
    .map(|(role, local, peer, token, hz)| {
        let mut s = session(role, local, peer);
        connect(&mut s, token, t0);
        Peer {
            session: s,
            socket: local_socket(),
            sender: AudioSender::new(EncoderConfig::default()).unwrap(),
            receiver: AudioReceiver::new(JitterConfig {
                min_delay: Duration::from_millis(100),
                ..JitterConfig::default()
            })
            .unwrap(),
            hz,
            sent: 0,
            heard: Vec::new(),
        }
    });

    // (due tick, to which peer, datagram): what is on its way through the relay.
    let mut in_flight: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut buf = [0u8; 2048];
    let ticks = 200; // 4 s
    for tick in 0..ticks {
        let now = t0 + Duration::from_millis(20 * tick as u64);
        for from in 0..2 {
            let p = &mut peers[from];
            let at = tick * FRAME_SAMPLES;
            let voice = tone_frame(p.hz, at, SAMPLE_RATE, FRAME_SAMPLES, 0.3);
            let opus = p.sender.encode(&frame_of(&voice)).unwrap();
            p.session.send_audio(&opus).unwrap();
            while let Some(t) = p.session.poll_transmit() {
                p.socket.send_to(&t.data, relay_at).unwrap();
                let (n, _) = relay.recv_from(&mut buf).unwrap();
                let Some(Packet::Media {
                    msg_type: msg_type::AUDIO_RTP,
                    payload,
                    ..
                }) = zrtp::unwrap_packet(&buf[..n])
                else {
                    continue;
                };
                p.sent += 1;
                // One in eleven lost; 40 to 120 ms late, so later packets overtake.
                if p.sent % 11 == 0 {
                    continue;
                }
                let delay = 2 + p.sent * 7 % 5;
                let mut down = vec![msg_type::AUDIO_RTP_DOWN];
                down.extend_from_slice(payload);
                in_flight.push((tick + delay, 1 - from, down));
            }
        }
        let (due, later): (Vec<_>, Vec<_>) = in_flight.into_iter().partition(|d| d.0 <= tick);
        in_flight = later;
        for (_, to, data) in due {
            let p = &mut peers[to];
            relay
                .send_to(&data, p.socket.local_addr().unwrap())
                .unwrap();
            let (n, _) = p.socket.recv_from(&mut buf).unwrap();
            p.session.handle_datagram(relay_addr(), &buf[..n], now);
        }
        for p in &mut peers {
            while let Some(e) = p.session.poll_event() {
                if let RelayEvent::Audio(a) = e {
                    p.receiver.push(a.index, a.payload, now);
                }
            }
            let out = p.receiver.pull();
            p.heard.extend(out.iter().map(|&s| f64::from(s) / 32768.0));
        }
    }

    for (p, other) in [(&peers[0], 660.0), (&peers[1], 440.0)] {
        let stats = p.receiver.stats();
        assert!(stats.played > 140, "{stats:?}");
        assert!(stats.fec + stats.concealed > 0, "{stats:?}");
        assert_eq!(p.receiver.decode_errors(), 0);
        assert_eq!(p.session.stats().rx_bad, 0);
        let tail = &p.heard[p.heard.len() - SAMPLE_RATE as usize..];
        let theirs = power(tail, other, SAMPLE_RATE);
        assert!(rms(tail) > 0.1, "rms {}", rms(tail));
        assert!(theirs > 20.0 * power(tail, p.hz, SAMPLE_RATE), "{theirs}");
    }
}
