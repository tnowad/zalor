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
    const KNEE: f32 = 0.75;
    for s in frame {
        let x = f32::from(*s) / 32768.0 * BOOST;
        let over = x.abs() - KNEE;
        let y = if over <= 0.0 {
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
