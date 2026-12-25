//! A made-up network: loss, bursts of loss, delay, jitter (and so reordering), delay spikes,
//! and stretches where nothing gets through (a dead minute, a change of network). Deterministic,
//! on a clock of its own, so an hour runs in seconds.

/// A small deterministic generator (xorshift).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// In `0..1`.
    #[allow(clippy::cast_precision_loss)] // 53 bits, which an f64 holds
    pub fn next_f(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        #[expect(clippy::cast_precision_loss, reason = "53 bits")]
        let x = (self.0 >> 11) as f64;
        x / (1u64 << 53) as f64
    }
}

#[derive(Debug, Clone, Default)]
pub struct Profile {
    /// Loss outside bursts.
    pub loss: f64,
    /// Chance per packet that a burst of loss begins, and that it ends.
    pub burst_in: f64,
    pub burst_out: f64,
    /// One-way delay, ms.
    pub delay: f64,
    /// Extra delay, uniform in `0..jitter` ms.
    pub jitter: f64,
    /// Every `every` ms, packets are held for `for_ms` and then arrive together (a Wi-Fi scan).
    pub spike_every: u64,
    pub spike_for: u64,
    /// `(from, to)` ms: everything sent in here is lost.
    pub outages: Vec<(u64, u64)>,
}

pub struct Net {
    profile: Profile,
    rng: Rng,
    in_burst: bool,
}

impl Net {
    pub fn new(profile: Profile, seed: u64) -> Self {
        Self {
            profile,
            rng: Rng::new(seed),
            in_burst: false,
        }
    }

    /// When a packet sent at `at` ms arrives; `None`: lost.
    pub fn carry(&mut self, at: u64) -> Option<u64> {
        let p = &self.profile;
        if p.outages.iter().any(|&(a, b)| (a..b).contains(&at)) {
            return None;
        }
        let turn = if self.in_burst {
            p.burst_out
        } else {
            p.burst_in
        };
        if self.rng.next_f() < turn {
            self.in_burst = !self.in_burst;
        }
        if self.in_burst || self.rng.next_f() < p.loss {
            return None;
        }
        let mut delay = p.delay + self.rng.next_f() * p.jitter;
        if p.spike_every > 0 && at % p.spike_every < p.spike_for {
            #[expect(clippy::cast_precision_loss, reason = "milliseconds of a test")]
            let held = (p.spike_for - at % p.spike_every) as f64;
            delay += held;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a delay is not negative"
        )]
        let delay = delay as u64;
        Some(at + delay)
    }
}
