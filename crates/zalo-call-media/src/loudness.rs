//! A noisy place and a louder speaker: when to offer "turn up the volume?" and what turning it
//! up does. Android asks this too; how it decides is in its native engine, so the thresholds
//! here are zalor's own.

/// Frames (20 ms) looked at together: two seconds.
const WINDOW: usize = 100;
/// The quietest tenth of a window has to be louder than this (RMS, full scale 1.0; about
/// -34 dBFS): speech has pauses, noise around us does not.
const NOISY: f32 = 0.02;
/// Windows in a row before it is said.
const WINDOWS: u8 = 3;
/// How much louder "turn up the volume" makes the other side.
const BOOST: f32 = 2.0;

/// Listens to the raw microphone for a loud background.
#[derive(Debug, Default)]
pub struct NoiseWatch {
    levels: Vec<f32>,
    noisy: u8,
    told: bool,
}

fn rms(frame: &[i16]) -> f32 {
    let sum: f32 = frame
        .iter()
        .map(|&s| {
            let s = f32::from(s) / 32768.0;
            s * s
        })
        .sum();
    #[expect(clippy::cast_precision_loss, reason = "a frame of 320 samples")]
    let n = frame.len().max(1) as f32;
    (sum / n).sqrt()
}

impl NoiseWatch {
    /// One microphone frame, before any processing. `true` once, when the place turns out
    /// noisy.
    pub fn push(&mut self, frame: &[i16]) -> bool {
        if self.told {
            return false;
        }
        self.levels.push(rms(frame));
        if self.levels.len() < WINDOW {
            return false;
        }
        self.levels.sort_by(f32::total_cmp);
        let floor = self.levels[WINDOW / 10];
        self.levels.clear();
        self.noisy = if floor > NOISY { self.noisy + 1 } else { 0 };
        self.told = self.noisy >= WINDOWS;
        self.told
    }
}

/// Makes `frame` louder, bending the peaks instead of clipping them.
pub fn boost(frame: &mut [i16]) {
    gain(frame, BOOST);
}

/// Plays `frame` `factor` times as loud; above 1 the peaks are bent instead of clipped.
pub fn gain(frame: &mut [i16], factor: f32) {
    const KNEE: f32 = 0.75;
    for s in frame {
        let x = f32::from(*s) / 32768.0 * factor;
        let over = x.abs() - KNEE;
        let y = if factor <= 1.0 || over <= 0.0 {
            x
        } else {
            // Above the knee the rest of the range is approached, never passed.
            let room = 1.0 - KNEE;
            x.signum() * (KNEE + room * (over / (over + room)))
        };
        #[expect(clippy::cast_possible_truncation, reason = "|y| is under 1")]
        {
            *s = (y * 32767.0) as i16;
        }
    }
}

/// Frames (20 ms) at or under this level (-dBov) are speech.
const SPEECH_LEVEL: u8 = 40;
/// Loud frames among the last ten that start "speaking".
const SPEECH_FRAMES: u32 = 4;
/// Quiet frames that end it (600 ms).
const SPEECH_HOLD: u16 = 30;
/// Loud frames among the last fifty that count as talking while muted.
const TALK_FRAMES: u32 = 20;
/// "You are muted" is not said again for this many frames (20 s).
const TOLD_FRAMES: u16 = 1000;

/// Follows the level of one stream, frame by frame.
#[derive(Debug, Default)]
pub struct SpeechWatch {
    recent: u64,
    speaking: bool,
    quiet: u16,
    told: u16,
}

impl SpeechWatch {
    fn push(&mut self, level: u8) -> bool {
        let loud = level <= SPEECH_LEVEL;
        self.recent = (self.recent << 1) | u64::from(loud);
        loud
    }

    /// Takes a frame's level (-dBov); the new state when speaking starts or stops.
    pub fn speaking(&mut self, level: u8) -> Option<bool> {
        if self.push(level) {
            self.quiet = 0;
        } else {
            self.quiet = self.quiet.saturating_add(1);
        }
        let now = if self.speaking {
            self.quiet < SPEECH_HOLD
        } else {
            (self.recent & 0x3ff).count_ones() >= SPEECH_FRAMES
        };
        (now != self.speaking).then(|| {
            self.speaking = now;
            now
        })
    }

    /// Takes a frame's level; `true` when there has been talking for a while (said at most
    /// every 20 s).
    pub fn talked(&mut self, level: u8) -> bool {
        self.push(level);
        self.told = self.told.saturating_sub(1);
        let talked = self.told == 0 && (self.recent & ((1 << 50) - 1)).count_ones() >= TALK_FRAMES;
        if talked {
            self.told = TOLD_FRAMES;
        }
        talked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: i16) -> [i16; 320] {
        std::array::from_fn(|i| if i % 16 < 8 { amplitude } else { -amplitude })
    }

    #[test]
    fn steady_noise_is_told_once_and_speech_with_pauses_is_not() {
        let mut watch = NoiseWatch::default();
        for i in 0..1000 {
            // Talking for a second, quiet for half.
            let frame = tone(if i % 75 < 50 { 8000 } else { 30 });
            assert!(!watch.push(&frame), "speech at frame {i}");
        }
        let mut watch = NoiseWatch::default();
        let told = (0..1000).filter(|_| watch.push(&tone(2000))).count();
        assert_eq!(told, 1);
    }

    #[test]
    fn speaking_starts_and_stops_and_muted_talk_is_told_once() {
        let mut w = SpeechWatch::default();
        let changes: Vec<bool> = (0..100)
            .filter_map(|i| w.speaking(if i < 50 { 20 } else { 127 }))
            .collect();
        assert_eq!(changes, [true, false]);
        let mut w = SpeechWatch::default();
        // A cough says nothing; a sentence does, once.
        assert!((0..100).all(|i| !w.talked(if i < 5 { 20 } else { 127 })));
        assert_eq!((0..500).filter(|_| w.talked(20)).count(), 1);
    }

    #[test]
    fn a_volume_of_half_and_none() {
        let mut f = tone(10_000);
        gain(&mut f, 0.5);
        assert!((f[0] - 5000).abs() < 3);
        gain(&mut f, 0.0);
        assert!(f.iter().all(|&s| s == 0));
    }

    #[test]
    fn boosting_is_louder_and_never_wraps() {
        let mut quiet = tone(1000);
        boost(&mut quiet);
        assert!((quiet[0] - 2000).abs() < 3);
        let mut loud = tone(i16::MAX);
        boost(&mut loud);
        assert!(loud[0] > 30_000 && loud[8] < -30_000);
        let mut near = tone(16_000);
        boost(&mut near);
        assert!(near[0] > 24_000 && near[0] < loud[0]);
    }
}
