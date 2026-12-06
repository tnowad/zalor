//! Microphone processing for calls: echo cancellation (AEC), noise
//! suppression (NS) and automatic gain control (AGC), in that order.
//!
//! ```text
//! decoded far end --render()--> reference FIFO --+
//!                                                v
//! mic frame --capture()--> AEC -> NS -> AGC --> encoder
//! ```
//!
//! [`AudioProcessor::render`] takes each frame that goes to the speaker;
//! [`AudioProcessor::capture`] processes each mic frame in place. Every
//! `capture` consumes as many reference samples as it is given mic samples
//! (silence when `render` has not supplied enough), so the two streams stay on
//! the capture clock. The delay from `render` to the echo in the mic (the
//! playback queue, the device buffers and the air) is estimated by the
//! canceller, up to [`ApmConfig::max_delay_ms`], and followed when it changes.
//!
//! - AEC: a two-path partitioned-block frequency-domain NLMS filter behind a
//!   cross-correlation bulk delay estimate, plus a residual echo suppressor.
//!   Own code and own radix-2 FFT; always available.
//! - NS: `RNNoise` through `nnnoiseless` at 48 kHz (exact 3x resampling),
//!   with the `audio-processing` feature. Without it NS is off and
//!   [`ApmConfig::ns`] is ignored.
//! - AGC: a digital gain towards [`ApmConfig::agc_target_dbfs`] with a
//!   -1 dBFS limiter, learning only from frames it takes for speech (energy
//!   over the noise floor, and `RNNoise`'s voice probability when NS runs);
//!   always available.
//!
//! The processing latency is one 4 ms block (AEC) plus about 12 ms with NS.
//! Frames of any length work; lengths that are not a multiple of 320 samples
//! (64 for AEC, 160 for NS) add up to one block of latency.

mod aec;
mod agc;
mod fft;
#[cfg(feature = "audio-processing")]
mod ns;

use std::collections::VecDeque;

use crate::codec::SAMPLE_RATE;

/// What to run, and the canceller's limits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ApmConfig {
    /// Echo cancellation.
    pub aec: bool,
    /// Noise suppression (needs the `audio-processing` feature).
    pub ns: bool,
    /// Automatic gain control.
    pub agc: bool,
    /// Length of the adaptive filter after the bulk delay: how much of the
    /// room's echo response is cancelled linearly. The rest is left to the
    /// residual echo suppressor.
    pub echo_tail_ms: u32,
    /// Largest speaker-to-mic delay searched for (device buffers plus the
    /// acoustic path).
    pub max_delay_ms: u32,
    /// AGC target speech level, RMS in dBFS.
    pub agc_target_dbfs: f32,
    /// Most gain the AGC applies, in dB.
    pub agc_max_gain_db: f32,
}

impl Default for ApmConfig {
    fn default() -> Self {
        Self {
            aec: true,
            ns: true,
            agc: true,
            echo_tail_ms: 64,
            max_delay_ms: 500,
            agc_target_dbfs: -18.0,
            agc_max_gain_db: 20.0,
        }
    }
}

/// Counters and estimates from [`AudioProcessor::stats`].
// A plain report; the flags are independent.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ApmStats {
    /// Mic frames processed by [`AudioProcessor::capture`].
    pub frames: u64,
    /// Echo return loss enhancement of the whole canceller (mic power over
    /// output power while the far end is active), in dB. 0 without AEC.
    pub erle_db: f32,
    /// The same for the adaptive filter alone, before residual suppression.
    pub filter_erle_db: f32,
    /// Bulk delay from `render` to the echo in `capture`, once found.
    pub echo_delay_ms: Option<f32>,
    /// AGC gain on the last frame, in dB (0 without AGC).
    pub agc_gain_db: f32,
    /// Whether the AGC took the last frame for speech.
    pub speech: bool,
    /// `RNNoise` voice probability of the last 10 ms (0 without NS).
    pub voice_probability: f32,
    pub aec_active: bool,
    pub ns_active: bool,
    pub agc_active: bool,
}

/// Cuts a stream of arbitrary chunks into fixed blocks and back, in place.
#[derive(Debug, Clone)]
struct Rechunk {
    block: usize,
    input: Vec<f32>,
    output: VecDeque<f32>,
}

impl Rechunk {
    fn new(block: usize) -> Self {
        Self {
            block,
            input: Vec::new(),
            output: VecDeque::new(),
        }
    }

    /// Runs `f` on every complete block and refills `buf` with processed
    /// samples. When fewer are ready than `buf` holds (only before the stream
    /// settles into whole blocks), the front is padded with silence; that
    /// padding becomes the stage's fixed latency.
    fn run(&mut self, buf: &mut [f32], mut f: impl FnMut(&mut [f32])) {
        self.input.extend_from_slice(buf);
        let mut off = 0;
        while self.input.len() - off >= self.block {
            let blk = &mut self.input[off..off + self.block];
            f(blk);
            self.output.extend(blk.iter().copied());
            off += self.block;
        }
        self.input.drain(..off);
        let pad = buf.len().saturating_sub(self.output.len());
        let (head, tail) = buf.split_at_mut(pad);
        head.fill(0.0);
        for v in tail {
            *v = self.output.pop_front().unwrap_or(0.0);
        }
    }
}

