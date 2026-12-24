//! Voice to video between two peers over a link that loses, delays and reorders.

use std::time::{Duration, Instant};

use zalo_call::upgrade::{Message, Outcome, Upgrade};

/// What a peer did and saw.
#[derive(Default)]
struct Peer {
    upgrade: Upgrade,
    seen: Vec<Outcome>,
}

/// A message on its way: when it lands, at whom (0 or 1).
type InFlight = Vec<(Instant, usize, Message)>;

struct Link {
    peers: [Peer; 2],
    air: InFlight,
    now: Instant,
    /// Delay of the nth message; `None` loses it.
    delays: Vec<Option<u64>>,
    sent: usize,
}

impl Link {
    fn new(delays: &[Option<u64>]) -> Self {
        Self {
            peers: Default::default(),
            air: Vec::new(),
            now: Instant::now(),
            delays: delays.to_vec(),
            sent: 0,
        }
    }

    fn apply(&mut self, at: usize, out: Vec<Outcome>) {
        for o in out {
            if let Outcome::Send(m) = o {
                let delay = self.delays.get(self.sent).copied().unwrap_or(Some(0));
                self.sent += 1;
                if let Some(secs) = delay {
                    self.air
                        .push((self.now + Duration::from_secs(secs), 1 - at, m));
                }
            } else {
                self.peers[at].seen.push(o);
            }
        }
    }

    fn ask(&mut self, at: usize) {
        let out = self.peers[at].upgrade.ask(self.now);
        self.apply(at, out);
    }

    fn answer(&mut self, at: usize, accept: bool) {
        let out = self.peers[at].upgrade.answer(accept);
        self.apply(at, out);
    }

    /// Runs `secs` seconds, one at a time.
    fn run(&mut self, secs: u64) {
        for _ in 0..secs {
            self.now += Duration::from_secs(1);
            let now = self.now;
            let (due, rest): (InFlight, InFlight) = std::mem::take(&mut self.air)
                .into_iter()
                .partition(|m| m.0 <= now);
            self.air = rest;
            for (_, to, m) in due {
                let out = self.peers[to].upgrade.receive(m, now);
                self.apply(to, out);
            }
            for at in 0..2 {
                let out = self.peers[at].upgrade.handle_timeout(now);
                self.apply(at, out);
            }
        }
    }

    fn video(&self) -> [bool; 2] {
        [0, 1].map(|i| self.peers[i].seen.contains(&Outcome::Video))
    }
}

#[test]
fn the_camera_waits_for_the_other_side() {
    let mut l = Link::new(&[]);
    l.ask(0);
    l.run(1);
    assert_eq!(l.peers[1].seen, [Outcome::Prompt]);
    assert_eq!(l.video(), [false, false]);
    l.answer(1, true);
    l.run(1);
    assert_eq!(l.video(), [true, true]);
}

#[test]
fn a_no_keeps_the_voice_call() {
    let mut l = Link::new(&[]);
    l.ask(0);
    l.run(1);
    l.answer(1, false);
    l.run(1);
    assert_eq!(l.peers[0].seen, [Outcome::Refused]);
    assert_eq!(l.video(), [false, false]);
    // Asking again works.
    l.ask(0);
    l.run(1);
    l.answer(1, true);
    l.run(1);
    assert_eq!(l.video(), [true, true]);
}

#[test]
fn a_lost_question_times_out() {
    let mut l = Link::new(&[None]);
    l.ask(0);
    l.run(30);
    assert_eq!(l.peers[0].seen, [Outcome::NoAnswer]);
    assert!(l.peers[1].seen.is_empty());
}

#[test]
fn a_late_yes_turns_nothing_on_at_the_asker() {
    // The answer is 25 s on its way; asked at 0, the asker gives up at 30.
    let mut l = Link::new(&[Some(0), Some(25)]);
    l.ask(0);
    l.run(10);
    l.answer(1, true);
    l.run(40);
    assert_eq!(l.peers[0].seen, [Outcome::NoAnswer]);
}

#[test]
fn an_unanswered_prompt_goes_after_a_minute() {
    let mut l = Link::new(&[]);
    l.ask(0);
    l.run(62);
    assert_eq!(l.peers[1].seen, [Outcome::Prompt, Outcome::PromptGone]);
    l.answer(1, true);
    assert_eq!(l.video(), [false, false]);
}

#[test]
fn both_asking_at_once_agrees() {
    let mut l = Link::new(&[Some(2), Some(1)]);
    l.ask(0);
    l.ask(1);
    l.run(5);
    assert_eq!(l.video(), [true, true]);
}
