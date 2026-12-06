//! The mic-path processor (`apm`) on synthetic signals: echo through a
//! delayed, decaying echo path, double talk, noise, quiet and loud speech, and
//! odd input. No devices.

// Signal maths over a few seconds of samples.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::f64::consts::PI;

use zalo_call_media::{ApmConfig, AudioProcessor, FRAME_SAMPLES};

const RATE: usize = 16_000;

/// xorshift64*, deterministic.
struct Rng(u64);

impl Rng {
    fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (v >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in [-1, 1).
    fn signed(&mut self) -> f64 {
        self.uniform() * 2.0 - 1.0
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.uniform()
    }
}

/// Speech-like test signal at about `rms` (full scale 1.0): syllables of a
/// harmonic voice with two formant bumps and some breath noise, 120-300 ms
/// long, separated by 40-160 ms pauses.
fn speech_like(seed: u64, n: usize, f0: f64, rms: f64) -> Vec<f64> {
    let mut rng = Rng(seed);
    let mut out = vec![0.0; n];
    let mut i = 0;
    let mut phase = 0.0f64;
    let mut noise_lp = 0.0;
    while i < n {
        let len = (rng.range(0.12, 0.30) * RATE as f64) as usize;
        let gap = (rng.range(0.04, 0.16) * RATE as f64) as usize;
        let amp = rng.range(0.5, 1.0);
        let pitch = f0 * rng.range(0.85, 1.2);
        let f1 = rng.range(400.0, 800.0);
        let f2 = rng.range(1100.0, 2200.0);
        let count = (7_000.0 / pitch) as u32;
        let harmonics: Vec<(f64, f64)> = (1..=count)
            .map(|h| f64::from(h) * pitch)
            .map(|f| {
                let bump = |c: f64, w: f64| (-((f - c) / w).powi(2)).exp();
                let a = (1.0 + 3.0 * bump(f1, 150.0) + 2.0 * bump(f2, 250.0)) * pitch / f;
                (f / pitch, a)
            })
            .collect();
        for k in 0..len.min(n - i) {
            let t = k as f64 / RATE as f64;
            let edge = (k.min(len - k) as f64 / (0.02 * RATE as f64)).min(1.0);
            let env = amp * (0.5 - 0.5 * (PI * edge).cos());
            let vib = 1.0 + 0.03 * (2.0 * PI * 5.0 * t).sin();
            phase += 2.0 * PI * pitch * vib / RATE as f64;
            let voiced: f64 = harmonics.iter().map(|(h, a)| a * (h * phase).sin()).sum();
            noise_lp = 0.7 * noise_lp + 0.3 * rng.signed();
            out[i + k] = env * (0.3 * voiced + 0.15 * noise_lp);
        }
        i += len + gap;
    }
    let cur = (out.iter().map(|v| v * v).sum::<f64>() / n as f64).sqrt();
    for v in &mut out {
        *v *= rms / cur.max(1e-12);
    }
    out
}

fn white_noise(seed: u64, n: usize, rms: f64) -> Vec<f64> {
    let mut rng = Rng(seed);
    // Uniform in [-1, 1) has RMS 1/sqrt(3).
    (0..n).map(|_| rng.signed() * rms * 3f64.sqrt()).collect()
}

/// `x` delayed by `delay` samples through a decaying random response.
fn echo_path(x: &[f64], delay: usize, gain: f64) -> Vec<f64> {
    let mut rng = Rng(99);
    let taps = 480u32; // 30 ms
    let ir: Vec<f64> = (0..taps)
        .map(|k| {
            if k == 0 {
                gain
            } else {
                gain * 0.5 * (-f64::from(k) / 64.0).exp() * rng.signed()
            }
        })
        .collect();
    let mut out = vec![0.0; x.len()];
    for (n, o) in out.iter_mut().enumerate().skip(delay) {
        let m = n - delay;
        *o = ir
            .iter()
            .enumerate()
            .take(m + 1)
            .map(|(k, h)| h * x[m - k])
            .sum();
    }
    out
}

fn to_i16(x: &[f64]) -> Vec<i16> {
    x.iter()
        .map(|v| (v * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16)
        .collect()
}

fn energy(x: &[f64]) -> f64 {
    x.iter().map(|v| v * v).sum()
}

fn db(ratio: f64) -> f64 {
    10.0 * ratio.max(1e-20).log10()
}

fn rms_dbfs(x: &[f64]) -> f64 {
    db(energy(x) / x.len().max(1) as f64)
}

/// Runs `mic` through `apm` frame by frame with `far` as the reference;
/// `render_first` picks the call order within a frame.
fn run(apm: &mut AudioProcessor, far: &[f64], mic: &[f64], render_first: bool) -> Vec<f64> {
    let far = to_i16(far);
    let mut mic = to_i16(mic);
    for (f, m) in far.chunks(FRAME_SAMPLES).zip(mic.chunks_mut(FRAME_SAMPLES)) {
        if render_first {
            apm.render(f);
            apm.capture(m);
        } else {
            apm.capture(m);
            apm.render(f);
        }
    }
    mic.iter().map(|&s| f64::from(s) / 32_768.0).collect()
}

fn aec_only() -> ApmConfig {
    ApmConfig {
        ns: false,
        agc: false,
        ..ApmConfig::default()
    }
}

/// Best fit of `out` to `src` delayed by 0..`max_lag` samples over
/// `range`: (lag, gain, correlation).
fn fit(
    out: &[f64],
    src: &[f64],
    range: std::ops::Range<usize>,
    max_lag: usize,
) -> (usize, f64, f64) {
    let mut best = (0, 0.0, 0.0);
    for lag in 0..max_lag {
        let o = &out[range.clone()];
        let s = &src[range.start - lag..range.end - lag];
        let xy: f64 = o.iter().zip(s).map(|(a, b)| a * b).sum();
        let corr = xy / (energy(o) * energy(s)).sqrt().max(1e-20);
        if corr > best.2 {
            best = (lag, xy / energy(s).max(1e-20), corr);
        }
    }
    best
}

#[test]
fn cancels_a_delayed_echo() {
    let n = 8 * RATE;
    let far = speech_like(1, n, 120.0, 0.1);
    // 100 ms of device and air delay, -6 dB at the direct tap, 30 ms tail.
    let echo = echo_path(&far, 1_600, 0.5);
    let floor = white_noise(7, n, 1e-4);
    let mic: Vec<f64> = echo.iter().zip(&floor).map(|(a, b)| a + b).collect();

    let mut apm = AudioProcessor::new(aec_only());
    let out = run(&mut apm, &far, &mic, true);

    let settled = 3 * RATE..n;
    let erle = db(energy(&mic[settled.clone()]) / energy(&out[settled.clone()]));
    let stats = apm.stats();
    eprintln!(
        "echo: ERLE {erle:.1} dB measured, stats {stats:?}, mic {:.1} dBFS, out {:.1} dBFS",
        rms_dbfs(&mic[settled.clone()]),
        rms_dbfs(&out[settled.clone()])
    );
    let delay = stats.echo_delay_ms.expect("delay found");
    // Render comes before capture in each frame here, so the reference is
    // consumed in the same frame and the canceller sees the full 100 ms.
    assert!((delay - 100.0).abs() < 4.0, "delay {delay} ms");
    // Measured: filter alone about 29 dB, whole canceller about 36 dB.
    assert!(stats.filter_erle_db > 22.0, "{stats:?}");
    assert!(erle > 30.0, "ERLE {erle:.1} dB");
}

#[test]
fn double_talk_keeps_the_near_end() {
    let n = 9 * RATE;
    let far = speech_like(2, n, 110.0, 0.1);
    let echo = echo_path(&far, 1_280, 0.5);
    // The near talker starts after 4 s, at about the echo's level.
    let mut near = speech_like(3, n, 210.0, 0.05);
    near[..4 * RATE].fill(0.0);
    let floor = white_noise(8, n, 1e-4);
    let mic: Vec<f64> = (0..n).map(|i| echo[i] + near[i] + floor[i]).collect();

    let mut apm = AudioProcessor::new(aec_only());
    let out = run(&mut apm, &far, &mic, false);

    let before = 2 * RATE..4 * RATE;
    let erle_far_only = db(energy(&echo[before.clone()]) / energy(&out[before.clone()]));
    let talk = 4 * RATE + RATE / 2..n;
    let (lag, gain, corr) = fit(&out, &near, talk.clone(), 400);
    let o = &out[talk.clone()];
    let s = &near[talk.start - lag..talk.end - lag];
    let residual: Vec<f64> = o.iter().zip(s).map(|(a, b)| a - gain * b).collect();
    let echo_reduction = db(energy(&echo[talk.clone()]) / energy(&residual));
    let near_change = 20.0 * gain.log10();
    eprintln!(
        "double talk: far-only ERLE {erle_far_only:.1} dB; near lag {lag}, gain {near_change:.1} dB, \
         corr {corr:.3}; echo + distortion down {echo_reduction:.1} dB; echo/near in mic {:.1} dB; {:?}",
        db(energy(&echo[talk.clone()]) / energy(&near[talk.clone()])),
        apm.stats()
    );
    // Capture comes before render here: the reference is consumed one frame
    // later, so the canceller sees 80 - 20 ms.
    assert_eq!(apm.stats().echo_delay_ms, Some(60.0));
    // Measured: about 32 dB far-only; in double talk the near end comes out
    // 1.2 dB lower with correlation 0.97, and echo plus distortion is about
    // 20 dB below the echo.
    assert!(erle_far_only > 25.0, "{erle_far_only:.1} dB");
    assert!(corr > 0.95, "near-end correlation {corr:.3}");
    assert!(near_change > -3.0, "near-end level {near_change:.1} dB");
    assert!(echo_reduction > 15.0, "{echo_reduction:.1} dB");
}

#[cfg(feature = "audio-processing")]
#[test]
fn noise_suppression_lowers_the_floor() {
    let n = 7 * RATE;
    let noise = white_noise(11, n, 0.003); // about -50 dBFS
    let mut speech = speech_like(12, n, 140.0, 0.05);
    speech[..2 * RATE].fill(0.0);
    speech[5 * RATE..].fill(0.0);
    let mic: Vec<f64> = noise.iter().zip(&speech).map(|(a, b)| a + b).collect();

    let mut apm = AudioProcessor::new(ApmConfig {
        aec: false,
        agc: false,
        ..ApmConfig::default()
    });
    assert!(apm.stats().ns_active);
    let silent = vec![0.0; n];
    let out = run(&mut apm, &silent, &mic, true);

    let quiet = 5 * RATE + RATE / 2..n;
    let floor_drop = db(energy(&mic[quiet.clone()]) / energy(&out[quiet.clone()]));
    let talk = 2 * RATE + RATE / 2..5 * RATE;
    let speech_change = db(energy(&out[talk.clone()]) / energy(&mic[talk.clone()]));
    let (_, _, corr) = fit(&out, &speech, talk.clone(), 400);
    eprintln!(
        "ns: noise floor down {floor_drop:.1} dB ({:.1} -> {:.1} dBFS), speech segment {speech_change:.1} dB, \
         corr with clean speech {corr:.3}",
        rms_dbfs(&mic[quiet.clone()]),
        rms_dbfs(&out[quiet.clone()])
    );
    // Measured: about 38 dB lower floor, speech segment level unchanged,
    // correlation 0.99.
    assert!(
        floor_drop > 20.0,
        "noise floor only {floor_drop:.1} dB lower"
    );
    assert!(speech_change > -3.0, "speech {speech_change:.1} dB");
    assert!(corr > 0.9, "correlation with clean speech {corr:.3}");
}

#[test]
fn follows_a_change_of_delay() {
    let n = 12 * RATE;
    let far = speech_like(41, n, 125.0, 0.1);
    // The device delay grows from 70 ms to 190 ms after 5 s.
    let early = echo_path(&far, 1_120, 0.5);
    let late = echo_path(&far, 3_040, 0.5);
    let mic: Vec<f64> = (0..n)
        .map(|i| if i < 5 * RATE { early[i] } else { late[i] })
        .collect();
    let mut apm = AudioProcessor::new(aec_only());
    let out = run(&mut apm, &far, &mic, true);
    let end = 9 * RATE..n;
    let erle = db(energy(&mic[end.clone()]) / energy(&out[end.clone()]));
    let stats = apm.stats();
    eprintln!("delay change: ERLE {erle:.1} dB over the last 3 s, {stats:?}");
    // Measured: the new delay is found about 1.5 s after the change and the
    // last 3 s come out about 37 dB down.
    assert_eq!(stats.echo_delay_ms, Some(190.0));
    assert!(erle > 30.0, "ERLE {erle:.1} dB");
}

/// AEC, NS and AGC together on echo plus noise.
#[cfg(feature = "audio-processing")]
#[test]
fn full_chain_on_echo_and_noise() {
    let n = 8 * RATE;
    let far = speech_like(51, n, 115.0, 0.1);
    let echo = echo_path(&far, 2_000, 0.5);
    let noise = white_noise(52, n, 0.002);
    let mic: Vec<f64> = echo.iter().zip(&noise).map(|(a, b)| a + b).collect();
    let mut apm = AudioProcessor::new(ApmConfig::default());
    let out = run(&mut apm, &far, &mic, true);
    let end = 4 * RATE..n;
    let reduction = db(energy(&mic[end.clone()]) / energy(&out[end.clone()]));
    eprintln!("full chain: {reduction:.1} dB, {:?}", apm.stats());
    // Measured: about 36 dB (echo cancelled, noise suppressed, and the AGC
    // not lifting what is left).
    assert!(reduction > 30.0, "{reduction:.1} dB");
}

#[test]
fn agc_raises_quiet_speech_and_limits_loud_speech() {
    let cfg = ApmConfig {
        aec: false,
        ns: false,
        ..ApmConfig::default()
    };
    let n = 8 * RATE;
    let silent = vec![0.0; n];

    // -40 dBFS speech over a -80 dBFS floor.
    let floor = white_noise(21, n, 1e-4);
    let quiet: Vec<f64> = speech_like(22, n, 130.0, 0.01)
        .iter()
        .zip(&floor)
        .map(|(a, b)| a + b)
        .collect();
    let mut apm = AudioProcessor::new(cfg);
    let out = run(&mut apm, &silent, &quiet, true);
    let end = 6 * RATE..n;
    let before = rms_dbfs(&quiet[end.clone()]);
    let after = rms_dbfs(&out[end.clone()]);
    eprintln!(
        "agc quiet: {before:.1} -> {after:.1} dBFS, {:?}",
        apm.stats()
    );
    assert!(after - before > 12.0, "{before:.1} -> {after:.1} dBFS");
    assert!(after < -12.0);

    // Speech whose peaks hit full scale.
    let mut loud = speech_like(23, n, 130.0, 0.3);
    let peak = loud.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    for v in &mut loud {
        *v *= 1.0 / peak;
    }
    let mut apm = AudioProcessor::new(cfg);
    let out = run(&mut apm, &silent, &loud, true);
    let out_peak = out.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    eprintln!(
        "agc loud: {:.1} -> {:.1} dBFS, peak {out_peak:.3}",
        rms_dbfs(&loud[end.clone()]),
        rms_dbfs(&out[end.clone()])
    );
    assert!(out_peak <= 0.9, "peak {out_peak}");
    assert!(rms_dbfs(&out[end.clone()]) < rms_dbfs(&loud[end.clone()]));
}

#[test]
fn silence_in_silence_out() {
    let mut apm = AudioProcessor::new(ApmConfig::default());
    for _ in 0..200 {
        apm.render(&[0; FRAME_SAMPLES]);
        let mut frame = [0i16; FRAME_SAMPLES];
        apm.capture(&mut frame);
        assert!(frame.iter().all(|&s| s == 0));
    }
    assert_eq!(apm.stats().frames, 200);
}

#[test]
fn odd_input_does_not_panic() {
    let mut apm = AudioProcessor::new(ApmConfig::default());
    let patterns: [Box<dyn Fn(usize) -> i16>; 4] = [
        Box::new(|_| i16::MAX),
        Box::new(|_| i16::MIN),
        Box::new(|i| if i % 2 == 0 { i16::MAX } else { i16::MIN }),
        Box::new(|i| {
            if (i / 40) % 2 == 0 {
                i16::MAX
            } else {
                i16::MIN
            }
        }),
    ];
    for pattern in &patterns {
        for k in 0..60 {
            let frame: Vec<i16> = (0..FRAME_SAMPLES).map(|i| pattern(i + k)).collect();
            apm.render(&frame);
            let mut near = frame.clone();
            apm.capture(&mut near);
        }
    }
    // Frame lengths other than 320, and no render at all.
    for len in [0, 1, 63, 100, 160, 333, 960] {
        let mut near = vec![1000i16; len];
        apm.capture(&mut near);
        apm.render(&near);
    }
    let stats = apm.stats();
    assert!(stats.erle_db.is_finite() && stats.agc_gain_db.is_finite());
    // Back to normal afterwards.
    let mut frame = [0i16; FRAME_SAMPLES];
    for _ in 0..100 {
        apm.capture(&mut frame);
    }
    assert!(frame.iter().all(|&s| s.unsigned_abs() < 100), "{frame:?}");
}

#[test]
fn everything_off_passes_through() {
    let mut apm = AudioProcessor::new(ApmConfig {
        aec: false,
        ns: false,
        agc: false,
        ..ApmConfig::default()
    });
    let x = to_i16(&speech_like(5, RATE, 150.0, 0.1));
    let mut y = x.clone();
    for chunk in y.chunks_mut(FRAME_SAMPLES) {
        apm.capture(chunk);
    }
    assert_eq!(x, y);
}

/// Time per 20 ms frame with everything on. Run with
/// `cargo test --release -p zalo-call-media --test apm -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run in release"]
fn cpu_cost_per_frame() {
    let n = 20 * RATE;
    let far = speech_like(31, n, 120.0, 0.1);
    let echo = echo_path(&far, 2_400, 0.5);
    let near = speech_like(32, n, 200.0, 0.03);
    let mic: Vec<f64> = echo.iter().zip(&near).map(|(a, b)| a + b).collect();
    let far = to_i16(&far);
    let mut mic = to_i16(&mic);
    let mut apm = AudioProcessor::new(ApmConfig::default());
    let start = std::time::Instant::now();
    let mut frames = 0u32;
    for (f, m) in far.chunks(FRAME_SAMPLES).zip(mic.chunks_mut(FRAME_SAMPLES)) {
        apm.render(f);
        apm.capture(m);
        frames += 1;
    }
    let per = start.elapsed() / frames;
    eprintln!(
        "{}: {per:?} per 20 ms frame ({:.1} % of real time), {:?}",
        AudioProcessor::backend(),
        per.as_secs_f64() / 0.02 * 100.0,
        apm.stats()
    );
}
