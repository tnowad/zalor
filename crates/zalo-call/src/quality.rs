//! How the media link of a 1-1 call is doing, for the "unstable connection" and "reconnecting"
//! notices. Pure: the caller samples the relay session about once a second.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// What to tell the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Link {
    #[default]
    Good,
    /// Their packets reach us with gaps.
    PeerUnstable,
    /// Their reports say ours reach them with gaps.
    OwnUnstable,
    /// Nothing from them for a while.
    Reconnecting,
}

/// One sample of the relay session.
#[derive(Debug, Clone, Copy, Default)]
pub struct Sample {
    /// Audio packets received so far.
    pub rx: u64,
    /// The highest audio index (`roc << 16 | seq`) seen.
    pub highest: u64,
    /// Time since the last audio packet; `None` before the first.
    pub silence: Option<Duration>,
    /// The share of our packets the peer last reported lost, of 256.
    pub reported_loss: Option<u8>,
}

/// No audio for this long: reconnecting.
const SILENT: Duration = Duration::from_secs(4);
/// The window incoming loss is measured over.
const WINDOW: Duration = Duration::from_secs(6);
/// Loss above this share is unstable; below half of it the link is good again.
const BAD_LOSS: f64 = 0.10;
/// Fewer packets than this in the window say nothing.
const MIN_PACKETS: u64 = 50;

#[derive(Debug, Default)]
pub struct Monitor {
    samples: VecDeque<(Instant, u64, u64)>,
    link: Link,
}

impl Monitor {
    /// Takes a sample; the new state when it changed.
    pub fn sample(&mut self, now: Instant, s: Sample) -> Option<Link> {
        self.samples.push_back((now, s.rx, s.highest));
        while self
            .samples
            .front()
            .is_some_and(|x| now.saturating_duration_since(x.0) > WINDOW)
        {
            self.samples.pop_front();
        }
        let link = self.judge(s);
        (link != self.link).then(|| {
            self.link = link;
            link
        })
    }

    fn judge(&self, s: Sample) -> Link {
        if s.silence.is_some_and(|d| d >= SILENT) {
            return Link::Reconnecting;
        }
        let limit = |now_bad: bool| if now_bad { BAD_LOSS / 2.0 } else { BAD_LOSS };
        let incoming = self.samples.front().and_then(|&(_, rx, highest)| {
            let expected = s.highest.saturating_sub(highest);
            let got = s.rx.saturating_sub(rx);
            #[expect(clippy::cast_precision_loss, reason = "a few hundred packets")]
            (expected >= MIN_PACKETS).then(|| 1.0 - (got.min(expected) as f64 / expected as f64))
        });
        if incoming.is_some_and(|l| l > limit(self.link == Link::PeerUnstable)) {
            return Link::PeerUnstable;
        }
        let ours = s.reported_loss.map(|f| f64::from(f) / 256.0);
        if ours.is_some_and(|l| l > limit(self.link == Link::OwnUnstable)) {
            return Link::OwnUnstable;
        }
        Link::Good
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(m: &mut Monitor, t0: Instant, from: u64, secs: u64, keep: u64) -> Vec<Link> {
        // 50 packets a second, `keep` of each 50 arriving.
        (from..from + secs)
            .filter_map(|i| {
                m.sample(
                    t0 + Duration::from_secs(i),
                    Sample {
                        rx: i * keep,
                        highest: i * 50,
                        silence: Some(Duration::ZERO),
                        reported_loss: None,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn loss_and_silence_are_told_and_cleared() {
        let t0 = Instant::now();
        let mut m = Monitor::default();
        assert!(run(&mut m, t0, 0, 10, 50).is_empty());
        let mut lossy = Monitor::default();
        assert_eq!(run(&mut lossy, t0, 0, 10, 40), [Link::PeerUnstable]);
        let silent = Sample {
            silence: Some(Duration::from_secs(5)),
            ..Sample::default()
        };
        assert_eq!(m.sample(t0, silent), Some(Link::Reconnecting));
        assert_eq!(m.sample(t0, silent), None);
        assert_eq!(
            m.sample(
                t0 + Duration::from_secs(60),
                Sample {
                    silence: Some(Duration::ZERO),
                    ..Sample::default()
                }
            ),
            Some(Link::Good)
        );
        let reported = Sample {
            reported_loss: Some(64),
            ..Sample::default()
        };
        assert_eq!(m.sample(t0, reported), Some(Link::OwnUnstable));
    }
}
