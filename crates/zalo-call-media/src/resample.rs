//! Streaming sample-rate conversion for mono `f32`.
//!
//! Linear interpolation, with a windowed-sinc low-pass in front when the rate
//! goes down (48 kHz -> 16 kHz would otherwise fold 8-24 kHz into the voice
//! band). Good enough for 16 kHz speech; not a mastering resampler.

// Sample positions and tap indices are far below 2^52.
#![allow(clippy::cast_precision_loss)]

use std::collections::VecDeque;
use std::f64::consts::PI;

const TAPS: usize = 31;

#[derive(Debug, Clone)]
struct LowPass {
    taps: Vec<f32>,
    hist: VecDeque<f32>,
}

impl LowPass {
    /// `cutoff`: fraction of the input rate (0 .. 0.5).
    fn new(cutoff: f64) -> Self {
        let m = (TAPS - 1) as f64;
        let mut taps: Vec<f64> = (0..TAPS)
            .map(|i| {
                let x = i as f64 - m / 2.0;
                let sinc = if x == 0.0 {
                    2.0 * cutoff
                } else {
                    (2.0 * PI * cutoff * x).sin() / (PI * x)
                };
                let hann = 0.5 - 0.5 * (2.0 * PI * i as f64 / m).cos();
                sinc * hann
            })
            .collect();
        let sum: f64 = taps.iter().sum();
        for t in &mut taps {
            *t /= sum;
        }
        Self {
            taps: taps.into_iter().map(|t| t as f32).collect(),
            hist: std::iter::repeat_n(0.0, TAPS).collect(),
        }
    }

    fn step(&mut self, x: f32) -> f32 {
        self.hist.pop_front();
        self.hist.push_back(x);
        self.hist.iter().zip(&self.taps).map(|(h, t)| h * t).sum()
    }
}

/// Converts a mono stream from `from_hz` to `to_hz`.
#[derive(Debug, Clone)]
pub struct Resampler {
    step: f64,
    /// Position of the next output sample, in input samples from `prev`.
    pos: f64,
    prev: f32,
    lowpass: Option<LowPass>,
    scratch: Vec<f32>,
}

impl Resampler {
    pub fn new(from_hz: u32, to_hz: u32) -> Self {
        let from = f64::from(from_hz.max(1));
        let to = f64::from(to_hz.max(1));
        Self {
            step: from / to,
            pos: 0.0,
            prev: 0.0,
            // Cut a little under the new Nyquist.
            lowpass: (to < from).then(|| LowPass::new(0.45 * to / from)),
            scratch: Vec::new(),
        }
    }

    pub fn is_identity(&self) -> bool {
        (self.step - 1.0).abs() < f64::EPSILON
    }

    /// Convert `input`, appending to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.is_identity() {
            out.extend_from_slice(input);
            return;
        }
        self.scratch.clear();
        self.scratch.push(self.prev);
        match &mut self.lowpass {
            Some(lp) => self.scratch.extend(input.iter().map(|&x| lp.step(x))),
            None => self.scratch.extend_from_slice(input),
        }
        let buf = &self.scratch;
        let last = (buf.len() - 1) as f64;
        while self.pos < last {
            #[allow(clippy::cast_sign_loss)]
            let i = self.pos as usize;
            let frac = (self.pos - i as f64) as f32;
            out.push(buf[i] * (1.0 - frac) + buf[i + 1] * frac);
            self.pos += self.step;
        }
        self.pos -= last;
        self.prev = buf[buf.len() - 1];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * PI * hz * i as f64 / f64::from(rate)).sin() as f32 * 0.5)
            .collect()
    }

    /// Power of `hz` in `x` (Goertzel), normalised.
    fn power(x: &[f32], hz: f64, rate: u32) -> f64 {
        let w = 2.0 * PI * hz / f64::from(rate);
        let c = 2.0 * w.cos();
        let (mut s1, mut s2) = (0.0, 0.0);
        for &v in x {
            let s = f64::from(v) + c * s1 - s2;
            s2 = s1;
            s1 = s;
        }
        (s1 * s1 + s2 * s2 - c * s1 * s2) / (x.len() as f64).powi(2)
    }

    #[test]
    fn lengths_follow_the_ratio_across_chunks() {
        for (from, to) in [
            (48_000, 16_000),
            (16_000, 44_100),
            (44_100, 16_000),
            (16_000, 16_000),
        ] {
            let mut r = Resampler::new(from, to);
            let mut out = Vec::new();
            let input = tone(440.0, from, from as usize);
            for chunk in input.chunks(173) {
                r.process(chunk, &mut out);
            }
            let want = f64::from(to);
            assert!(
                (out.len() as f64 - want).abs() <= 2.0,
                "{from}->{to}: {}",
                out.len()
            );
        }
    }

    #[test]
    fn keeps_the_tone_and_removes_what_would_alias() {
        let mut r = Resampler::new(48_000, 16_000);
        let mut out = Vec::new();
        r.process(&tone(1000.0, 48_000, 48_000), &mut out);
        assert!(power(&out[100..], 1000.0, 16_000) > 0.05);
        // 12 kHz cannot exist at 16 kHz; without the low-pass it lands on 4 kHz.
        let mut r = Resampler::new(48_000, 16_000);
        let mut out = Vec::new();
        r.process(&tone(12_000.0, 48_000, 48_000), &mut out);
        assert!(power(&out[100..], 4000.0, 16_000) < 0.001);
    }
}
