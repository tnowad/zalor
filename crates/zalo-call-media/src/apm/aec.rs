//! Acoustic echo cancellation.
//!
//! Three parts, all on 64-sample blocks (4 ms at 16 kHz):
//!
//! - A bulk delay estimate. Both streams are decimated to 4 kHz and
//!   differenced (a crude whitening), and a smoothed, normalised
//!   cross-correlation over the whole search range (`max_delay_ms`) is kept.
//!   A peak that stands well above the average and holds still for a while
//!   becomes the estimate. The adaptive filter is then placed two blocks
//!   before it, so the filter only has to cover the room's response, not the
//!   device latency.
//! - A partitioned-block frequency-domain adaptive filter (overlap-save, NLMS
//!   normalised per bin by the far-end power across the filter span plus half
//!   the mean over all bins, gradient constrained to the block length). It
//!   runs as a pair: a background filter that adapts, and a foreground filter
//!   that produces the output and only takes the background's coefficients
//!   when they have cancelled clearly better (10 % lower error and at least
//!   9 dB below the mic) for 4 blocks in a row. When the background filter
//!   drifts off (error twice the foreground's), it is reset from the
//!   foreground. This is the two-path scheme.
//! - A residual echo suppressor: a per-bin gain on a 50 %-overlap STFT of the
//!   foreground output. The gain is `1 - 1.5 c`, floored at -26 dB, where `c`
//!   is the coherence between the output and the echo estimate: residual echo
//!   is a linear function of the far end, as the estimate is, so it is
//!   coherent with it; near-end speech is not. Adds one block of latency.
//!
//! The same coherence, averaged over bins and weighted by power, is the share
//! of the output that is still echo; once the foreground filter has been set
//! the background filter's step is scaled by twice that share (at least
//! 1/20), which slows adaptation during double talk.

// Block sizes, lags and counters are small; f32 holds them exactly.
#![allow(clippy::cast_precision_loss)]

use super::fft::{C, RealFft};

/// Samples per processing block.
pub(crate) const BLOCK: usize = 64;
const N: usize = 2 * BLOCK;
const BINS: usize = BLOCK + 1;
/// Decimation of the delay estimator (16 kHz -> 4 kHz).
const DECIM: usize = 4;
const DEC_BLOCK: usize = BLOCK / DECIM;

/// Mean-square level (full scale = 1.0) above which the far end counts as
/// active: -60 dBFS.
const FAR_ACTIVE: f32 = 1e-6;
/// NLMS step of the background filter.
const MU: f32 = 1.0;
/// Share of the mean bin power added to each bin's normaliser, so that bins
/// with little far-end energy (between harmonics) do not get huge steps.
const REGULARISATION: f32 = 0.5;
/// Double-talk step control: step = clamp(`STEP_GAIN` * echo share, `STEP_MIN`, 1).
const STEP_GAIN: f32 = 2.0;
const STEP_MIN: f32 = 0.05;
/// The background filter's error must be this far below the mic's for a copy.
const COPY_BELOW_MIC: f32 = 0.125;
/// Residual echo suppressor: coherence smoothing, over-subtraction, floor.
const COHERENCE_SMOOTHING: f32 = 0.85;
const OVER: f32 = 1.5;
const FLOOR: f32 = 0.05;

/// Finds the bulk delay between the far-end reference and its echo.
#[derive(Debug, Clone)]
struct DelayEstimator {
    lags: usize,
    /// Decimated far end, newest last: `lags` of history plus one block.
    far: Vec<f32>,
    corr: Vec<f32>,
    far_prev: f32,
    near_prev: f32,
    far_pow: f32,
    candidate: usize,
    hits: u32,
    estimate: Option<usize>,
}

impl DelayEstimator {
    /// Correlation smoothing per block (about 0.8 s).
    const LAMBDA: f32 = 0.995;
    /// A peak must stand this far above the mean magnitude.
    const PEAK_RATIO: f32 = 5.0;

    fn new(max_delay: usize) -> Self {
        let lags = (max_delay / DECIM).max(1);
        Self {
            lags,
            far: vec![0.0; lags + DEC_BLOCK],
            corr: vec![0.0; lags],
            far_prev: 0.0,
            near_prev: 0.0,
            far_pow: 0.0,
            candidate: 0,
            hits: 0,
            estimate: None,
        }
    }

