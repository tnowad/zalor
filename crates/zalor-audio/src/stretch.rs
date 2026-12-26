//! Playing faster or slower at the same pitch, for speech: short stretches of the audio are
//! played at their own rate and joined where they match best (WSOLA). The position moves at the
//! speed asked for; what is heard jumps after it.

use crate::decode::Pcm;

/// How much is played between two joins, in milliseconds of output.
const SEGMENT_MS: u32 = 30;
/// Over how much of it the join is faded.
const OVERLAP_MS: u32 = 10;
/// How far around the position a matching place is looked for.
const SEARCH_MS: u32 = 10;
/// The read head further than this from the position was moved (a seek): no join to make.
const LOST_MS: u32 = 200;

#[derive(Debug, Default)]
pub(crate) struct Stretch {
    /// Where is read now, in source frames.
    head: f64,
    /// Where was read before the join being faded.
    from: f64,
    /// Output frames until the next join.
    left: u32,
    /// Output frames of the fade still to do.
    fade: u32,
    started: bool,
}

/// What a call to [`Stretch::fill`] does besides the samples.
#[derive(Clone, Copy)]
pub(crate) struct Rates {
    pub(crate) out: u32,
    pub(crate) channels: usize,
    pub(crate) speed: f64,
}

impl Stretch {
    pub(crate) fn reset(&mut self) {
        self.started = false;
        self.left = 0;
        self.fade = 0;
    }

    /// Fills `out` from `pos` on. `false` at the end of the audio.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "frame counts are far below 2^52, samples are floats"
    )]
    pub(crate) fn fill(&mut self, pcm: &Pcm, pos: &mut f64, out: &mut [f32], rates: Rates) -> bool {
        let frames = pcm.frames();
        let step = f64::from(pcm.rate) / f64::from(rates.out);
        let segment = (rates.out * SEGMENT_MS / 1000).max(2);
        let overlap = (rates.out * OVERLAP_MS / 1000).max(1);
        let lost = f64::from(pcm.rate * LOST_MS / 1000);
        for chunk in out.chunks_exact_mut(rates.channels) {
            if *pos >= frames as f64 {
                self.reset();
                return false;
            }
            let moved = (self.head - *pos).abs() > lost;
            if !self.started || moved || self.left == 0 {
                if self.started && !moved {
                    self.from = self.head;
                    self.head = closest(pcm, self.head, *pos);
                    self.fade = overlap;
                } else {
                    self.head = *pos;
                    self.fade = 0;
                }
                self.started = true;
                self.left = segment;
            }
            let old = self.fade as f32 / overlap as f32;
            for (c, slot) in chunk.iter_mut().enumerate() {
                let mut s = at(pcm, self.head, c, rates.channels);
                if self.fade > 0 {
                    s = s * (1.0 - old) + at(pcm, self.from, c, rates.channels) * old;
                }
                *slot = s;
            }
            if self.fade > 0 {
                self.from += step;
                self.fade -= 1;
            }
            self.head += step;
            *pos += step * rates.speed;
            self.left -= 1;
        }
        true
    }
}

/// Output channel `c` at source frame `frame`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "positions are never negative and frame counts are small"
)]
fn at(pcm: &Pcm, frame: f64, c: usize, out_channels: usize) -> f32 {
    let channels = usize::from(pcm.channels.max(1));
    let last = pcm.frames().saturating_sub(1);
    let i = frame as usize;
    let frac = (frame - i as f64) as f32;
    let value = |frame: usize| {
        let frame = frame.min(last) * channels;
        if out_channels == 1 {
            pcm.samples[frame..frame + channels].iter().sum::<f32>() / channels as f32
        } else {
            pcm.samples[frame + c % channels]
        }
    };
    let a = value(i);
    a + (value(i + 1) - a) * frac
}

/// The place near `target` that goes on most like the audio at `expected` does.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "positions are never negative and frame counts are small"
)]
fn closest(pcm: &Pcm, expected: f64, target: f64) -> f64 {
    let channels = usize::from(pcm.channels.max(1));
    let frames = pcm.frames();
    let length = (pcm.rate * OVERLAP_MS / 1000) as usize;
    let search = (pcm.rate * SEARCH_MS / 1000) as usize;
    // Every other lag and sample is plenty for speech, and half the work twice.
    let expected = expected as usize;
    let target = target as usize;
    let mut best = (target, f32::MIN);
    for start in (target.saturating_sub(search)..=target + search).step_by(2) {
        if start + length >= frames || expected + length >= frames {
            break;
        }
        let (mut dot, mut energy) = (0.0f32, 1e-9f32);
        for i in (0..length).step_by(2) {
            let a = pcm.samples[(expected + i) * channels];
            let b = pcm.samples[(start + i) * channels];
            dot += a * b;
            energy += b * b;
        }
        let score = dot / energy.sqrt();
        if score > best.1 {
            best = (start, score);
        }
    }
    best.0 as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    #[expect(clippy::cast_precision_loss, reason = "small test signals")]
    fn tone(hz: f32, frames: usize) -> Pcm {
        Pcm {
            rate: RATE,
            channels: 1,
            samples: (0..frames)
                .map(|i| (i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin())
                .collect(),
        }
    }

    fn rises(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count()
    }

    #[test]
    fn twice_as_fast_covers_twice_the_audio_at_the_same_pitch() {
        let pcm = tone(200.0, 64_000);
        for speed in [0.5, 1.5, 2.0] {
            let (mut stretch, mut pos) = (Stretch::default(), 0.0);
            let mut out = vec![0.0; 16_000];
            let rates = Rates {
                out: RATE,
                channels: 1,
                speed,
            };
            assert!(stretch.fill(&pcm, &mut pos, &mut out, rates));
            assert!((pos - 16_000.0 * speed).abs() < 2.0, "{speed}: {pos}");
            // A second of a 200 Hz tone is still about 200 periods.
            let n = rises(&out);
            assert!((190..=210).contains(&n), "{speed}: {n}");
        }
    }

    #[test]
    fn it_ends_where_the_audio_does_and_follows_a_seek() {
        let pcm = tone(200.0, 1600);
        let (mut stretch, mut pos) = (Stretch::default(), 0.0);
        let rates = Rates {
            out: RATE,
            channels: 2,
            speed: 2.0,
        };
        let mut out = vec![0.0; 2000];
        assert!(!stretch.fill(&pcm, &mut pos, &mut out, rates));
        pos = 0.0;
        assert!(stretch.fill(&pcm, &mut pos, &mut out[..20], rates));
        assert!((pos - 20.0).abs() < 0.1);
    }
}
