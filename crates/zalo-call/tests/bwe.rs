//! The send-side rate controller of 1-1 video (`zalo_call::bwe`) under simulated transport-cc
//! and report blocks, and its wiring into the relay session (a crafted transport-cc reporting
//! heavy loss moves our video down the ladder).

#![allow(
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // simulated clocks and counters
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde_json::json;
use zalo_call::bwe::{BweConfig, LossSource, RateController, StepReason};
use zalo_call::call::MediaParams;
use zalo_call::relay::{RelayConfig, RelayEvent, RelaySession};
use zalo_call::rtcp::{self, TwccFeedback};
use zalo_call::signal::{CallKind, RelayServer};
use zalo_call::video::{Rung, plan_from_zrtc_config};
use zalo_call::zrtp::{self, ControlHeader, Packet, Role, command, msg_type};

// ---- controller ------------------------------------------------------------------------------

/// The peer's clock: our send time plus this (an unknown constant to the controller).
const PEER_OFFSET_MS: f64 = 5_000_000.0;
/// Base one-way delay of the simulated path.
const PATH_MS: f64 = 30.0;
/// Packets we send per simulated second.
const PER_SECOND: usize = 50;

/// One transport-cc feedback for unwrapped sequence numbers `base..=end`, arrival times in ms
/// of the peer's clock (`None`: lost), through the real encoder and parser.
fn twcc(base: i64, arrivals: &[Option<f64>]) -> TwccFeedback {
    let map: BTreeMap<i64, i64> = arrivals
        .iter()
        .enumerate()
        .filter_map(|(i, a)| a.map(|ms| (base + i as i64, (ms * 4.0).round() as i64)))
        .collect();
    let end = base + arrivals.len() as i64 - 1;
    let pkt = rtcp::encode_twcc(2, 1, base, end, &map, 0).unwrap();
    rtcp::parse_twcc(&pkt).unwrap()
}

/// A controller and a simulated path, one second at a time.
struct Sim {
    c: RateController,
    t0: Instant,
    next_seq: i64,
    /// `(second of the tick, new rung)` of every change.
    changes: Vec<(u64, Rung)>,
}

/// How one simulated second goes.
#[derive(Clone, Copy)]
struct Second {
    /// The `i`-th packet of the second is lost when `lose(i)`.
    lose: fn(usize) -> bool,
    /// Extra one-way delay (ms) of a packet sent at this time (ms since start).
    queue: fn(f64) -> f64,
    /// Transport-cc packets covered (all of them when `None`).
    twcc_packets: Option<usize>,
    /// Report block `fraction lost` (n / 256), when the peer sends one.
    report: Option<u8>,
    /// Video is sent (else nothing may move).
    sending: bool,
}

const CLEAN: Second = Second {
    lose: |_| false,
    queue: |_| 0.0,
    twcc_packets: None,
    report: None,
    sending: true,
};

/// One packet in 7 lost: 14.3 %, above 10 % and under the 30 % of a double step.
const LOSS_15: Second = Second {
    lose: |i| i % 7 == 0,
    ..CLEAN
};

const SILENT: Second = Second {
    twcc_packets: Some(0),
    ..CLEAN
};

impl Sim {
    fn new(zrtc_config: &serde_json::Value) -> Self {
        Self {
            c: RateController::from_zrtc_config(zrtc_config),
            t0: Instant::now(),
            next_seq: 1,
            changes: Vec::new(),
        }
    }

    fn at(&self, ms: f64) -> Instant {
        self.t0 + Duration::from_secs_f64(ms / 1000.0)
    }

