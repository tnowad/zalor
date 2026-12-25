//! An hour's call made to run fast: one long group call with people joining and leaving, then a
//! long 1-1 video call with network breaks, both with streams that fail. Threads, open files and
//! memory are looked at after every round, and growth fails the test; a single number at the end
//! would not tell.
//!
//! The measuring runs in a process of its own, so that other tests do not disturb the counts.
//! For the long run: `ZALOR_SOAK_ROUNDS=300 cargo test -p zalor-backend --lib -- soak`.

use std::process::Command;

use zalo_call::rtp::GroupAudioRtpHeader;
use zalo_call::srtp;
use zalo_call::zrtp::ControlHeader;

use super::bad_link::BadLink;
use super::*;

const CHILD: &str = "ZALOR_SOAK_CHILD";
/// Members who come and go in each round.
const COMERS: u32 = 6;
/// How many of them the screen shows.
const ON_SCREEN: usize = 4;

#[derive(Debug, Clone, Copy)]
struct Held {
    threads: usize,
    files: usize,
    memory_kb: usize,
}

fn held() -> Held {
    let count = |dir: &str| std::fs::read_dir(dir).map_or(0, Iterator::count);
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let memory_kb = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|l| l.split_whitespace().next()?.parse().ok())
        .unwrap_or(0);
    Held {
        threads: count("/proc/self/task"),
        files: count("/proc/self/fd"),
        memory_kb,
    }
}

/// Fails when the last quarter of the rounds holds more than the second: what is made once, on
/// the first rounds, is not growth.
fn assert_level(samples: &[Held]) {
    let n = samples.len();
    let most = |of: &[Held], what: fn(&Held) -> usize| of.iter().map(what).max().unwrap_or(0);
    let (before, after) = (&samples[n / 4..n / 2], &samples[n - n / 4..]);
    for (name, what, slack) in [
        ("threads", (|h| h.threads) as fn(&Held) -> usize, 3),
        ("open files", |h| h.files, 3),
        ("memory (kB)", |h| h.memory_kb, 40_000),
    ] {
        let (a, b) = (most(before, what), most(after, what));
        assert!(b <= a + slack, "{name} grew from {a} to {b}: {samples:?}");
    }
}

/// A member's 20 ms of sound as the SFU forwards it.
fn audio_from(uid: u32, seq: u16) -> Vec<u8> {
    let keys = srtp::session_keys(srtp::master_from_sess_id(SRTP_KEY.as_bytes()).unwrap()).unwrap();
    let header = GroupAudioRtpHeader {
        seq,
        ts: u32::from(seq) * 320,
        ssrc: uid,
        marker: false,
        pt: 111,
        capture_ms: 1.7e12,
        level: 20,
    }
    .build();
    let rtp = srtp::protect_rtp(&header, &[0x48, 0, 0], &keys, seq, uid, 0, false).unwrap();
    [&[msg_type::AUDIO_RTP_DOWN][..], &rtp].concat()
}

/// A piece of a member's picture (one the decoder cannot use: it still gets its thread).
fn video_from(uid: u32, seq: u16) -> Vec<u8> {
    let keys = srtp::session_keys(srtp::master_from_sess_id(SRTP_KEY.as_bytes()).unwrap()).unwrap();
    let mut header = [0u8; 12];
    header[0] = 0x80;
    header[1] = 0x80 | 0x62;
    header[2..4].copy_from_slice(&seq.to_be_bytes());
    header[8..12].copy_from_slice(&uid.to_be_bytes());
    let rtp =
        srtp::protect_rtp(&header, &[0, 0, 0, 1, 0x67, 1], &keys, seq, uid, 0, false).unwrap();
    [&[msg_type::VIDEO_DOWN][..], &rtp].concat()
}

fn left(uid: u32) -> Vec<u8> {
    let mut data = ControlHeader {
        msg_type: msg_type::SERVER_REPLY,
        uid,
        ..ControlHeader::new(command::END_CALL)
    }
    .build()
    .to_vec();
    data.extend_from_slice(&5u32.to_le_bytes());
    data
}