    /// Feeds one block of each stream; returns the delay estimate in samples.
    fn update(&mut self, far: &[f32], near: &[f32], far_active: bool) -> Option<usize> {
        let mut far_d = [0.0; DEC_BLOCK];
        let mut near_d = [0.0; DEC_BLOCK];
        decimate(far, &mut far_d, &mut self.far_prev);
        decimate(near, &mut near_d, &mut self.near_prev);
        self.far.copy_within(DEC_BLOCK.., 0);
        let len = self.far.len();
        self.far[len - DEC_BLOCK..].copy_from_slice(&far_d);
        let far_e = energy(&far_d) / DEC_BLOCK as f32;
        self.far_pow = 0.99 * self.far_pow + 0.01 * far_e;
        let near_e = energy(&near_d);
        if !far_active || near_e < 1e-10 || self.far_pow <= 0.0 {
            return self.estimate;
        }
        let norm = 1.0 / (near_e * self.far_pow * DEC_BLOCK as f32).sqrt();
        for (lag, c) in self.corr.iter_mut().enumerate() {
            let start = self.lags - lag;
            let s: f32 = near_d
                .iter()
                .zip(&self.far[start..start + DEC_BLOCK])
                .map(|(a, b)| a * b)
                .sum();
            *c = *c * Self::LAMBDA + s * norm;
        }
        let (best, peak) =
            self.corr
                .iter()
                .map(|c| c.abs())
                .enumerate()
                .fold(
                    (0, 0.0f32),
                    |acc, (i, v)| if v > acc.1 { (i, v) } else { acc },
                );
        let mean = self.corr.iter().map(|c| c.abs()).sum::<f32>() / self.lags as f32;
        if peak > Self::PEAK_RATIO * mean && peak > 0.0 {
            if best.abs_diff(self.candidate) <= 1 {
                self.hits = self.hits.saturating_add(1);
            } else {
                self.candidate = best;
                self.hits = 0;
            }
            // A first estimate after 40 ms of agreement; a change of an
            // existing one after 100 ms.
            let needed = if self.estimate.is_some() { 25 } else { 10 };
            if self.hits >= needed {
                self.estimate = Some(self.candidate * DECIM);
            }
        } else {
            self.hits = 0;
        }
        self.estimate
    }
}

/// Box-filter decimation followed by a first difference.
fn decimate(x: &[f32], out: &mut [f32], prev: &mut f32) {
    for (o, chunk) in out.iter_mut().zip(x.as_chunks::<DECIM>().0) {
        let m = chunk.iter().sum::<f32>() / DECIM as f32;
        *o = m - *prev;
        *prev = m;
    }
}

fn energy(x: &[f32]) -> f32 {
    x.iter().map(|v| v * v).sum()
}

/// Echo canceller state. Feed it with [`Aec::process_block`].
#[derive(Debug, Clone)]
pub(crate) struct Aec {
    fft: RealFft,
    parts: usize,
    /// Far end, newest last.
    hist: Vec<f32>,
    /// Delay in samples (a multiple of `BLOCK`) from the far end to the
    /// filter's first tap.
    offset: usize,
    placed: bool,
    /// Spectra of the last `parts` far-end windows; ring with `head` newest.
    far_spec: Vec<C>,
    head: usize,
    fg: Vec<C>,
    bg: Vec<C>,
    delay: DelayEstimator,
    e_mic: f32,
    e_fg: f32,
    e_bg: f32,
    /// Consecutive blocks in which the background filter did clearly better.
    better: u32,
    /// The foreground filter has taken a background filter at least once.
    adapted: bool,
    // Residual echo suppressor.
    win: [f32; N],
    prev_err: [f32; BLOCK],
    prev_echo: [f32; BLOCK],
    overlap: [f32; BLOCK],
    s_err: [f32; BINS],
    s_echo: [f32; BINS],
    s_cross: [C; BINS],
    coherence: [f32; BINS],
    gain: [f32; BINS],
    // Statistics over far-active blocks.
    st_mic: f32,
    st_err: f32,
    st_out: f32,
    // Scratch.
    t: [f32; N],
    spec: [C; BINS],
    norm: [f32; BINS],
}