    /// Second `sec`: packets go out evenly over `[sec, sec + 1)`, the feedback comes just before
    /// the end, and the controller ticks at `sec + 1`.
    fn run(&mut self, sec: u64, how: Second) {
        let start_ms = sec as f64 * 1000.0;
        let step = 1000.0 / PER_SECOND as f64;
        let base = self.next_seq;
        let mut arrivals = Vec::new();
        for i in 0..PER_SECOND {
            let sent = start_ms + i as f64 * step;
            let seq = (self.next_seq & 0xffff) as u16;
            self.next_seq += 1;
            self.c.on_packet_sent(seq, 1000, self.at(sent));
            arrivals.push(
                (!(how.lose)(i)).then(|| sent + PEER_OFFSET_MS + PATH_MS + (how.queue)(sent)),
            );
        }
        let covered = how.twcc_packets.unwrap_or(PER_SECOND);
        let fb_at = self.at(start_ms + 999.0);
        if covered > 0 {
            self.c.on_twcc(&twcc(base, &arrivals[..covered]), fb_at);
        }
        if let Some(f) = how.report {
            self.c.on_report_block(f, fb_at);
        }
        self.c.tick(self.at(start_ms + 1000.0), how.sending);
        while let Some(r) = self.c.poll_change() {
            self.changes.push((sec + 1, r));
        }
    }

    fn run_many(&mut self, secs: std::ops::Range<u64>, how: Second) {
        for s in secs {
            self.run(s, how);
        }
    }
}

fn ladder_index(c: &RateController, r: Rung) -> usize {
    c.ladder().iter().position(|x| *x == r).unwrap()
}

/// Starts on the top rung (1100 kb/s) of the default ladder.
fn at_top() -> serde_json::Value {
    json!({ "startupBitrate": 1100 })
}

#[test]
fn clean_feedback_climbs_one_rung_per_hold_up_to_the_top() {
    let mut sim = Sim::new(&serde_json::Value::Null);
    let start = sim.c.index();
    assert_eq!(sim.c.current().kbps, 300);
    let top = sim.c.ladder().len() - 1;
    sim.run_many(0..60, CLEAN);
    let up_hold = u64::from(sim.c.config().up_hold);
    assert_eq!(sim.changes.len(), top - start);
    let mut prev = (0, start);
    for &(t, r) in &sim.changes {
        let i = ladder_index(&sim.c, r);
        assert_eq!(i, prev.1 + 1, "one rung at a time");
        assert!(t - prev.0 >= up_hold, "held {up_hold} s: {:?}", sim.changes);
        prev = (t, i);
    }
    // 4, 8, 12, 16 s: every rung after four clean seconds.
    assert_eq!(
        sim.changes.iter().map(|c| c.0).collect::<Vec<_>>(),
        [4, 8, 12, 16]
    );
    assert_eq!(sim.c.index(), top);
    let st = sim.c.stats();
    assert_eq!(st.steps_up, 4);
    assert_eq!(st.steps_down, 0);
    assert_eq!(st.loss, Some(0.0));
    assert_eq!(st.loss_source, Some(LossSource::Twcc));
    assert!(st.queue.unwrap() < Duration::from_millis(1));
    assert_eq!(st.twcc_packets, 60 * PER_SECOND as u64);
    assert!(st.send_kbps > 300, "{}", st.send_kbps);
    assert_eq!(st.last_step.unwrap().reason, StepReason::Clean);
}

#[test]
fn loss_steps_down_once_per_gap_to_the_bottom() {
    let mut sim = Sim::new(&at_top());
    let top = sim.c.ladder().len() - 1;
    assert_eq!(sim.c.index(), top);
    sim.run_many(0..20, LOSS_15);
    // One rung every 2 s from the first lossy second, then nothing below the bottom.
    assert_eq!(
        sim.changes
            .iter()
            .map(|&(t, r)| (t, ladder_index(&sim.c, r)))
            .collect::<Vec<_>>(),
        (0..top)
            .map(|k| (1 + 2 * k as u64, top - 1 - k))
            .collect::<Vec<_>>()
    );
    assert_eq!(sim.c.index(), 0);
    let st = sim.c.stats();
    assert_eq!(st.steps_down, top as u64);
    assert!((st.loss.unwrap() - 8.0 / 50.0).abs() < 1e-9);
    assert_eq!(
        st.last_step.unwrap().reason,
        StepReason::Loss(LossSource::Twcc)
    );
    // No step up happened before, so the backoff stays at its minimum.
    assert_eq!(st.backoff, sim.c.config().backoff_min);
}

