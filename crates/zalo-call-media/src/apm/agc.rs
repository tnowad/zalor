//! Digital automatic gain control with a peak limiter.
//!
//! Per chunk (one 20 ms frame in a call):
//!
//! - An energy voice detector: the noise floor follows drops at once and
//!   rises by about 3 dB/s; a chunk is speech when it is 9 dB over the floor
//!   and above -60 dBFS, and, when the caller passes a voice probability, that
//!   probability is at least 0.6.
//! - The speech level (mean square of speech chunks; rises fast, falls slowly)
//!   sets the gain that brings it to the target, between -10 dB and the
//!   maximum gain. The gain falls by up to 1 dB per chunk and rises by up to
//!   0.1 dB per chunk (5 dB/s at 20 ms).
//! - A gate on top: after 300 ms without speech the applied gain is brought
//!   down to at most +6 dB, so pauses and noise are not pushed up with the
//!   speech gain; it opens again within a few chunks of speech.
//! - The gain is ramped across the chunk, and a limiter scales the chunk so
//!   its peak stays at or below -1 dBFS, recovering by 0.5 dB per chunk.

// Chunk lengths are small.
#![allow(clippy::cast_precision_loss)]

const PEAK_CEILING: f32 = 0.891; // -1 dBFS
const MIN_GAIN_DB: f32 = -10.0;
const NOISE_GAIN_DB: f32 = 6.0;
const HANGOVER_CHUNKS: u32 = 15;

fn db_to_lin(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

#[derive(Debug, Clone)]
pub(crate) struct Agc {
    target_db: f32,
    max_gain_db: f32,
    noise_floor: f32,
    speech_level: f32,
    gain_db: f32,
    gate_db: f32,
    since_speech: u32,
    applied: f32,
    limiter: f32,
    speech: bool,
}

impl Agc {
    pub fn new(target_dbfs: f32, max_gain_db: f32) -> Self {
        Self {
            target_db: target_dbfs,
            max_gain_db: max_gain_db.max(0.0),
            noise_floor: 1e-6,
            speech_level: 0.0,
            gain_db: 0.0,
            gate_db: 0.0,
            since_speech: u32::MAX,
            applied: 1.0,
            limiter: 1.0,
            speech: false,
        }
    }

    /// Gain applied to the last chunk, in dB (limiter included).
    pub fn gain_db(&self) -> f32 {
        20.0 * (self.applied * self.limiter).max(1e-6).log10()
    }

    /// Whether the last chunk counted as speech.
    pub fn speech(&self) -> bool {
        self.speech
    }

    /// Applies the gain to `x` (full scale 1.0) in place. `voice` is a voice
    /// probability for the chunk from elsewhere (`RNNoise`), when there is
    /// one; below 0.6 the chunk is not speech whatever its level.
    pub fn process(&mut self, x: &mut [f32], voice: Option<f32>) {
        if x.is_empty() {
            return;
        }
        let ms = x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32;

        // Noise floor and voice decision.
        if ms < self.noise_floor {
            self.noise_floor = ms.max(1e-10);
        } else {
            self.noise_floor *= 1.015;
        }
        self.speech = ms > 8.0 * self.noise_floor && ms > 1e-6 && voice.is_none_or(|p| p >= 0.6);

        if self.speech {
            self.since_speech = 0;
            let rate = if ms > self.speech_level { 0.2 } else { 0.03 };
            self.speech_level += rate * (ms - self.speech_level);
            let level_db = 10.0 * self.speech_level.max(1e-10).log10();
            let want = (self.target_db - level_db).clamp(MIN_GAIN_DB, self.max_gain_db);
            self.gain_db = if want < self.gain_db {
                (self.gain_db - 1.0).max(want)
            } else {
                (self.gain_db + 0.1).min(want)
            };
        } else {
            self.since_speech = self.since_speech.saturating_add(1);
        }

        // Gate: open on speech, close towards the noise cap after the hangover.
        let gate_target = if self.since_speech > HANGOVER_CHUNKS {
            (NOISE_GAIN_DB - self.gain_db).min(0.0)
        } else {
            0.0
        };
        self.gate_db = if gate_target > self.gate_db {
            (self.gate_db + 4.0).min(gate_target)
        } else {
            (self.gate_db - 0.5).max(gate_target)
        };

        let next = db_to_lin(self.gain_db + self.gate_db);
        let prev = self.applied;
        let n = x.len() as f32;
        let mut peak = 0.0f32;
        for (i, v) in x.iter_mut().enumerate() {
            let g = prev + (next - prev) * (i + 1) as f32 / n;
            *v *= g;
            peak = peak.max(v.abs());
        }
        self.applied = next;

        // Limiter.
        let release = db_to_lin(0.5);
        let need = if peak * self.limiter > PEAK_CEILING {
            PEAK_CEILING / peak
        } else {
            (self.limiter * release)
                .min(1.0)
                .min(PEAK_CEILING / peak.max(1e-9))
        };
        self.limiter = need;
        if self.limiter < 1.0 {
            for v in x.iter_mut() {
                *v *= self.limiter;
            }
        }
    }
}