async fn play(rig: &mut Rig, ms: u64) {
    for _ in 0..ms / 20 {
        rig.play_sound_card();
        while rig.events.try_recv().is_ok() {}
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    rig.played.clear();
    // What the made-up servers note down is the test's own, not the client's.
    rig.signals.sent.lock().unwrap().clear();
    rig.sfu.seen.lock().unwrap().clear();
}

/// The stream of the device in use fails: it is opened again, as when a headset changes.
fn change_device(rig: &mut Rig) {
    let errors = rig.audio.2.lock().unwrap().clone().expect("audio runs");
    errors.send("a stream broke".into()).unwrap();
    rig.device = None;
}

async fn hang_up(rig: &mut Rig) {
    rig.inputs.send(CallInput::HangUp).unwrap();
    play(rig, 400).await;
    *rig.audio.0.lock().unwrap() = None;
    rig.device = None;
}

/// One long group call: in each round other people come, talk and show themselves, and go.
async fn group_call(rig: &mut Rig, rounds: u32) -> Vec<Held> {
    rig.group_call().await;
    let to = rig.sfu.main_peer().expect("joined");
    let mut samples = Vec::new();
    for round in 0..rounds {
        let uids: Vec<u32> = (0..COMERS).map(|i| 1000 + round * COMERS + i).collect();
        let view = uids[..ON_SCREEN].iter().map(|&uid| (uid, 320)).collect();
        rig.inputs.send(CallInput::TileWidths(view)).unwrap();
        for seq in 0..6u16 {
            for &uid in &uids {
                let _ = rig.sfu.send.send((to, audio_from(uid, seq)));
                let _ = rig.sfu.send.send((to, video_from(uid, seq)));
            }
            play(rig, 40).await;
        }
        change_device(rig);
        play(rig, 200).await;
        // Those on screen are being decoded, or the rounds would prove nothing.
        let busy = held().threads;
        for &uid in &uids {
            let _ = rig.sfu.send.send((to, left(uid)));
        }
        play(rig, 200).await;
        let now = held();
        assert!(
            busy == now.threads + ON_SCREEN,
            "a decoder for each on screen only, none after: {busy} then {now:?}"
        );
        samples.push(now);
    }
    hang_up(rig).await;
    samples
}

/// One long 1-1 video call over a link that breaks and changes its address.
async fn pair_call(rig: &mut Rig, link: &BadLink, rounds: u32) -> Vec<Held> {
    rig.inputs
        .send(CallInput::Dial {
            conv: conv_for("42"),
            peer: UserId::new("42"),
            video: true,
        })
        .unwrap();
    rig.until(phase_is(CallPhase::Connected)).await;
    let mut samples = Vec::new();
    for _ in 0..rounds {
        link.break_for_ms(150);
        play(rig, 300).await;
        link.change_address();
        change_device(rig);
        rig.inputs.send(CallInput::Camera(false)).unwrap();
        play(rig, 100).await;
        rig.inputs.send(CallInput::Camera(true)).unwrap();
        play(rig, 200).await;
        samples.push(held());
    }
    hang_up(rig).await;
    samples
}

async fn soak(rounds: u32) {
    let relay = fake_relay().await;
    let link = BadLink::new(relay, 11).await;
    let mut rig = Rig::over(link.addr).await;
    let idle = held();
    for (name, samples) in [
        ("group", group_call(&mut rig, rounds).await),
        ("1-1", pair_call(&mut rig, &link, rounds).await),
    ] {
        println!(
            "{name}, {rounds} rounds: first {:?}, last {:?}",
            samples.first(),
            samples.last()
        );
        assert_level(&samples);
    }
    // Both calls are over: their threads and sockets are gone.
    let after = held();
    assert!(
        after.threads <= idle.threads + 3 && after.files <= idle.files + 3,
        "after the calls {after:?}, before them {idle:?}"
    );
}

#[test]
fn a_long_run_of_calls_holds_no_more_than_a_short_one() {
    if std::env::var_os(CHILD).is_some() {
        let rounds = std::env::var("ZALOR_SOAK_ROUNDS")
            .ok()
            .and_then(|r| r.parse().ok())
            .unwrap_or(12);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(soak(rounds));
        return;
    }
    if !std::path::Path::new("/proc/self/fd").exists() {
        return;
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "a_long_run_of_calls_holds_no_more_than_a_short_one",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
        .expect("the test runs itself");
    let said = String::from_utf8_lossy(&out.stdout);
    print!("{said}");
    assert!(
        out.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn growth_is_told_from_what_is_made_once() {
    let at = |threads| Held {
        threads,
        files: 10,
        memory_kb: 1000,
    };
    assert_level(&[at(5), at(9), at(9), at(9), at(9), at(9), at(9), at(9)]);
    let leaking: Vec<Held> = (0..16).map(|i| at(5 + i)).collect();
    assert!(std::panic::catch_unwind(|| assert_level(&leaking)).is_err());
}