#[test]
fn severe_loss_steps_down_two_rungs() {
    let mut sim = Sim::new(&at_top());
    let top = sim.c.ladder().len() - 1;
    sim.run(
        0,
        Second {
            lose: |i| i % 2 == 0,
            ..CLEAN
        },
    );
    assert_eq!(sim.c.index(), top - 2);
    assert_eq!(sim.c.stats().steps_down, 1);
}

#[test]
fn growing_queueing_delay_steps_down_without_loss() {
    let mut sim = Sim::new(&at_top());
    let top = sim.c.ladder().len() - 1;
    // From 5 s on, packets arrive 10 % further apart than they were sent: the queue grows.
    let growing = Second {
        queue: |sent| ((sent - 5000.0) * 0.1).max(0.0),
        ..CLEAN
    };
    sim.run_many(0..10, growing);
    let first = sim.changes.first().copied().expect("a step down");
    // Second 7 (median sent at 7.5 s) queues 250 ms; second 6 only 150.
    assert_eq!(first.0, 8);
    assert_eq!(ladder_index(&sim.c, first.1), top - 1);
    let st = sim.c.stats();
    assert_eq!(st.last_step.unwrap().reason, StepReason::Queue);
    assert_eq!(st.loss, Some(0.0));
    assert!(st.queue.unwrap() > Duration::from_millis(150));
}

#[test]
fn feedback_stopping_while_sending_steps_down() {
    let mut sim = Sim::new(&at_top());
    let top = sim.c.ladder().len() - 1;
    sim.run_many(0..10, CLEAN);
    assert!(sim.changes.is_empty());
    // The last transport-cc came at 9.999 s; 2 s later, one step down, then one per 2 s.
    sim.run_many(10..15, SILENT);
    assert_eq!(
        sim.changes
            .iter()
            .map(|&(t, r)| (t, ladder_index(&sim.c, r)))
            .collect::<Vec<_>>(),
        [(12, top - 1), (14, top - 2)]
    );
    assert_eq!(
        sim.c.stats().last_step.unwrap().reason,
        StepReason::FeedbackTimeout
    );

    // Not sending video: no feedback is expected and nothing moves.
    let mut idle = Sim::new(&at_top());
    idle.run_many(
        0..10,
        Second {
            sending: false,
            ..SILENT
        },
    );
    assert!(idle.changes.is_empty());
    // And the timeout counts from when sending (re)started, not from the last feedback.
    idle.run_many(10..12, SILENT);
    assert!(idle.changes.is_empty());
    idle.run(12, SILENT);
    assert_eq!(
        idle.changes,
        [(13, idle.c.ladder()[idle.c.ladder().len() - 2])]
    );
}

#[test]
fn a_step_up_followed_by_loss_doubles_the_backoff() {
    let mut sim = Sim::new(&serde_json::Value::Null);
    let start = sim.c.index();
    let min = sim.c.config().backoff_min;
    sim.run_many(0..4, CLEAN);
    assert_eq!(sim.changes.len(), 1, "up at 4 s");
    assert_eq!(sim.c.index(), start + 1);
    sim.run(4, LOSS_15);
    assert_eq!(sim.c.index(), start);
    assert_eq!(sim.c.stats().backoff, min * 2);
    // Clean again: the four clean seconds come at 9 s, but no step up before 5 + 20 s.
    sim.run_many(5..25, CLEAN);
    assert_eq!(sim.changes.len(), 3, "{:?}", sim.changes);
    assert_eq!(sim.changes[2].0, 25);
    assert_eq!(sim.c.index(), start + 1);
    // Too much again, right after the step up: 40 s.
    let after_up = sim.changes[2].0;
    sim.run(after_up, LOSS_15);
    assert_eq!(sim.c.stats().backoff, min * 4);
    // A further step down with no step up in between leaves it.
    sim.run_many(after_up + 1..after_up + 3, LOSS_15);
    assert_eq!(sim.c.stats().backoff, min * 4);
    assert!(sim.c.stats().steps_down >= 3);
}

