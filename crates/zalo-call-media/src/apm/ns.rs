//! Noise suppression with `nnnoiseless` (the Rust port of `RNNoise`).
//!
//! `RNNoise` works on 10 ms frames of 48 kHz audio scaled like `i16`. Each
//! 160-sample block at 16 kHz is upsampled by exactly 3 (zero stuffing and a
//! polyphase low-pass), denoised, low-passed and decimated by 3 again. The
//! stage delays the signal by about 12 ms (10 ms in `RNNoise`, the rest in the
//! two filters).

// Tap indices are small.
#![allow(clippy::cast_precision_loss)]

use nnnoiseless::DenoiseState;

/// Samples per 16 kHz block (10 ms).
pub(crate) const BLOCK: usize = 160;
const UP: usize = 3;
const FRAME_48K: usize = BLOCK * UP;
/// Taps of the interpolation / decimation low-pass (32 per phase).
const TAPS: usize = 96;
const PHASE_TAPS: usize = TAPS / UP;
const SCALE: f32 = 32_768.0;

/// Windowed-sinc low-pass at 48 kHz, cut at 7 kHz, unit DC gain.
fn lowpass() -> Vec<f32> {
    use std::f64::consts::PI;
    let fc = 7_000.0 / 48_000.0;
    let m = (TAPS - 1) as f64;
    let mut h: Vec<f64> = (0..TAPS)
        .map(|i| {
            let x = i as f64 - m / 2.0;
            let sinc = if x == 0.0 {
                2.0 * fc
            } else {
                (2.0 * PI * fc * x).sin() / (PI * x)
            };
            let t = 2.0 * PI * i as f64 / m;
            let blackman = 0.42 - 0.5 * t.cos() + 0.08 * (2.0 * t).cos();
            sinc * blackman
        })
        .collect();
    let sum: f64 = h.iter().sum();
    for v in &mut h {
        *v /= sum;
    }
    h.into_iter().map(|v| v as f32).collect()
}

pub(crate) struct NoiseSuppressor {
    state: Box<DenoiseState<'static>>,
    taps: Vec<f32>,
    /// Last `PHASE_TAPS - 1` input samples (16 kHz) followed by the block.
    up_hist: Vec<f32>,
    /// Last `TAPS - 1` denoised samples (48 kHz) followed by the frame.
    down_hist: Vec<f32>,
    frame_in: Vec<f32>,
    frame_out: Vec<f32>,
    vad: f32,
}

impl std::fmt::Debug for NoiseSuppressor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoiseSuppressor")
            .field("vad", &self.vad)
            .finish_non_exhaustive()
    }
}

impl NoiseSuppressor {
    pub fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            taps: lowpass(),
            up_hist: vec![0.0; PHASE_TAPS - 1 + BLOCK],
            down_hist: vec![0.0; TAPS - 1 + FRAME_48K],
            frame_in: vec![0.0; FRAME_48K],
            frame_out: vec![0.0; FRAME_48K],
            vad: 0.0,
        }
    }

    /// Voice probability of the last frame, from `RNNoise`.
    pub fn vad(&self) -> f32 {
        self.vad
    }

    /// Denoises one `BLOCK` of 16 kHz samples (full scale 1.0) in place.
    pub fn process_block(&mut self, block: &mut [f32]) {
        debug_assert_eq!(block.len(), BLOCK);
        let off = PHASE_TAPS - 1;
        self.up_hist[off..].copy_from_slice(block);
        for n in 0..BLOCK {
            let cur = off + n;
            for k in 0..UP {
                let mut acc = 0.0;
                for j in 0..PHASE_TAPS {
                    acc += self.taps[UP * j + k] * self.up_hist[cur - j];
                }
                self.frame_in[UP * n + k] = acc * UP as f32 * SCALE;
            }
        }
        self.up_hist.copy_within(BLOCK.., 0);

        self.vad = self
            .state
            .process_frame(&mut self.frame_out, &self.frame_in);

        let off = TAPS - 1;
        for (d, s) in self.down_hist[off..].iter_mut().zip(&self.frame_out) {
            *d = s / SCALE;
        }
        for (t, out) in block.iter_mut().enumerate() {
            let m = off + UP * t + (UP - 1);
            *out = self
                .taps
                .iter()
                .enumerate()
                .map(|(i, h)| h * self.down_hist[m - i])
                .sum();
        }
        self.down_hist.copy_within(FRAME_48K.., 0);
    }
}
