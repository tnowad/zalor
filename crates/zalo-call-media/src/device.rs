//! Between a device callback (any rate, any channel count, `f32`) and the
//! call's 16 kHz mono [`PcmQueue`]s.
//!
//! The cpal backend runs these converters inside its callbacks;
//! [`FakeDevice`] runs the same code on demand, so the whole audio path can be
//! tested without a sound card.

use std::collections::VecDeque;

use crate::codec::{FRAME_SAMPLES, SAMPLE_RATE};
use crate::queue::PcmQueue;
use crate::resample::Resampler;

fn to_i16(x: f32) -> i16 {
    // Clamped first, so the cast cannot overflow.
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn to_f32(x: i16) -> f32 {
    f32::from(x) / 32768.0
}

/// Microphone side: interleaved device samples -> 16 kHz mono -> queue.
#[derive(Debug)]
pub struct CaptureConverter {
    channels: usize,
    resampler: Resampler,
    mono: Vec<f32>,
    out: Vec<f32>,
    pcm: Vec<i16>,
}

impl CaptureConverter {
    pub fn new(device_rate: u32, channels: usize) -> Self {
        Self {
            channels: channels.max(1),
            resampler: Resampler::new(device_rate, SAMPLE_RATE),
            mono: Vec::new(),
            out: Vec::new(),
            pcm: Vec::new(),
        }
    }

    /// One device callback's worth of interleaved samples.
    pub fn process(&mut self, interleaved: &[f32], queue: &PcmQueue) {
        #[allow(clippy::cast_precision_loss)]
        let scale = 1.0 / self.channels as f32;
        self.mono.clear();
        self.mono.extend(
            interleaved
                .chunks_exact(self.channels)
                .map(|f| f.iter().sum::<f32>() * scale),
        );
        self.out.clear();
        self.resampler.process(&self.mono, &mut self.out);
        self.pcm.clear();
        self.pcm.extend(self.out.iter().map(|&x| to_i16(x)));
        queue.push(&self.pcm);
    }
}

/// Speaker side: queue -> device rate -> interleaved, every channel the same.
#[derive(Debug)]
pub struct PlaybackConverter {
    channels: usize,
    resampler: Resampler,
    pending: VecDeque<f32>,
    frame: Vec<i16>,
    input: Vec<f32>,
    out: Vec<f32>,
    underrun_samples: u64,
}

impl PlaybackConverter {
    pub fn new(device_rate: u32, channels: usize) -> Self {
        Self {
            channels: channels.max(1),
            resampler: Resampler::new(SAMPLE_RATE, device_rate),
            pending: VecDeque::new(),
            frame: vec![0; FRAME_SAMPLES],
            input: Vec::new(),
            out: Vec::new(),
            underrun_samples: 0,
        }
    }

    /// 16 kHz samples that were missing when the device asked (played as
    /// silence).
    pub fn underrun_samples(&self) -> u64 {
        self.underrun_samples
    }

    /// Fill one device callback's buffer.
    pub fn fill(&mut self, interleaved: &mut [f32], queue: &PcmQueue) {
        let frames = interleaved.len() / self.channels;
        while self.pending.len() < frames {
            let got = queue.pop_into(&mut self.frame);
            self.underrun_samples += (FRAME_SAMPLES - got) as u64;
            self.input.clear();
            self.input.extend(self.frame.iter().map(|&x| to_f32(x)));
            self.out.clear();
            self.resampler.process(&self.input, &mut self.out);
            self.pending.extend(self.out.iter().copied());
        }
        for f in interleaved.chunks_exact_mut(self.channels) {
            let v = self.pending.pop_front().unwrap_or(0.0);
            f.fill(v);
        }
    }
}

/// A sound card that only exists in memory: the test pushes what the
/// "microphone" hears and pulls what the "speaker" would play, at a device
/// rate and channel count of its choice.
#[derive(Debug)]
pub struct FakeDevice {
    pub rate: u32,
    pub channels: usize,
    capture: CaptureConverter,
    playback: PlaybackConverter,
    /// What the call reads (16 kHz mono).
    pub mic: PcmQueue,
    /// What the call writes (16 kHz mono).
    pub speaker: PcmQueue,
}

impl FakeDevice {
    pub fn new(rate: u32, channels: usize, mic: PcmQueue, speaker: PcmQueue) -> Self {
        Self {
            rate,
            channels,
            capture: CaptureConverter::new(rate, channels),
            playback: PlaybackConverter::new(rate, channels),
            mic,
            speaker,
        }
    }

    /// The microphone callback.
    pub fn capture(&mut self, interleaved: &[f32]) {
        self.capture.process(interleaved, &self.mic);
    }

    /// The speaker callback for `frames` device frames.
    pub fn play(&mut self, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * self.channels];
        self.playback.fill(&mut out, &self.speaker);
        out
    }

    pub fn underrun_samples(&self) -> u64 {
        self.playback.underrun_samples()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_48k_capture_becomes_16k_mono() {
        let queue = PcmQueue::new(100);
        let mut conv = CaptureConverter::new(48_000, 2);
        // 20 ms of L=0.5, R=-0.5 then L=R=0.25.
        let opposite: Vec<f32> = (0..960).flat_map(|_| [0.5, -0.5]).collect();
        let same: Vec<f32> = (0..960).flat_map(|_| [0.25, 0.25]).collect();
        conv.process(&opposite, &queue);
        conv.process(&same, &queue);
        let len = queue.len();
        assert!((638..=642).contains(&len), "{len}");
        let f1 = queue.pop_frame().unwrap();
        assert!(f1[200].abs() < 50);
        let f2 = queue.pop_frame().unwrap();
        assert!((i32::from(f2[300]) - 8192).abs() < 100, "{}", f2[300]);
    }

    #[test]
    fn playback_fills_channels_and_counts_underruns() {
        let q = PcmQueue::new(100);
        q.push(&[16_384; FRAME_SAMPLES]);
        let mut p = PlaybackConverter::new(16_000, 2);
        let mut out = vec![0.0; 2 * 400];
        p.fill(&mut out, &q);
        assert!((out[2] - 0.5).abs() < 1e-3 && (out[3] - 0.5).abs() < 1e-3);
        assert!(out[799].abs() < f32::EPSILON);
        assert_eq!(p.underrun_samples(), 320);
    }
}