#[test]
fn report_blocks_alone_step_down_but_never_up() {
    let mut sim = Sim::new(&json!({ "startupBitrate": 700 }));
    let start = sim.c.index();
    // Transport-cc on too few packets to count (but the feedback is alive), and a report
    // block saying 20 % lost.
    let rr_only = Second {
        twcc_packets: Some(5),
        report: Some(51),
        ..CLEAN
    };
    sim.run(0, rr_only);
    assert_eq!(sim.c.index(), start - 1);
    let st = sim.c.stats();
    assert_eq!(st.loss_source, Some(LossSource::ReportBlock));
    assert_eq!(
        st.last_step.unwrap().reason,
        StepReason::Loss(LossSource::ReportBlock)
    );
    // Clean report blocks for half a minute: no step up.
    sim.run_many(
        1..31,
        Second {
            report: Some(0),
            ..rr_only
        },
    );
    assert_eq!(sim.c.index(), start - 1);
    assert_eq!(sim.c.stats().steps_up, 0);
    assert_eq!(sim.c.stats().clean, 0);
    assert_eq!(sim.c.stats().report_blocks, 31);
}

#[test]
fn thresholds_come_from_zrtc_config() {
    let c = BweConfig::from_zrtc_config(&json!({
        "bweSendSideHighLoss": "20",
        "bweSendSideLowLoss": 5,
    }));
    assert!((c.high_loss - 0.20).abs() < 1e-9);
    assert!((c.low_loss - 0.05).abs() < 1e-9);
    let d = BweConfig::from_zrtc_config(&serde_json::Value::Null);
    assert_eq!(d, BweConfig::default());
    // The ladder is the plan's.
    let cfg = json!({ "startupBitrate": 500 });
    let c = RateController::from_zrtc_config(&cfg);
    let plan = plan_from_zrtc_config(&cfg);
    assert_eq!(c.ladder(), plan.ladder.as_slice());
    assert_eq!(c.current(), plan.start_rung());
}

// ---- relay session ---------------------------------------------------------------------------

const SESS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCD";
const CALL_ID: u32 = 1_234_567_890;
const A_UID: u32 = 111_222_333;
const B_UID: u32 = 444_555_666;
const TOKEN: u32 = 0x1111;

fn relay_addr() -> SocketAddr {
    "203.0.113.7:4200".parse().unwrap()
}