#[derive(Debug, Clone)]
struct EchoStage {
    chunks: Rechunk,
    aec: aec::Aec,
    /// Reference samples from `render`, not yet consumed by `capture`.
    far: VecDeque<f32>,
    far_cap: usize,
    far_block: [f32; aec::BLOCK],
}

#[cfg(feature = "audio-processing")]
#[derive(Debug)]
struct NoiseStage {
    chunks: Rechunk,
    ns: ns::NoiseSuppressor,
}

/// Echo cancellation, noise suppression and gain control for the mic path.
/// See the [module docs](self).
#[derive(Debug)]
pub struct AudioProcessor {
    echo: Option<EchoStage>,
    #[cfg(feature = "audio-processing")]
    noise: Option<NoiseStage>,
    agc: Option<agc::Agc>,
    frames: u64,
    scratch: Vec<f32>,
}

impl AudioProcessor {
    pub fn new(cfg: ApmConfig) -> Self {
        let rate = SAMPLE_RATE as usize;
        let echo = cfg.aec.then(|| EchoStage {
            chunks: Rechunk::new(aec::BLOCK),
            aec: aec::Aec::new(cfg.echo_tail_ms, cfg.max_delay_ms),
            far: VecDeque::new(),
            // Beyond this much backlog the oldest reference goes; the delay
            // estimator then finds the new offset.
            far_cap: cfg.max_delay_ms as usize * rate / 1000 + rate / 5,
            far_block: [0.0; aec::BLOCK],
        });
        Self {
            echo,
            #[cfg(feature = "audio-processing")]
            noise: cfg.ns.then(|| NoiseStage {
                chunks: Rechunk::new(ns::BLOCK),
                ns: ns::NoiseSuppressor::new(),
            }),
            agc: cfg
                .agc
                .then(|| agc::Agc::new(cfg.agc_target_dbfs, cfg.agc_max_gain_db)),
            frames: 0,
            scratch: Vec::new(),
        }
    }

    /// Names the active implementation.
    pub fn backend() -> &'static str {
        if cfg!(feature = "audio-processing") {
            "zalor apm: PBFDAF AEC + RNNoise NS (nnnoiseless) + digital AGC"
        } else {
            "zalor apm: PBFDAF AEC + digital AGC (no NS: built without audio-processing)"
        }
    }

    /// Takes a far-end frame as it goes to the speaker (the echo reference).
    pub fn render(&mut self, far: &[i16]) {
        let Some(echo) = &mut self.echo else {
            return;
        };
        echo.far
            .extend(far.iter().map(|&s| f32::from(s) / 32_768.0));
        let excess = echo.far.len().saturating_sub(echo.far_cap);
        echo.far.drain(..excess);
    }

    /// Processes a mic frame in place.
    pub fn capture(&mut self, near: &mut [i16]) {
        self.frames += 1;
        let mut buf = std::mem::take(&mut self.scratch);
        buf.clear();
        buf.extend(near.iter().map(|&s| f32::from(s) / 32_768.0));

        if let Some(echo) = &mut self.echo {
            let EchoStage {
                chunks,
                aec,
                far,
                far_block,
                ..
            } = echo;
            chunks.run(&mut buf, |blk| {
                for v in far_block.iter_mut() {
                    *v = far.pop_front().unwrap_or(0.0);
                }
                aec.process_block(blk, far_block);
            });
        }
        // RNNoise's voice probability (the highest over this call's blocks)
        // keeps the AGC from taking residual echo or noise for speech.
        #[allow(unused_mut)]
        let mut voice = None;
        #[cfg(feature = "audio-processing")]
        if let Some(noise) = &mut self.noise {
            let NoiseStage { chunks, ns } = noise;
            let mut most = 0.0f32;
            chunks.run(&mut buf, |blk| {
                ns.process_block(blk);
                most = most.max(ns.vad());
            });
            voice = Some(most);
        }
        if let Some(agc) = &mut self.agc {
            agc.process(&mut buf, voice);
        }

        for (o, v) in near.iter_mut().zip(&buf) {
            *o = (v * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
        }
        self.scratch = buf;
    }

    // A delay in samples (at most a few thousand) as milliseconds.
    #[allow(clippy::cast_precision_loss)]
    pub fn stats(&self) -> ApmStats {
        let (erle_db, filter_erle_db) = self.echo.as_ref().map_or((0.0, 0.0), |e| e.aec.erle_db());
        #[cfg(feature = "audio-processing")]
        let (ns_active, voice_probability) = self
            .noise
            .as_ref()
            .map_or((false, 0.0), |n| (true, n.ns.vad()));
        #[cfg(not(feature = "audio-processing"))]
        let (ns_active, voice_probability) = (false, 0.0);
        ApmStats {
            frames: self.frames,
            erle_db,
            filter_erle_db,
            echo_delay_ms: self.echo.as_ref().and_then(|e| {
                e.aec
                    .delay()
                    .map(|d| d as f32 * 1000.0 / SAMPLE_RATE as f32)
            }),
            agc_gain_db: self.agc.as_ref().map_or(0.0, agc::Agc::gain_db),
            speech: self.agc.as_ref().is_some_and(agc::Agc::speech),
            voice_probability,
            aec_active: self.echo.is_some(),
            ns_active,
            agc_active: self.agc.is_some(),
        }
    }
}