impl Aec {
    pub fn new(tail_ms: u32, max_delay_ms: u32) -> Self {
        let tail = (tail_ms as usize * 16).max(8 * BLOCK);
        let parts = tail.div_ceil(BLOCK);
        let max_delay = max_delay_ms as usize * 16;
        let hist = max_delay + (parts + 2) * BLOCK + N;
        let win = std::array::from_fn(|i| (std::f32::consts::PI * i as f32 / N as f32).sin());
        Self {
            fft: RealFft::new(N),
            parts,
            hist: vec![0.0; hist],
            offset: 0,
            placed: false,
            far_spec: vec![C::ZERO; parts * BINS],
            head: 0,
            fg: vec![C::ZERO; parts * BINS],
            bg: vec![C::ZERO; parts * BINS],
            delay: DelayEstimator::new(max_delay),
            e_mic: 0.0,
            e_fg: 0.0,
            e_bg: 0.0,
            better: 0,
            adapted: false,
            win,
            prev_err: [0.0; BLOCK],
            prev_echo: [0.0; BLOCK],
            overlap: [0.0; BLOCK],
            s_err: [0.0; BINS],
            s_echo: [0.0; BINS],
            s_cross: [C::ZERO; BINS],
            coherence: [0.0; BINS],
            gain: [1.0; BINS],
            st_mic: 0.0,
            st_err: 0.0,
            st_out: 0.0,
            t: [0.0; N],
            spec: [C::ZERO; BINS],
            norm: [0.0; BINS],
        }
    }

    /// The delay estimate in samples, once there is one.
    pub fn delay(&self) -> Option<usize> {
        self.delay.estimate
    }

    /// Echo return loss enhancement in dB: mic power over output power
    /// (whole canceller) and over the adaptive filter's error.
    pub fn erle_db(&self) -> (f32, f32) {
        let db = |num: f32, den: f32| {
            if num <= 1e-12 {
                0.0
            } else {
                10.0 * (num / den.max(1e-12)).log10()
            }
        };
        (db(self.st_mic, self.st_out), db(self.st_mic, self.st_err))
    }

    /// Ring slot of partition `p` (0 = newest).
    fn slot(&self, p: usize) -> usize {
        (self.head + self.parts - p) % self.parts
    }

    /// Moves the filter so that `delay` sits two blocks after its first tap,
    /// unless it already sits comfortably inside.
    fn place(&mut self, delay: usize) {
        let inside = delay >= self.offset + BLOCK && delay <= self.offset + self.parts * BLOCK / 2;
        if self.placed && inside {
            return;
        }
        self.placed = true;
        if inside {
            return;
        }
        let new_offset = (delay / BLOCK).saturating_sub(2) * BLOCK;
        let shift = (new_offset / BLOCK).cast_signed() - (self.offset / BLOCK).cast_signed();
        for filter in [&mut self.fg, &mut self.bg] {
            let old = filter.clone();
            for p in 0..self.parts {
                let dst = &mut filter[p * BINS..(p + 1) * BINS];
                match usize::try_from(p.cast_signed() + shift) {
                    Ok(s) if s < self.parts => {
                        dst.copy_from_slice(&old[s * BINS..(s + 1) * BINS]);
                    }
                    _ => dst.fill(C::ZERO),
                }
            }
        }
        self.offset = new_offset;
        if shift.unsigned_abs() >= self.parts {
            // Nothing of the old filter is left: adapt at full speed again.
            self.adapted = false;
        }
        // Rebuild the ring as it would have been one block ago; the caller
        // adds the newest window next.
        let h = self.hist.len();
        for p in 0..self.parts {
            let end = h - BLOCK - self.offset - p * BLOCK;
            self.t.copy_from_slice(&self.hist[end - N..end]);
            let slot = self.slot(p);
            self.fft
                .forward(&self.t, &mut self.far_spec[slot * BINS..(slot + 1) * BINS]);
        }
    }