fn session(kind: CallKind, cfg: RelayConfig) -> RelaySession {
    let p = MediaParams {
        role: Role::Caller,
        call_id: CALL_ID,
        kind,
        local_uid: A_UID,
        peer_uid: B_UID,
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
    RelaySession::new(&p, cfg, 65_500, 0).unwrap()
}

fn init_answer(data: &[u8]) -> Option<Vec<u8>> {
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
    b.extend_from_slice(&TOKEN.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    Some(b)
}

fn connect(s: &mut RelaySession, now: Instant) {
    s.prepare(now);
    while let Some(t) = s.poll_transmit() {
        if let Some(reply) = init_answer(&t.data) {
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

/// 20 one-packet frames (transport-wide sequence 1..=20), then a transport-cc from the peer on
/// the audio RTCP channel saying every other one was lost, then the one-second tick. Returns
/// the rungs the session reported.
fn lossy_second(s: &mut RelaySession, t0: Instant) -> Vec<Rung> {
    connect(s, t0);
    for i in 0..20u64 {
        let au = [0, 0, 0, 1, if i == 0 { 0x65 } else { 0x41 }, 1, 2, 3];
        s.send_video_frame(&au, i == 0, t0 + Duration::from_millis(30 * i))
            .unwrap();
    }
    while s.poll_transmit().is_some() {}
    let arrivals: BTreeMap<i64, i64> = (1..=20i64)
        .filter(|seq| seq % 2 == 0)
        .map(|seq| (seq, (PEER_OFFSET_MS as i64 + 30 * seq + 40) * 4))
        .collect();
    let fb = rtcp::encode_twcc(B_UID, A_UID, 1, 20, &arrivals, 0).unwrap();
    let dgram = zrtp::wrap_media_packet(msg_type::AUDIO_FEC, TOKEN, &fb);
    s.handle_datagram(relay_addr(), &dgram, t0 + Duration::from_millis(700));
    s.handle_timeout(t0 + Duration::from_secs(1));
    std::iter::from_fn(|| s.poll_event())
        .filter_map(|e| match e {
            RelayEvent::VideoRung(r) => Some(r),
            _ => None,
        })
        .collect()
}

#[test]
fn relay_steps_video_down_on_transport_cc_loss() {
    let t0 = Instant::now();
    let mut a = session(CallKind::Video, RelayConfig::default());
    let start = a.video_rung().expect("a video call adapts");
    assert_eq!(start.kbps, 300);
    let rungs = lossy_second(&mut a, t0);
    assert_eq!(rungs.len(), 1, "{rungs:?}");
    assert!(rungs[0].kbps < start.kbps);
    assert_eq!(a.video_rung(), Some(rungs[0]));
    let st = a.bwe_stats().unwrap();
    assert_eq!(st.loss, Some(0.5));
    assert_eq!(st.twcc_packets, 20);
    assert_eq!(st.steps_down, 1);
    assert!(st.queue.is_some(), "send times matched the feedback");

    // Adaptation off, or a voice call: no controller, no rung events.
    let cfg = RelayConfig {
        bwe: false,
        ..RelayConfig::default()
    };
    let mut off = session(CallKind::Video, cfg);
    assert!(lossy_second(&mut off, t0).is_empty());
    assert_eq!(off.video_rung(), None);
    let mut voice = session(CallKind::Voice, RelayConfig::default());
    assert!(lossy_second(&mut voice, t0).is_empty());
    assert!(voice.bwe_stats().is_none());
}

/// Feeds `seconds` of one kind of second.
fn run(sim: &mut Sim, from: u64, seconds: u64, how: Second) -> u64 {
    sim.run_many(from..from + seconds, how);
    from + seconds
}

#[test]
fn a_hopeless_link_pauses_video_and_brings_it_back_without_swinging() {
    let mut sim = Sim::new(&serde_json::Value::Null);
    let bad = Second {
        lose: |i| i % 3 == 0,
        ..CLEAN
    };
    let t = run(&mut sim, 0, 40, bad);
    assert_eq!(sim.c.index(), 0);
    assert!(sim.c.video_paused());
    assert_eq!(sim.c.poll_pause(), Some(true));
    // Only sound goes out now; clean windows bring the video back, not at once.
    let sound = Second {
        sending: false,
        ..CLEAN
    };
    let t = run(&mut sim, t, 7, sound);
    assert!(sim.c.video_paused(), "not at once");
    let mut t = t;
    while sim.c.video_paused() {
        t = run(&mut sim, t, 1, sound);
        assert!(t < 120, "comes back");
    }
    assert_eq!(sim.c.poll_pause(), Some(false));
    // A link that fails again at once waits longer the next time.
    let first_backoff = sim.c.stats().backoff;
    let t = run(&mut sim, t, 12, bad);
    assert!(sim.c.video_paused());
    assert!(sim.c.stats().backoff > first_backoff);
    // One flapping every few seconds does not switch video on and off with it.
    let mut t = t;
    let mut changes = 0;
    sim.c.poll_pause();
    for _ in 0..30 {
        t = run(&mut sim, t, 5, sound);
        t = run(&mut sim, t, 2, bad);
        changes += u32::from(sim.c.poll_pause().is_some());
    }
    assert_eq!(changes, 0, "stays paused");
}