    /// Echo estimate of the background or foreground filter for the current
    /// block.
    fn estimate(&mut self, background: bool, out: &mut [f32; BLOCK]) {
        let mut acc = [C::ZERO; BINS];
        let w = if background { &self.bg } else { &self.fg };
        for p in 0..self.parts {
            let slot = self.slot(p);
            let x = &self.far_spec[slot * BINS..(slot + 1) * BINS];
            for ((a, &xk), &wk) in acc.iter_mut().zip(x).zip(&w[p * BINS..(p + 1) * BINS]) {
                *a += xk * wk;
            }
        }
        self.fft.inverse(&acc, &mut self.t);
        out.copy_from_slice(&self.t[BLOCK..]);
    }

    /// Cancels the echo of `far` (the reference for the same block period)
    /// from `near`, in place. Both are `BLOCK` samples, full scale 1.0. The
    /// output is one block late.
    pub fn process_block(&mut self, near: &mut [f32], far: &[f32]) {
        debug_assert_eq!(near.len(), BLOCK);
        debug_assert_eq!(far.len(), BLOCK);
        let h = self.hist.len();
        self.hist.copy_within(BLOCK.., 0);
        self.hist[h - BLOCK..].copy_from_slice(far);

        // Is there far-end signal anywhere in the filter's span?
        let span_end = h - self.offset;
        let span = &self.hist[span_end - self.parts * BLOCK..span_end];
        let far_active = energy(span) / span.len() as f32 > FAR_ACTIVE;
        let far_now = energy(far) / BLOCK as f32 > FAR_ACTIVE;
        if let Some(d) = self.delay.update(far, near, far_now) {
            self.place(d);
        }

        self.head = (self.head + 1) % self.parts;
        let end = h - self.offset;
        self.t.copy_from_slice(&self.hist[end - N..end]);
        let slot = self.head;
        self.fft
            .forward(&self.t, &mut self.far_spec[slot * BINS..(slot + 1) * BINS]);

        let mut fore_echo = [0.0; BLOCK];
        let mut back_echo = [0.0; BLOCK];
        self.estimate(false, &mut fore_echo);
        self.estimate(true, &mut back_echo);
        let mut fore_err = [0.0; BLOCK];
        let mut back_err = [0.0; BLOCK];
        for i in 0..BLOCK {
            fore_err[i] = near[i] - fore_echo[i];
            back_err[i] = near[i] - back_echo[i];
        }

        if far_active {
            self.adapt(&back_err);
        }

        // Foreground / background bookkeeping.
        let a = 0.9;
        let p_mic = energy(near);
        let p_fg = energy(&fore_err);
        self.e_mic = a * self.e_mic + (1.0 - a) * p_mic;
        self.e_fg = a * self.e_fg + (1.0 - a) * p_fg;
        self.e_bg = a * self.e_bg + (1.0 - a) * energy(&back_err);
        if far_active {
            if self.e_bg < 0.9 * self.e_fg && self.e_bg < COPY_BELOW_MIC * self.e_mic {
                self.better = self.better.saturating_add(1);
            } else {
                self.better = 0;
            }
            if self.better >= 4 {
                self.fg.copy_from_slice(&self.bg);
                self.e_fg = self.e_bg;
                self.better = 0;
                self.adapted = true;
            } else if self.e_bg > 2.0 * self.e_fg {
                self.bg.copy_from_slice(&self.fg);
                self.e_bg = self.e_fg;
            }
        }
        if self.e_fg > 2.0 * self.e_mic + 1e-9 {
            // The foreground adds more than it removes (the echo path has
            // changed under it): drop it until the background catches up.
            self.fg.fill(C::ZERO);
            self.e_fg = self.e_mic;
            self.adapted = false;
        }

        self.suppress(&fore_err, &fore_echo, near);

        if far_active {
            let s = 0.98;
            self.st_mic = s * self.st_mic + (1.0 - s) * p_mic;
            self.st_err = s * self.st_err + (1.0 - s) * p_fg;
            self.st_out = s * self.st_out + (1.0 - s) * energy(near);
        }
    }

    /// One NLMS step of the background filter.
    fn adapt(&mut self, err: &[f32; BLOCK]) {
        self.norm.fill(self.parts as f32 * N as f32 * 1e-7);
        for p in 0..self.parts {
            let slot = self.slot(p);
            let x = &self.far_spec[slot * BINS..(slot + 1) * BINS];
            for (n, xk) in self.norm.iter_mut().zip(x) {
                *n += xk.norm_sqr();
            }
        }
        let floor = REGULARISATION * self.norm.iter().sum::<f32>() / BINS as f32;

        // Share of the output that is still echo; low in double talk.
        let step = if self.adapted {
            let total = self.s_err.iter().sum::<f32>();
            let echo: f32 = self
                .coherence
                .iter()
                .zip(&self.s_err)
                .map(|(c, e)| c * e)
                .sum();
            (STEP_GAIN * echo / total.max(1e-20)).clamp(STEP_MIN, 1.0)
        } else {
            1.0
        };

        self.t[..BLOCK].fill(0.0);
        self.t[BLOCK..].copy_from_slice(err);
        let mut e = [C::ZERO; BINS];
        self.fft.forward(&self.t, &mut e);
        for (ek, n) in e.iter_mut().zip(&self.norm) {
            *ek = ek.scale(MU * step / (n + floor));
        }
        for p in 0..self.parts {
            let slot = self.slot(p);
            let x = &self.far_spec[slot * BINS..(slot + 1) * BINS];
            for ((g, xk), ek) in self.spec.iter_mut().zip(x).zip(&e) {
                *g = xk.conj() * *ek;
            }
            // Keep the gradient to the block length (linear, not circular,
            // correlation).
            self.fft.inverse(&self.spec, &mut self.t);
            self.t[BLOCK..].fill(0.0);
            self.fft.forward(&self.t, &mut self.spec);
            for (w, g) in self.bg[p * BINS..(p + 1) * BINS].iter_mut().zip(&self.spec) {
                *w += *g;
            }
        }
    }

    /// Residual echo suppression of `err` given the echo estimate; writes one
    /// block, delayed by one block, to `out`.
    fn suppress(&mut self, err: &[f32; BLOCK], echo: &[f32; BLOCK], out: &mut [f32]) {
        let mut err_spec = [C::ZERO; BINS];
        let mut echo_spec = [C::ZERO; BINS];
        for (i, w) in self.win.iter().enumerate() {
            let e = if i < BLOCK {
                self.prev_err[i]
            } else {
                err[i - BLOCK]
            };
            self.t[i] = e * w;
        }
        self.fft.forward(&self.t, &mut err_spec);
        for (i, w) in self.win.iter().enumerate() {
            let y = if i < BLOCK {
                self.prev_echo[i]
            } else {
                echo[i - BLOCK]
            };
            self.t[i] = y * w;
        }
        self.fft.forward(&self.t, &mut echo_spec);
        self.prev_err = *err;
        self.prev_echo = *echo;

        let l = COHERENCE_SMOOTHING;
        for k in 0..BINS {
            let (e, y) = (err_spec[k], echo_spec[k]);
            self.s_err[k] = l * self.s_err[k] + (1.0 - l) * e.norm_sqr();
            self.s_echo[k] = l * self.s_echo[k] + (1.0 - l) * y.norm_sqr();
            self.s_cross[k] = self.s_cross[k].scale(l) + (e * y.conj()).scale(1.0 - l);
            let coherence =
                (self.s_cross[k].norm_sqr() / (self.s_err[k] * self.s_echo[k]).max(1e-20)).min(1.0);
            self.coherence[k] = coherence;
            let target = (1.0 - OVER * coherence).clamp(FLOOR, 1.0);
            // Down at once, up over a few blocks.
            self.gain[k] = if target < self.gain[k] {
                target
            } else {
                self.gain[k] + 0.5 * (target - self.gain[k])
            };
            err_spec[k] = err_spec[k].scale(self.gain[k]);
        }
        self.fft.inverse(&err_spec, &mut self.t);
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.overlap[i] + self.t[i] * self.win[i];
            self.overlap[i] = self.t[BLOCK + i] * self.win[BLOCK + i];
        }
    }
}
